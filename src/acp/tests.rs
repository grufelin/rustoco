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
        if wakes
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_err()
        {
            panic!("missing ACP event; stderr={:?}", client.stderr());
        }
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
            status: None,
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
    let Event::Permission(request) = event(&client, &wakes) else {
        panic!("missing permission request");
    };
    let id = request.id;
    assert!(id.is_i64());
    assert_eq!(request.tool_call_id, "edit");
    assert_eq!(request.title, "Change file");
    assert_eq!(
        request.options,
        vec![PermissionOption {
            id: "allow".into(),
            name: "Allow once".into(),
            kind: PermissionOptionKind::AllowOnce,
        }]
    );
    assert!(client.answer(json!(id.to_string()), Some("allow")).is_err());
    assert!(client.answer(id.clone(), Some("invented")).is_err());
    client.answer(id.clone(), Some("allow")).unwrap();
    assert!(client.answer(id, None).is_err());

    assert!(matches!(event(&client, &wakes), Event::Permission(req) if req.id == "dismiss"));
    client.answer(json!("dismiss"), None).unwrap();
    assert!(matches!(event(&client, &wakes), Event::Permission(req) if req.id == "pending"));
    client.cancel().unwrap();
    client.cancel().unwrap();
    assert!(client.answer(json!("pending"), Some("allow")).is_err());
    assert_eq!(event(&client, &wakes), Event::Finished("cancelled".into()));

    client.prompt("retry").unwrap();
    assert_eq!(
        event(&client, &wakes),
        Event::PromptFailed("ACP session/prompt: Try again (-32603)".into())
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
        config: vec![],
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
    // Rich initial tool_call with kind, locations, rawInput, and omitted status.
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
            status: None,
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
        session::update_event(&json!({ "sessionUpdate": "future_custom_update", "value": 1 })),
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

#[test]
fn decodes_permission_option_kinds_and_rich_tool_context() {
    let decoded = session::decode_permission_params(
        &json!("perm-42"),
        &json!({
            "sessionId": "sess-1",
            "toolCall": {
                "toolCallId": "call-edit",
                "title": "Edit src/main.rs",
                "kind": "edit",
                "locations": [
                    { "path": "src/main.rs", "line": 24 },
                    { "path": "Cargo.toml" }
                ],
                "content": [
                    {
                        "type": "diff",
                        "path": "src/main.rs",
                        "oldText": "fn main() {}\n",
                        "newText": "fn main() { println!(\"ok\"); }\n"
                    },
                    { "type": "content", "content": { "type": "text", "text": "Touches 1 file" } }
                ],
                "rawInput": { "path": "src/main.rs" }
            },
            "options": [
                { "optionId": "allow-1", "name": "Allow once", "kind": "allow_once" },
                { "optionId": "allow-all", "name": "Allow always", "kind": "allow_always" },
                { "optionId": "deny-1", "name": "Reject once", "kind": "reject_once" },
                { "optionId": "deny-all", "name": "Reject always", "kind": "reject_always" },
                { "optionId": "custom", "name": "Ask later", "kind": "custom_policy" },
                { "optionId": "bare", "name": "Fallback" }
            ]
        }),
    )
    .expect("valid permission params");

    assert_eq!(decoded.session_id, "sess-1");
    assert_eq!(decoded.request.id, json!("perm-42"));
    assert_eq!(decoded.request.tool_call_id, "call-edit");
    assert_eq!(decoded.request.title, "Edit src/main.rs");
    assert_eq!(decoded.request.kind.as_deref(), Some("edit"));
    assert_eq!(
        decoded.request.locations,
        vec![
            ToolLocation {
                path: "src/main.rs".into(),
                line: Some(24),
            },
            ToolLocation {
                path: "Cargo.toml".into(),
                line: None,
            },
        ]
    );
    assert_eq!(
        decoded.request.content,
        vec![
            ToolContent::Diff {
                path: "src/main.rs".into(),
                old_text: Some("fn main() {}\n".into()),
                new_text: "fn main() { println!(\"ok\"); }\n".into(),
            },
            ToolContent::Text("Touches 1 file".into()),
        ]
    );
    assert_eq!(
        decoded.request.raw_input.as_deref(),
        Some("{\n  \"path\": \"src/main.rs\"\n}")
    );
    assert_eq!(
        decoded.request.options,
        vec![
            PermissionOption {
                id: "allow-1".into(),
                name: "Allow once".into(),
                kind: PermissionOptionKind::AllowOnce,
            },
            PermissionOption {
                id: "allow-all".into(),
                name: "Allow always".into(),
                kind: PermissionOptionKind::AllowAlways,
            },
            PermissionOption {
                id: "deny-1".into(),
                name: "Reject once".into(),
                kind: PermissionOptionKind::RejectOnce,
            },
            PermissionOption {
                id: "deny-all".into(),
                name: "Reject always".into(),
                kind: PermissionOptionKind::RejectAlways,
            },
            PermissionOption {
                id: "custom".into(),
                name: "Ask later".into(),
                kind: PermissionOptionKind::Other("custom_policy".into()),
            },
            PermissionOption {
                id: "bare".into(),
                name: "Fallback".into(),
                kind: PermissionOptionKind::Other(String::new()),
            },
        ]
    );

    // Missing title falls back cleanly to toolCallId.
    let minimal = session::decode_permission_params(
        &json!(7),
        &json!({
            "sessionId": "sess-1",
            "toolCall": { "toolCallId": "tool-9" },
            "options": []
        }),
    )
    .expect("minimal permission params");
    assert_eq!(minimal.request.title, "Permission for tool-9");
    assert_eq!(minimal.request.kind, None);
    assert!(minimal.request.locations.is_empty());
    assert!(minimal.request.content.is_empty());
}

#[test]
fn stderr_buffer_caps_lines_bytes_and_preserves_utf8_boundaries() {
    // Line cap drops oldest lines and marks truncation.
    let mut lines = StderrBuffer::with_limits(2, 1024);
    lines.push("first\r\nsecond\nthird\n");
    assert_eq!(
        lines.snapshot(),
        format!("{STDERR_TRUNCATED_BANNER}second\nthird")
    );

    // Byte cap drops oldest lines when total size exceeds limit.
    let mut bytes = StderrBuffer::with_limits(10, 10);
    bytes.push("12345\n67890\nabc\n");
    assert_eq!(
        bytes.snapshot(),
        format!("{STDERR_TRUNCATED_BANNER}67890\nabc")
    );

    // Single huge line without newlines is tail-truncated on a valid UTF-8 boundary.
    let mut huge = StderrBuffer::with_limits(10, 8);
    huge.push("αβγδεζηθ");
    let snap = huge.snapshot();
    assert!(snap.starts_with(STDERR_TRUNCATED_BANNER));
    let tail = snap.strip_prefix(STDERR_TRUNCATED_BANNER).unwrap();
    assert!(tail.len() <= 8);
    assert_eq!(tail, "εζηθ");

    // Incremental chunks split across reads assemble cleanly without extra newlines.
    let mut chunks = StderrBuffer::with_limits(5, 1024);
    chunks.push("par");
    chunks.push("tial\nnext");
    assert_eq!(chunks.snapshot(), "partial\nnext");

    // Split multi-byte UTF-8 sequence across read chunks decodes intact.
    let mut pending = vec![0xE2, 0x9C]; // first 2 bytes of '✓' (E2 9C 93)
    assert_eq!(drain_valid_utf8(&mut pending), "");
    pending.push(0x93);
    assert_eq!(drain_valid_utf8(&mut pending), "✓");
    assert!(pending.is_empty());
}

#[test]
fn captures_stderr_on_crash_resume_failure_and_noisy_output_without_deadlock() {
    // 1. Child writes stderr and exits with non-zero code before completing handshake.
    let (wake, wakes) = mpsc::channel();
    let args = vec![
        "-c".into(),
        "echo 'fatal: missing API key' >&2; echo 'hint: run login' >&2; exit 2".into(),
    ];
    let client = Client::spawn("/bin/sh", &args, Path::new("/tmp"), None, move || {
        let _ = wake.send(());
    })
    .unwrap();
    let failed = event(&client, &wakes);
    assert!(
        matches!(&failed, Event::Failed(msg) if msg.contains("ACP agent exited")),
        "expected exit failure, got {failed:?}"
    );
    let captured = client.stderr();
    assert!(
        captured.contains("fatal: missing API key") && captured.contains("hint: run login"),
        "expected stderr diagnostics, got {captured:?}"
    );

    // 2. Child writes stderr and returns a session/resume JSON-RPC error.
    let (wake, wakes) = mpsc::channel();
    let resume_script = concat!(
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}\n';"#,
        "read _;",
        "echo 'store error: unknown session id' >&2;",
        r#"printf '{"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"Session not found"}}\n';"#,
    );
    let args = vec!["-c".into(), resume_script.into()];
    let client = Client::spawn(
        "/bin/sh",
        &args,
        Path::new("/tmp"),
        Some("old-sess"),
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    let failed = event(&client, &wakes);
    assert!(
        matches!(&failed, Event::Failed(msg) if msg.contains("Session not found")),
        "expected resume error, got {failed:?}"
    );
    assert!(
        client.stderr().contains("store error: unknown session id"),
        "expected stderr from failed resume, got {:?}",
        client.stderr()
    );

    // 3. Noisy child writes >128 KiB to stderr (exceeding OS pipe buffer and ring buffer cap)
    // without deadlocking, caps output, and reaps cleanly on drop.
    let (wake, wakes) = mpsc::channel();
    let noisy_script = concat!(
        "i=0; while [ $i -lt 3000 ]; do printf 'noise-line-%04d-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\\n' $i >&2; i=$((i+1)); done;",
        "echo 'FINAL-STDERR-MARKER' >&2;",
        "exit 1",
    );
    let args = vec!["-c".into(), noisy_script.into()];
    let client = Client::spawn("/bin/sh", &args, Path::new("/tmp"), None, move || {
        let _ = wake.send(());
    })
    .unwrap();
    let failed = event(&client, &wakes);
    assert!(matches!(failed, Event::Failed(_)));
    let captured = client.stderr();
    assert!(captured.starts_with(STDERR_TRUNCATED_BANNER));
    assert!(captured.contains("FINAL-STDERR-MARKER"));
    assert!(
        captured.len() <= DEFAULT_STDERR_MAX_BYTES + DEFAULT_STDERR_MAX_LINES + 128,
        "stderr snapshot exceeded bound: {} bytes",
        captured.len()
    );
}

#[test]
fn parses_flat_grouped_and_legacy_session_config_shapes() {
    // 1. Standard configOptions with grouped models, flat mode, flat thought_level,
    // plus unsupported non-select type ignored cleanly.
    let standard = session::parse_session_config(&json!({
        "sessionId": "s-1",
        "configOptions": [
            {
                "id": "model",
                "name": "Model",
                "description": "Select the LLM model",
                "category": "model",
                "type": "select",
                "currentValue": "claude-sonnet",
                "options": [
                    {
                        "group": "anthropic",
                        "name": "Anthropic",
                        "options": [
                            { "value": "claude-sonnet", "name": "Claude Sonnet", "description": "Balanced" },
                            { "value": "claude-opus", "name": "Claude Opus" }
                        ]
                    },
                    {
                        "group": "openai",
                        "name": "OpenAI",
                        "options": [
                            { "value": "gpt-5", "name": "GPT-5" }
                        ]
                    }
                ]
            },
            {
                "id": "mode",
                "name": "Mode",
                "category": "mode",
                "type": "select",
                "currentValue": "code",
                "options": [
                    { "value": "ask", "name": "Ask", "description": "Read-only answers" },
                    { "value": "code", "name": "Code", "description": "Edit files" }
                ]
            },
            {
                "id": "thought_level",
                "name": "Reasoning",
                "category": "thought_level",
                "type": "select",
                "currentValue": "medium",
                "options": [
                    { "value": "low", "name": "Low" },
                    { "value": "medium", "name": "Medium" },
                    { "value": "high", "name": "High" }
                ]
            },
            {
                "id": "future_toggle",
                "name": "Future toggle",
                "type": "boolean",
                "currentValue": "true"
            }
        ]
    }));
    assert_eq!(standard.len(), 3);
    assert_eq!(standard[0].id, "model");
    assert_eq!(standard[0].source, ConfigOptionSource::ConfigOption);
    assert_eq!(standard[0].current_label(), "Claude Sonnet");
    assert_eq!(standard[0].choices.len(), 3);
    assert_eq!(standard[0].choices[0].group.as_deref(), Some("Anthropic"));
    assert_eq!(standard[0].choices[2].group.as_deref(), Some("OpenAI"));
    assert_eq!(standard[1].id, "mode");
    assert_eq!(standard[1].choices[0].group, None);
    assert_eq!(standard[2].effective_category(), Some("thought_level"));

    // 2. Legacy models and modes shapes.
    let legacy = session::parse_session_config(&json!({
        "sessionId": "s-2",
        "models": {
            "currentModelId": "o3",
            "availableModels": [
                { "modelId": "o3", "name": "o3", "description": "Reasoning" },
                { "modelId": "gpt-4.1", "name": "GPT-4.1" }
            ]
        },
        "modes": {
            "currentModeId": "architect",
            "availableModes": [
                { "id": "code", "name": "Code" },
                { "id": "architect", "name": "Architect", "description": "Plan first" }
            ]
        }
    }));
    assert_eq!(legacy.len(), 2);
    assert_eq!(legacy[0].id, "model");
    assert_eq!(legacy[0].source, ConfigOptionSource::LegacyModel);
    assert_eq!(legacy[0].current_value, "o3");
    assert_eq!(legacy[0].choices.len(), 2);
    assert_eq!(legacy[1].id, "mode");
    assert_eq!(legacy[1].source, ConfigOptionSource::LegacyMode);
    assert_eq!(legacy[1].current_value, "architect");
    assert_eq!(legacy[1].current_label(), "Architect");

    // 3. Mixed configOptions + legacy avoids duplicating category already covered by configOptions.
    let mixed = session::parse_session_config(&json!({
        "configOptions": [
            {
                "id": "llm_model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": "m1",
                "options": [{ "value": "m1", "name": "M1" }]
            }
        ],
        "models": {
            "currentModelId": "legacy-m",
            "availableModels": [{ "modelId": "legacy-m", "name": "Legacy M" }]
        },
        "modes": {
            "currentModeId": "plan",
            "availableModes": [{ "id": "plan", "name": "Plan" }]
        }
    }));
    assert_eq!(mixed.len(), 2);
    assert_eq!(mixed[0].id, "llm_model");
    assert_eq!(mixed[0].source, ConfigOptionSource::ConfigOption);
    assert_eq!(mixed[1].id, "mode");
    assert_eq!(mixed[1].source, ConfigOptionSource::LegacyMode);
}

#[test]
fn decodes_config_option_and_current_mode_updates() {
    assert_eq!(
        session::update_event(&json!({
            "sessionUpdate": "current_mode_update",
            "currentModeId": "plan"
        })),
        Some(Event::CurrentMode("plan".into()))
    );
    assert_eq!(
        session::update_event(&json!({
            "sessionUpdate": "current_mode_update",
            "modeId": "code"
        })),
        Some(Event::CurrentMode("code".into()))
    );
    let updated = session::update_event(&json!({
        "sessionUpdate": "config_option_update",
        "configOptions": [
            {
                "id": "thought_level",
                "name": "Reasoning",
                "category": "thought_level",
                "type": "select",
                "currentValue": "high",
                "options": [
                    { "value": "low", "name": "Low" },
                    { "value": "high", "name": "High" }
                ]
            }
        ]
    }));
    assert!(matches!(
        updated,
        Some(Event::ConfigOptions(ref opts))
            if opts.len() == 1 && opts[0].id == "thought_level" && opts[0].current_value == "high"
    ));
}

#[test]
fn set_config_option_live_updates_and_non_fatal_errors_over_stdio() {
    let script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"cfg-1","configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"sonnet","options":[{"value":"sonnet","name":"Sonnet"},{"value":"opus","name":"Opus"}]},{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"code","options":[{"value":"ask","name":"Ask"},{"value":"code","name":"Code"}]}]}}';"#,
        // 1. Valid set_config_option -> returns updated configOptions
        "read req1;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"opus","options":[{"value":"sonnet","name":"Sonnet"},{"value":"opus","name":"Opus"}]},{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"code","options":[{"value":"ask","name":"Ask"},{"value":"code","name":"Code"}]}]}}';"#,
        // 2. Server-initiated notifications
        r#"printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cfg-1","update":{"sessionUpdate":"current_mode_update","currentModeId":"ask"}}}';"#,
        r#"printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cfg-1","update":{"sessionUpdate":"config_option_update","configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"opus","options":[{"value":"sonnet","name":"Sonnet"},{"value":"opus","name":"Opus"}]},{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"ask","options":[{"value":"ask","name":"Ask"},{"value":"code","name":"Code"}]}]}}}';"#,
        // 3. Rejected set_config_option -> RPC error, must NOT kill connection
        "read req2;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"Unknown model"}}';"#,
        // 4. Subsequent prompt succeeds cleanly
        "read prompt;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cfg-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"still alive"}}}}';"#,
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}';"#,
        "sleep 5",
    );
    let (wake, wakes) = mpsc::channel();
    let args = vec!["-c".into(), script.into()];
    let mut client = Client::spawn("/bin/sh", &args, Path::new("/tmp"), None, move || {
        let _ = wake.send(());
    })
    .unwrap();

    let Event::ConfigOptions(initial) = event(&client, &wakes) else {
        panic!("expected initial ConfigOptions");
    };
    assert_eq!(initial.len(), 2);
    assert_eq!(initial[0].current_value, "sonnet");
    assert_eq!(event(&client, &wakes), Event::Ready("cfg-1".into()));

    client.set_config_option("model", "opus").unwrap();
    let Event::ConfigChanged {
        config_id,
        value,
        options,
    } = event(&client, &wakes)
    else {
        panic!("expected ConfigChanged");
    };
    assert_eq!(config_id, "model");
    assert_eq!(value, "opus");
    assert_eq!(options.as_ref().unwrap()[0].current_value, "opus");

    assert_eq!(event(&client, &wakes), Event::CurrentMode("ask".into()));
    assert!(matches!(
        event(&client, &wakes),
        Event::ConfigOptions(opts) if opts[1].current_value == "ask"
    ));

    client.set_config_option("model", "nonexistent").unwrap();
    let Event::ConfigError { config_id, message } = event(&client, &wakes) else {
        panic!("expected non-fatal ConfigError");
    };
    assert_eq!(config_id, "model");
    assert!(message.contains("Unknown model"), "got {message}");

    // Connection must remain alive and able to run prompts.
    client.prompt("ping").unwrap();
    assert_eq!(event(&client, &wakes), Event::Text("still alive".into()));
    assert_eq!(event(&client, &wakes), Event::Finished("end_turn".into()));
}

