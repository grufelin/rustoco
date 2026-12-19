use std::{
    fs::OpenOptions,
    io::{self, BufRead, Write},
    sync::mpsc,
    time::{Duration, Instant},
};

use serde_json::json;

use super::*;

fn mock_args(scenario: &str) -> Vec<String> {
    let executable = std::env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    // Give the test's protocol its own descriptor. libtest still reports failures on stderr.
    vec![
        "-c".into(),
        "export RUSTOCO_ACP_MOCK=\"$1\"; shift; exec \"$@\" 3>&1 1>/dev/null".into(),
        "acp-mock".into(),
        scenario.into(),
        executable.to_str().unwrap().into(),
        "--exact".into(),
        format!("{module}::mock_agent"),
        "--nocapture".into(),
        "--ignored".into(),
        "--quiet".into(),
    ]
}

fn mock(scenario: &str, resume: Option<&str>) -> (Client, mpsc::Receiver<()>) {
    let (wake, wakes) = mpsc::channel();
    let args = mock_args(scenario);
    let client = Client::spawn("/bin/sh", &args, Path::new("/tmp"), resume, move || {
        let _ = wake.send(());
    })
    .unwrap();
    (client, wakes)
}

fn event(client: &Client, wakes: &mpsc::Receiver<()>) -> Event {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(event) = client.receive() {
            return event;
        }
        wakes
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("missing ACP event");
    }
}

#[test]
fn prompt_permission_and_cancellation_over_stdio() {
    let (mut client, wakes) = mock("prompt", None);
    assert_eq!(event(&client, &wakes), Event::Ready("session".into()));
    client.prompt("one\ntwo").unwrap();
    assert!(client.prompt("concurrent prompt").is_err());
    assert_eq!(event(&client, &wakes), Event::Text("hello".into()));
    assert_eq!(event(&client, &wakes), Event::Thought("thinking".into()));
    assert_eq!(
        event(&client, &wakes),
        Event::Tool(ToolUpdate {
            id: "edit".into(),
            title: Some("Change file".into()),
            kind: None,
            status: Some("pending".into()),
            locations: None,
            content: None,
            raw_input: None,
            raw_output: None,
            exit_code: None,
        })
    );
    assert_eq!(
        event(&client, &wakes),
        Event::Tool(ToolUpdate {
            id: "edit".into(),
            title: None,
            kind: None,
            status: Some("completed".into()),
            locations: None,
            content: Some(vec![ToolContent::Text("updated".into())]),
            raw_input: None,
            raw_output: None,
            exit_code: None,
        })
    );
    let Event::Permission { id, title, options } = event(&client, &wakes) else {
        panic!("missing permission request");
    };
    assert!(id.is_i64());
    assert_eq!(title, "Change file");
    assert_eq!(options, vec![("allow".into(), "Allow once".into())]);
    assert!(client.answer(json!(id.to_string()), Some("allow")).is_err());
    assert!(client.answer(id.clone(), Some("invented")).is_err());
    client.answer(id.clone(), Some("allow")).unwrap();
    assert!(client.answer(id, None).is_err());

    assert!(matches!(event(&client, &wakes), Event::Permission { id, .. } if id == "dismiss"));
    client.answer(json!("dismiss"), None).unwrap();
    assert!(matches!(event(&client, &wakes), Event::Permission { id, .. } if id == "pending"));
    client.cancel().unwrap();
    client.cancel().unwrap();
    assert!(client.answer(json!("pending"), Some("allow")).is_err());
    assert_eq!(event(&client, &wakes), Event::Finished("cancelled".into()));

    client.prompt("retry").unwrap();
    assert_eq!(
        event(&client, &wakes),
        Event::Failed("ACP session/prompt: Try again (-32603)".into())
    );
    client.prompt("recovered").unwrap();
    assert_eq!(event(&client, &wakes), Event::Finished("end_turn".into()));
}

#[test]
fn opens_existing_session_via_advertised_methods() {
    let (client, wakes) = mock("resume", Some("previous"));
    assert_eq!(event(&client, &wakes), Event::Ready("previous".into()));

    let (client, wakes) = mock("load", Some("previous"));
    assert_eq!(
        event(&client, &wakes),
        Event::Text("existing history".into())
    );
    assert_eq!(event(&client, &wakes), Event::Ready("previous".into()));
}

#[test]
fn resume_failure_closes_the_connection() {
    for (scenario, expected) in [
        ("missing", "ACP session/resume: Session missing (-32602)"),
        ("unsupported", "neither resume nor load was advertised"),
    ] {
        let (mut client, wakes) = mock(scenario, Some("previous"));
        assert!(matches!(event(&client, &wakes), Event::Failed(error) if error.contains(expected)));
        assert_eq!(
            client.prompt("do not start over").unwrap_err(),
            "ACP connection is closed"
        );
        assert_eq!(client.receive(), None);
    }
}

#[test]
fn transport_failures_are_reported() {
    for (scenario, expected) in [
        ("version", "unsupported ACP protocol version 2"),
        ("malformed", "invalid ACP message"),
        ("eof", "ACP agent"),
    ] {
        let (mut client, wakes) = mock(scenario, None);
        assert!(matches!(event(&client, &wakes), Event::Failed(error) if error.contains(expected)));
        assert_eq!(client.cancel().unwrap_err(), "ACP connection is closed");
    }
}

#[test]
fn dropping_client_reaps_agent() {
    let (client, wakes) = mock("exit-on-drop", None);
    let Event::Ready(pid) = event(&client, &wakes) else {
        panic!("mock did not return its process id");
    };
    let process = Path::new("/proc").join(pid);
    assert!(process.exists());
    drop(client);
    assert!(!process.exists());
}

#[test]
#[ignore = "launched as a subprocess by the ACP stdio tests"]
fn mock_agent() {
    let Ok(scenario) = std::env::var("RUSTOCO_ACP_MOCK") else {
        return;
    };
    let mut input = io::stdin().lock().lines();
    let mut read = || serde_json::from_str::<Value>(&input.next().unwrap().unwrap()).unwrap();
    let mut stdout = OpenOptions::new()
        .write(true)
        .open("/proc/self/fd/3")
        .unwrap();
    let mut send = |mut message: Value| {
        message["jsonrpc"] = json!("2.0");
        writeln!(stdout, "{message}").unwrap();
    };
    let initialize = read();
    assert_eq!(initialize["method"], "initialize");
    assert_eq!(
        initialize["params"],
        json!({ "protocolVersion": 1, "clientCapabilities": {} })
    );
    assert_eq!(std::env::current_dir().unwrap(), Path::new("/tmp"));

    let capabilities = match scenario.as_str() {
        "resume" | "missing" => {
            json!({ "loadSession": true, "sessionCapabilities": { "resume": {} } })
        }
        "load" => json!({ "loadSession": true }),
        "malformed" => {
            writeln!(stdout, "unexpected agent output").unwrap();
            return;
        }
        "eof" => return,
        _ => json!({}),
    };
    let init_id = &initialize["id"];
    send(json!({ "id": init_id.to_string(), "result": { "protocolVersion": 0 } }));
    send(json!({
        "id": init_id,
        "result": {
            "protocolVersion": if scenario == "version" { 2 } else { 1 },
            "agentCapabilities": capabilities,
        },
    }));
    match scenario.as_str() {
        "version" | "unsupported" => {}
        "resume" | "missing" | "load" => {
            let open = read();
            let method = if scenario == "load" {
                "session/load"
            } else {
                "session/resume"
            };
            assert_eq!(open["method"], method);
            assert_eq!(
                open["params"],
                json!({ "cwd": "/tmp", "mcpServers": [], "sessionId": "previous" })
            );
            match scenario.as_str() {
                "missing" => send(
                    json!({ "id": open["id"], "error": { "code": -32602, "message": "Session missing" } }),
                ),
                _ => {
                    if scenario == "load" {
                        send(update(
                            "previous",
                            json!({
                                "sessionUpdate": "agent_message_chunk",
                                "content": { "type": "text", "text": "existing history" },
                            }),
                        ));
                    }
                    send(json!({ "id": open["id"], "result": {} }));
                }
            }
        }
        _ => {
            let open = read();
            assert_eq!(open["method"], "session/new");
            assert_eq!(open["params"], json!({ "cwd": "/tmp", "mcpServers": [] }));
            let id = if scenario == "exit-on-drop" {
                std::process::id().to_string()
            } else {
                "session".into()
            };
            send(json!({ "id": open["id"], "result": { "sessionId": id } }));
            if scenario == "prompt" {
                prompt_script(&mut read, &mut send);
            }
        }
    }
    // Any extra command is a test failure. The client owns this process's lifetime.
    assert!(input.next().is_none());
}

fn update(session: &str, update: Value) -> Value {
    json!({ "method": "session/update", "params": { "sessionId": session, "update": update } })
}