#[test]
fn legacy_set_model_set_mode_and_resume_config_over_stdio() {
    let script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"models":{"currentModelId":"gpt-4","availableModels":[{"modelId":"gpt-4","name":"GPT-4"},{"modelId":"gpt-5","name":"GPT-5"}]},"modes":{"currentModeId":"code","availableModes":[{"id":"code","name":"Code"},{"id":"plan","name":"Plan"}]}}}';"#,
        // set_model returns null result (void RPC)
        "read req_model;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":null}';"#,
        // set_mode returns empty object
        "read req_mode;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{}}';"#,
        // set_mode rejected with error
        "read req_bad;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":5,"error":{"code":-32602,"message":"Unsupported mode"}}';"#,
        // prompt still succeeds after rejected mode change
        "read prompt;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":6,"result":{"stopReason":"end_turn"}}';"#,
        "sleep 5",
    );
    let (wake, wakes) = mpsc::channel();
    let args = vec!["-c".into(), script.into()];
    let mut client = Client::spawn(
        "/bin/sh",
        &args,
        Path::new("/tmp"),
        Some("prev-1"),
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();

    let Event::ConfigOptions(initial) = event(&client, &wakes) else {
        panic!("expected legacy ConfigOptions from session/resume");
    };
    assert_eq!(initial.len(), 2);
    assert_eq!(initial[0].source, ConfigOptionSource::LegacyModel);
    assert_eq!(initial[1].source, ConfigOptionSource::LegacyMode);
    assert_eq!(event(&client, &wakes), Event::Ready("prev-1".into()));

    client.set_model("gpt-5").unwrap();
    assert_eq!(
        event(&client, &wakes),
        Event::ConfigChanged {
            config_id: "model".into(),
            value: "gpt-5".into(),
            options: None,
        }
    );

    client.set_mode("plan").unwrap();
    assert_eq!(
        event(&client, &wakes),
        Event::ConfigChanged {
            config_id: "mode".into(),
            value: "plan".into(),
            options: None,
        }
    );

    client.set_mode("invalid").unwrap();
    let Event::ConfigError { config_id, message } = event(&client, &wakes) else {
        panic!("expected ConfigError");
    };
    assert_eq!(config_id, "mode");
    assert!(message.contains("Unsupported mode"), "got {message}");

    client.prompt("after error").unwrap();
    assert_eq!(event(&client, &wakes), Event::Finished("end_turn".into()));
}