fn permission(id: Value) -> Value {
    json!({
        "id": id, "method": "session/request_permission",
        "params": {
            "sessionId": "session",
            "toolCall": { "toolCallId": "edit", "title": "Change file" },
            "options": [{ "optionId": "allow", "name": "Allow once", "kind": "allow_once" }],
        }
    })
}

fn prompt_script(read: &mut impl FnMut() -> Value, send: &mut impl FnMut(Value)) {
    let prompt = read();
    assert_eq!(prompt["method"], "session/prompt");
    assert_eq!(
        prompt["params"],
        json!({
            "sessionId": "session", "prompt": [{ "type": "text", "text": "one\ntwo" }]
        })
    );
    let id = &prompt["id"];
    send(json!({ "id": id.to_string(), "result": { "stopReason": "end_turn" } }));
    send(
        json!({ "id": "fs", "method": "fs/read_text_file", "params": { "sessionId": "session", "path": "/tmp/example" } }),
    );
    let unsupported = read();
    assert_eq!(unsupported["id"], "fs");
    assert_eq!(unsupported["error"]["code"], -32601);
    for (session, kind, text) in [
        ("other", "agent_message_chunk", "ignored"),
        ("session", "agent_message_chunk", "hello"),
        ("session", "agent_thought_chunk", "thinking"),
    ] {
        send(update(
            session,
            json!({ "sessionUpdate": kind, "content": { "type": "text", "text": text } }),
        ));
    }
    send(update(
        "session",
        json!({ "sessionUpdate": "tool_call", "toolCallId": "edit", "title": "Change file" }),
    ));
    send(update(
        "session",
        json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "edit", "status": "completed",
            "content": [{ "type": "content", "content": { "type": "text", "text": "updated" } }],
        }),
    ));
    send(permission(id.clone()));
    assert_eq!(
        read(),
        json!({
            "jsonrpc": "2.0", "id": id, "result": { "outcome": { "outcome": "selected", "optionId": "allow" } },
        })
    );
    send(permission(json!("dismiss")));
    assert_eq!(
        read(),
        json!({
            "jsonrpc": "2.0", "id": "dismiss", "result": { "outcome": { "outcome": "cancelled" } },
        })
    );
    send(permission(json!("pending")));
    assert_eq!(
        read(),
        json!({
            "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": "session" },
        })
    );
    for request_id in ["pending", "late"] {
        if request_id == "late" {
            send(permission(json!(request_id)));
        }
        assert_eq!(
            read(),
            json!({
                "jsonrpc": "2.0", "id": request_id, "result": { "outcome": { "outcome": "cancelled" } },
            })
        );
    }
    send(json!({ "id": id, "result": { "stopReason": "cancelled" } }));
    let retry = read();
    assert_eq!(retry["method"], "session/prompt");
    send(json!({ "id": retry["id"], "error": { "code": -32603, "message": "Try again" } }));
    let recovered = read();
    assert_eq!(recovered["method"], "session/prompt");
    send(json!({ "id": recovered["id"], "result": { "stopReason": "end_turn" } }));
}

#[test]
fn session_restores_history_without_duplicating_agent_replay() {
    use crate::session::{Phase, Session};
    use crate::storage::{Agent, History, Message, Store};
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let history = History {
        title: "Recovered".into(),
        cwd: "/tmp".into(),
        agent: "Test".into(),
        remote: Some("previous".into()),
        messages: vec![Message::Assistant("existing history".into())],
        auto_title: false,
        updated_at: 0,
    };
    let path = store.create(&history).unwrap();
    let mut session = Session::restore(path, history);
    let agent = Agent {
        name: "Test".into(),
        program: "/bin/sh".into(),
        args: mock_args("load"),
    };
    assert_eq!(session.phase, Phase::Saved);
    session.connect(&agent, || {});
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase == Phase::Connecting {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.phase, Phase::Ready);
    assert!(session.cancel().is_err());
    assert_eq!(session.phase, Phase::Ready);
    drop(session);
    let restored = store.histories().unwrap().pop().unwrap().1.unwrap();
    assert_eq!(
        restored.messages,
        [Message::Assistant("existing history".into())]
    );
}