#[test]
fn load_session_parses_config_and_rejects_config_changes_during_running_turn() {
    let script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"m1","options":[{"value":"m1","name":"M1"},{"value":"m2","name":"M2"}]}]}}';"#,
        "read prompt;",
        "sleep 5",
    );
    let (wake, wakes) = mpsc::channel();
    let args = vec!["-c".into(), script.into()];
    let mut client = Client::spawn(
        "/bin/sh",
        &args,
        Path::new("/tmp"),
        Some("loaded-1"),
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();

    let Event::ConfigOptions(opts) = event(&client, &wakes) else {
        panic!("expected ConfigOptions from session/load");
    };
    assert_eq!(opts.len(), 1);
    assert_eq!(opts[0].current_value, "m1");
    assert_eq!(event(&client, &wakes), Event::Ready("loaded-1".into()));

    client.prompt("working").unwrap();
    assert!(client.set_config_option("model", "m2").is_err());
    assert!(client.set_mode("code").is_err());
    assert!(client.set_model("m2").is_err());
}

#[test]
fn parses_prompt_capabilities_and_available_commands_updates() {
    assert_eq!(
        session::parse_prompt_capabilities(&json!({ "protocolVersion": 1 })),
        None
    );
    assert_eq!(
        session::parse_prompt_capabilities(&json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "promptCapabilities": {
                    "image": true,
                    "audio": false,
                    "embeddedContext": true
                }
            }
        })),
        Some(PromptCapabilities {
            image: true,
            audio: false,
            embedded_context: true,
        })
    );

    let event = session::update_event(&json!({
        "sessionUpdate": "available_commands_update",
        "availableCommands": [
            {
                "name": "/review",
                "description": "Review code changes",
                "input": { "hint": "commit or path" }
            },
            {
                "name": "test",
                "description": "Run tests",
                "input": { "hint": "   " }
            },
            {
                "name": "   ",
                "description": "Ignored blank name"
            }
        ]
    }));
    assert_eq!(
        event,
        Some(Event::AvailableCommands(vec![
            AvailableCommand {
                name: "review".into(),
                description: "Review code changes".into(),
                input_hint: Some("commit or path".into()),
            },
            AvailableCommand {
                name: "test".into(),
                description: "Run tests".into(),
                input_hint: None,
            },
        ]))
    );

    assert_eq!(
        session::update_event(&json!({
            "sessionUpdate": "available_commands_update",
            "availableCommands": []
        })),
        Some(Event::AvailableCommands(vec![]))
    );
}

#[test]
fn encodes_prompt_blocks_for_text_images_resources_and_guards() {
    assert_eq!(encode_base64(b""), "");
    assert_eq!(encode_base64(b"f"), "Zg==");
    assert_eq!(encode_base64(b"fo"), "Zm8=");
    assert_eq!(encode_base64(b"foo"), "Zm9v");
    assert_eq!(encode_base64(b"hello world"), "aGVsbG8gd29ybGQ=");

    let dir = tempfile::tempdir().unwrap();
    let text_file = dir.path().join("hello world.rs");
    std::fs::write(&text_file, "fn main() {}\n").unwrap();
    let bin_file = dir.path().join("blob.bin");
    std::fs::write(&bin_file, [0x00, 0xff, 0x10, 0x20]).unwrap();
    let big_file = dir.path().join("big.txt");
    std::fs::write(&big_file, vec![b'a'; MAX_EMBEDDED_TEXT_BYTES + 16]).unwrap();
    let subdir = dir.path().join("nested");
    std::fs::create_dir(&subdir).unwrap();

    let uri = path_to_file_uri(&text_file);
    assert!(uri.starts_with("file:///"));
    assert!(uri.ends_with("hello%20world.rs"), "got {uri}");

    // 1. With image + embeddedContext enabled: text + image + embedded resource + binary/oversize/dir fallback links.
    let full_caps = PromptCapabilities {
        image: true,
        audio: false,
        embedded_context: true,
    };
    let blocks = encode_prompt_blocks(
        &[
            PromptPart::Text("Check these".into()),
            PromptPart::Image {
                name: "shot.png".into(),
                mime_type: "image/png".into(),
                data: vec![1, 2, 3],
                uri: None,
            },
            PromptPart::File {
                path: text_file.clone(),
                name: "hello world.rs".into(),
                mime_type: None,
            },
            PromptPart::File {
                path: bin_file.clone(),
                name: "blob.bin".into(),
                mime_type: None,
            },
            PromptPart::File {
                path: big_file.clone(),
                name: "big.txt".into(),
                mime_type: None,
            },
            PromptPart::File {
                path: subdir.clone(),
                name: "nested".into(),
                mime_type: None,
            },
        ],
        full_caps,
    )
    .unwrap();
    assert_eq!(blocks.len(), 6);
    assert_eq!(blocks[0], json!({ "type": "text", "text": "Check these" }));
    assert_eq!(
        blocks[1],
        json!({ "type": "image", "data": "AQID", "mimeType": "image/png" })
    );
    assert_eq!(blocks[2]["type"], "resource");
    assert_eq!(blocks[2]["resource"]["text"], "fn main() {}\n");
    assert_eq!(blocks[2]["resource"]["mimeType"], "text/x-rust");
    assert_eq!(blocks[3]["type"], "resource_link");
    assert!(
        blocks[3]["description"]
            .as_str()
            .unwrap()
            .contains("Binary file")
    );
    assert_eq!(blocks[4]["type"], "resource_link");
    assert!(
        blocks[4]["description"]
            .as_str()
            .unwrap()
            .contains("Exceeds inline limit")
    );
    assert_eq!(blocks[5]["type"], "resource_link");
    assert_eq!(blocks[5]["description"], "Directory");

    // 2. Without embeddedContext: text file becomes resource_link.
    let link_blocks = encode_prompt_blocks(
        &[PromptPart::File {
            path: text_file.clone(),
            name: "hello world.rs".into(),
            mime_type: None,
        }],
        PromptCapabilities::default(),
    )
    .unwrap();
    assert_eq!(link_blocks.len(), 1);
    assert_eq!(link_blocks[0]["type"], "resource_link");
    assert_eq!(link_blocks[0]["name"], "hello world.rs");
    assert_eq!(link_blocks[0]["mimeType"], "text/x-rust");

    // 3. Image rejected cleanly when promptCapabilities.image is false.
    let err = encode_prompt_blocks(
        &[PromptPart::Image {
            name: "shot.png".into(),
            mime_type: "image/png".into(),
            data: vec![1, 2, 3],
            uri: None,
        }],
        PromptCapabilities::default(),
    )
    .unwrap_err();
    assert!(err.contains("does not advertise image"), "got {err}");

    // 4. Oversized image rejected without hanging.
    let oversize_err = encode_prompt_blocks(
        &[PromptPart::Image {
            name: "huge.png".into(),
            mime_type: "image/png".into(),
            data: vec![0u8; MAX_IMAGE_ATTACHMENT_BYTES + 1],
            uri: None,
        }],
        full_caps,
    )
    .unwrap_err();
    assert!(oversize_err.contains("exceeds"), "got {oversize_err}");
}