#[test]
fn decodes_plan_updates_including_clear_and_unknown_fields() {
    assert_eq!(
        session::update_event(&json!({
            "sessionUpdate": "plan",
            "entries": [
                { "content": "Inspect codebase", "status": "completed", "priority": "high" },
                { "content": "Write tests", "status": "in_progress" },
                { "content": "Verify future status", "status": "blocked", "priority": "urgent" },
                { "status": "pending" }
            ]
        })),
        Some(Event::Plan(vec![
            PlanEntry {
                content: "Inspect codebase".into(),
                status: "completed".into(),
                priority: Some("high".into()),
            },
            PlanEntry {
                content: "Write tests".into(),
                status: "in_progress".into(),
                priority: None,
            },
            PlanEntry {
                content: "Verify future status".into(),
                status: "blocked".into(),
                priority: Some("urgent".into()),
            },
        ]))
    );

    // Empty entries list explicitly clears the plan.
    assert_eq!(
        session::update_event(&json!({
            "sessionUpdate": "plan",
            "entries": []
        })),
        Some(Event::Plan(vec![]))
    );

    // Malformed plan without entries array is ignored safely.
    assert_eq!(
        session::update_event(&json!({ "sessionUpdate": "plan" })),
        None
    );
}

#[test]
fn decodes_rich_tool_calls_diffs_partial_patches_and_ignores_unknowns() {
    // Rich initial tool_call with kind, locations, rawInput, and default pending status.
    assert_eq!(
        session::update_event(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-1",
            "title": "Run cargo test",
            "kind": "execute",
            "locations": [
                { "path": "src/main.rs", "line": 12 },
                { "path": "Cargo.toml" },
                { "path": "" }
            ],
            "rawInput": { "command": "cargo test --offline" }
        })),
        Some(Event::Tool(ToolUpdate {
            id: "call-1".into(),
            title: Some("Run cargo test".into()),
            kind: Some("execute".into()),
            status: Some("pending".into()),
            locations: Some(vec![
                ToolLocation {
                    path: "src/main.rs".into(),
                    line: Some(12),
                },
                ToolLocation {
                    path: "Cargo.toml".into(),
                    line: None,
                },
            ]),
            content: None,
            raw_input: Some("{\n  \"command\": \"cargo test --offline\"\n}".into()),
            raw_output: None,
            exit_code: None,
        }))
    );

    // Partial tool_call_update leaves omitted fields as None and decodes diff + text + terminal.
    assert_eq!(
        session::update_event(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-2",
            "status": "completed",
            "content": [
                { "type": "content", "content": { "type": "text", "text": "Applied patch" } },
                {
                    "type": "diff",
                    "path": "src/lib.rs",
                    "oldText": "fn a() {}\n",
                    "newText": "fn a() { println!(\"hi\"); }\n"
                },
                {
                    "type": "diff",
                    "path": "src/new.rs",
                    "oldText": null,
                    "newText": "pub fn fresh() {}\n"
                },
                { "type": "terminal", "terminalId": "term-7" },
                { "type": "unknown_future_block", "data": 123 }
            ],
            "rawOutput": { "exitCode": 2, "stderr": "boom" }
        })),
        Some(Event::Tool(ToolUpdate {
            id: "call-2".into(),
            title: None,
            kind: None,
            status: Some("completed".into()),
            locations: None,
            content: Some(vec![
                ToolContent::Text("Applied patch".into()),
                ToolContent::Diff {
                    path: "src/lib.rs".into(),
                    old_text: Some("fn a() {}\n".into()),
                    new_text: "fn a() { println!(\"hi\"); }\n".into(),
                },
                ToolContent::Diff {
                    path: "src/new.rs".into(),
                    old_text: None,
                    new_text: "pub fn fresh() {}\n".into(),
                },
                ToolContent::Terminal("term-7".into()),
            ]),
            raw_input: None,
            raw_output: Some("{\n  \"exitCode\": 2,\n  \"stderr\": \"boom\"\n}".into()),
            exit_code: Some(2),
        }))
    );

    // Unknown update kinds, unknown tool kinds/statuses, and unknown content blocks are safe.
    assert_eq!(
        session::update_event(&json!({ "sessionUpdate": "current_mode_update", "modeId": "code" })),
        None
    );
    assert_eq!(
        session::update_event(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-3",
            "kind": "custom_kind",
            "status": "awaiting_remote",
            "content": [{ "type": "image", "mimeType": "image/png" }]
        })),
        Some(Event::Tool(ToolUpdate {
            id: "call-3".into(),
            title: None,
            kind: Some("custom_kind".into()),
            status: Some("awaiting_remote".into()),
            locations: None,
            content: None,
            raw_input: None,
            raw_output: None,
            exit_code: None,
        }))
    );
}