#[test]
fn prompt_capabilities_available_commands_and_structured_prompt_over_stdio() {
    let dir = tempfile::tempdir().unwrap();
    let sample = dir.path().join("notes.txt");
    std::fs::write(&sample, "hello from file\n").unwrap();
    let capture = dir.path().join("captured-prompt.json");

    let script = format!(
        concat!(
            "read _;",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{"promptCapabilities":{{"image":true,"embeddedContext":true}}}}}}}}';"#,
            "read _;",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"cap-1"}}}}';"#,
            r#"printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"cap-1","update":{{"sessionUpdate":"available_commands_update","availableCommands":[{{"name":"review","description":"Review diff","input":{{"hint":"target"}}}}]}}}}}}';"#,
            "read -r prompt_line;",
            "printf '%s' \"$prompt_line\" > {};",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn"}}}}';"#,
            "sleep 5"
        ),
        capture.display()
    );
    let (wake, wakes) = mpsc::channel();
    let args = vec!["-c".into(), script];
    let mut client = Client::spawn("/bin/sh", &args, dir.path(), None, move || {
        let _ = wake.send(());
    })
    .unwrap();

    assert_eq!(
        event(&client, &wakes),
        Event::PromptCapabilities(PromptCapabilities {
            image: true,
            audio: false,
            embedded_context: true,
        })
    );
    assert_eq!(event(&client, &wakes), Event::Ready("cap-1".into()));
    assert_eq!(
        client.prompt_capabilities(),
        PromptCapabilities {
            image: true,
            audio: false,
            embedded_context: true,
        }
    );
    assert_eq!(
        event(&client, &wakes),
        Event::AvailableCommands(vec![AvailableCommand {
            name: "review".into(),
            description: "Review diff".into(),
            input_hint: Some("target".into()),
        }])
    );

    client
        .prompt_parts(&[
            PromptPart::Text("Inspect attached".into()),
            PromptPart::Image {
                name: "clip.png".into(),
                mime_type: "image/png".into(),
                data: b"PNG".to_vec(),
                uri: None,
            },
            PromptPart::File {
                path: sample.clone(),
                name: "notes.txt".into(),
                mime_type: None,
            },
        ])
        .unwrap();
    assert_eq!(event(&client, &wakes), Event::Finished("end_turn".into()));

    let wire: Value = serde_json::from_str(&std::fs::read_to_string(&capture).unwrap()).unwrap();
    let blocks = wire["params"]["prompt"].as_array().unwrap();
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0]["type"], "text");
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(blocks[1]["data"], encode_base64(b"PNG"));
    assert_eq!(blocks[2]["type"], "resource");
    assert_eq!(blocks[2]["resource"]["text"], "hello from file\n");
}

fn wait_probe(probe: &AgentProbe, wakes: &mpsc::Receiver<()>) -> Result<ProbeInfo, ProbeError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(outcome) = probe.try_recv() {
            return outcome;
        }
        if wakes
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_err()
        {
            panic!("timed out waiting for AgentProbe result");
        }
    }
}

#[test]
fn probe_agent_reports_success_and_reaps_child() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("probe.pid");
    let script = format!(
        concat!(
            "sleep 30 & echo $$ $! > {};",
            "read _;",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentInfo":{{"name":"MockAgent","version":"0.2"}},"agentCapabilities":{{"sessionCapabilities":{{"resume":{{}}}},"promptCapabilities":{{"image":true}}}}}}}}';"#,
            "sleep 30"
        ),
        pid_file.display()
    );
    let (wake, wakes) = mpsc::channel();
    let probe = AgentProbe::start(
        "/bin/sh".into(),
        vec!["-c".into(), script],
        Duration::from_secs(5),
        move || {
            let _ = wake.send(());
        },
    );
    let info = wait_probe(&probe, &wakes).unwrap();
    assert_eq!(info.protocol_version, 1);
    assert_eq!(info.agent_name.as_deref(), Some("MockAgent"));
    assert_eq!(info.agent_version.as_deref(), Some("0.2"));
    assert!(info.can_resume);
    assert!(info.prompt_capabilities.image);
    assert_eq!(
        info.summary(),
        "Connected (ACP v1, MockAgent 0.2, resume, images)"
    );

    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let (leader, helper) = pid.trim().split_once(' ').unwrap();
    crate::platform::assert_process_dead(helper);
    let proc_dir = Path::new("/proc").join(leader);
    assert!(
        !proc_dir.exists(),
        "probe child should be reaped before result is delivered"
    );
}

#[test]
fn probe_agent_reports_startup_and_stderr_failures() {
    // 1. Missing executable reports startup error cleanly.
    let (wake, wakes) = mpsc::channel();
    let missing = AgentProbe::start(
        "/definitely/missing/rustoco-agent-bin".into(),
        vec![],
        Duration::from_secs(2),
        move || {
            let _ = wake.send(());
        },
    );
    let err = wait_probe(&missing, &wakes).unwrap_err();
    assert!(
        err.message.contains("Failed to start"),
        "unexpected error: {err:?}"
    );

    // 2. Agent crashing with stderr captures stderr alongside exit status.
    let (wake, wakes) = mpsc::channel();
    let crash = AgentProbe::start(
        "/bin/sh".into(),
        vec![
            "-c".into(),
            "echo 'fatal: missing API key' >&2; exit 42".into(),
        ],
        Duration::from_secs(2),
        move || {
            let _ = wake.send(());
        },
    );
    let err = wait_probe(&crash, &wakes).unwrap_err();
    assert!(
        err.message.contains("42") || err.message.contains("exited"),
        "unexpected message: {err:?}"
    );
    assert!(
        err.stderr.contains("missing API key"),
        "expected stderr capture, got: {:?}",
        err.stderr
    );
}

#[test]
fn probe_agent_times_out_and_reaps_or_reaps_on_drop() {
    // 1. Timeout reaps a hung process.
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("hang.pid");
    let script = format!("echo $$ > {}; exec sleep 30", pid_file.display());
    let (wake, wakes) = mpsc::channel();
    let probe = AgentProbe::start(
        "/bin/sh".into(),
        vec!["-c".into(), script],
        Duration::from_millis(200),
        move || {
            let _ = wake.send(());
        },
    );
    let err = wait_probe(&probe, &wakes).unwrap_err();
    assert!(err.message.contains("Timed out"), "got: {err:?}");
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    assert!(!Path::new("/proc").join(pid.trim()).exists());

    // 2. Dropping an in-flight probe cancels and reaps immediately.
    let drop_pid_file = dir.path().join("drop.pid");
    let drop_script = format!("sleep 30 & echo $$ $! > {}; wait", drop_pid_file.display());
    let probe = AgentProbe::start(
        "/bin/sh".into(),
        vec!["-c".into(), drop_script],
        Duration::from_secs(10),
        || {},
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let pid = loop {
        if let Ok(content) = std::fs::read_to_string(&drop_pid_file)
            && !content.trim().is_empty()
        {
            break content.trim().to_owned();
        }
        assert!(Instant::now() < deadline, "probe child did not write pid");
        std::thread::sleep(Duration::from_millis(10));
    };
    let (pid, helper) = pid.split_once(' ').unwrap();
    let proc_dir = Path::new("/proc").join(pid);
    assert!(proc_dir.exists());
    drop(probe);
    crate::platform::assert_process_dead(helper);
    assert!(!proc_dir.exists(), "dropping AgentProbe should reap child");
}

#[test]
fn probe_limits_unterminated_stdout() {
    let (wake, wakes) = mpsc::channel();
    let probe = AgentProbe::start(
        "/bin/sh".into(),
        vec![
            "-c".into(),
            "read _; head -c 300000 /dev/zero; sleep 30".into(),
        ],
        Duration::from_secs(3),
        move || {
            let _ = wake.send(());
        },
    );
    let error = wait_probe(&probe, &wakes).unwrap_err();
    assert!(error.message.contains("exceeds"), "{error:?}");
}
