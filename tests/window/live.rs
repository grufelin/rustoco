use super::Window;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::PathBuf,
    thread::sleep,
    time::{Duration, Instant},
};

const FIRST_PROMPT: &str = "Run the first turn";
const SECOND_PROMPT: &str = "Run the second turn";
const FIRST_CHUNK: &str = "First reply";
const BACKGROUND_REPLY: &str = "First reply continued in the background";
const APPROVED_REPLY: &str = "First reply continued in the background and was approved";
const SECOND_REPLY: &str = "Second reply only";
const RESUMED_REPLY: &str = "Reply after resuming the original session";

#[test]
#[ignore = "requires a Linux display"]
fn live_window() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("rustoco");
    fs::create_dir(&config).unwrap();
    fs::write(
        config.join("agents.json"),
        json!([{
            "name": "Window fixture",
            "program": "/bin/sh",
            "args": [
                "-c", "export RUSTOCO_WINDOW_FIXTURE=1; exec \"$@\" 3>&1 1>/dev/null",
                "window-fixture", env::current_exe().unwrap(), "--exact", "live::fixture_agent",
                "--ignored", "--nocapture",
            ],
        }])
        .to_string(),
    )
    .unwrap();

    let cwd = env::current_dir().unwrap().canonicalize().unwrap();
    let mut window = Window::launch_with(&[], home);
    window.wait("empty-state", |_| true);
    window.tap("add-project");
    type_into(&window, "add-project-path", cwd.to_str().unwrap());
    window.tap("confirm-add-project");

    window.wait("project-proj-1", |_| true);
    window.wait("session-0", |_| true);
    window.wait("draft-agent-0", |_| true);
    window.wait("composer-agent", |_| true);
    window.wait("phase", |e| e["text"] == "Draft");
    prompt(&window, FIRST_PROMPT);
    wait_text(&window, FIRST_PROMPT);
    window.wait("prose", |_| true);
    wait_text(&window, FIRST_CHUNK);

    window.tap("project-new-proj-1");
    window.wait("session-1", |_| true);
    window.wait("phase", |e| e["text"] == "Draft");
    prompt(&window, SECOND_PROMPT);
    wait_text(&window, SECOND_REPLY);
    window.wait("phase", |e| e["text"] == "Ready");
    window.wait("composer-config-model", |e| e["label"] == "Model: Fast");
    window.wait("composer-config-mode", |e| e["label"] == "Mode: Code");
    window.tap("composer-config-model");
    window.tap("composer-config-option-1");
    window.wait("composer-config-model", |e| e["label"] == "Model: Smart");
    let plan_header = window.find("Tasks 2/2", |e| {
        e["key"].as_str().is_some_and(|k| k.starts_with("trace-")) && e["label"] == "Tasks 2/2"
    });
    window.tap(plan_header["key"].as_str().unwrap());
    window.wait("tasks", |_| true);
    let edit_header = window.find("Update notes", |e| {
        e["key"].as_str().is_some_and(|k| k.starts_with("trace-")) && e["label"] == "Update notes"
    });
    window.tap(edit_header["key"].as_str().unwrap());
    window.find("diff line", |e| {
        e["text"].as_str().is_some_and(|t| t.contains("+new"))
    });

    // Permission checkpoints the first transcript while the second conversation is visible.
    fs::write(config.join("release-background"), []).unwrap();
    let original_id = until("background transcript checkpoint", || {
        fs::read_dir(config.join("sessions"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .find_map(|path| {
                let history: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
                let messages = history["messages"].as_array().unwrap();
                if !messages.contains(&json!({"Assistant": BACKGROUND_REPLY})) {
                    return None;
                }
                assert_eq!(history["title"], FIRST_PROMPT);
                assert_eq!(history["agent"], "Window fixture");
                assert_eq!(history["cwd"], json!(cwd));
                Some(history["remote"].as_str().unwrap().to_owned())
            })
    });
    let tree = window.call("tree", json!({}));
    let elements = tree["tree"]["elements"].as_array().unwrap();
    assert!(elements.iter().any(|e| e["text"] == SECOND_REPLY));
    assert!(
        !elements
            .iter()
            .any(|e| { e["key"] == "permission-0" || e["text"] == BACKGROUND_REPLY })
    );

    // Collapsing the project surfaces an attention indicator while a background session needs permission.
    window.tap("project-proj-1");
    window.wait("project-attention-proj-1", |_| true);
    window.tap("project-proj-1");

    window.tap("session-0");
    wait_text(&window, BACKGROUND_REPLY);
    window.wait("permission-0", |e| e["label"] == "Allow once");
    window.wait("permission-1", |e| e["label"] == "Reject once");
    window.wait("permission-preview", |_| true);
    window.snapshot("permission");
    window.tap("permission-0");
    wait_text(&window, APPROVED_REPLY);
    window.tap("cancel");
    window.wait("phase", |e| e["text"] == "Ready");
    window.tap("settings");
    window.wait("theme-dark", |_| true);
    window.wait("settings-restart-note", |_| true);
    window.wait("save-agent", |_| true);
    window.tap("theme-dark");
    window.tap("text-size-inc");
    window.wait("text-size-value", |e| e["text"] == "17 px");
    window.tap("reduced-motion");
    window.tap("agent-test-0");
    window.wait("agent-probe-0", |e| {
        e["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("Connected (ACP v1"))
    });
    window.tap("settings-back");
    window.wait("phase", |e| e["text"] == "Ready");

    // Reuse the on-disk configuration and transcripts after stopping the original app.
    fs::write(config.join("resume-id"), original_id).unwrap();
    let home = std::mem::replace(&mut window.home, tempfile::tempdir().unwrap());
    let socket = window.socket.clone();
    drop(window);
    fs::remove_file(socket).unwrap();

    let window = Window::launch_with(&[], home);
    window.wait("project-proj-1", |_| true);
    window.wait("session-1", |_| true);
    // Verify saved appearance preferences survived restart.
    window.tap("settings");
    window.wait("text-size-value", |e| e["text"] == "17 px");
    window.tap("settings-back");
    let original = window.find(FIRST_PROMPT, |e| {
        e["key"]
            .as_str()
            .is_some_and(|key| key.starts_with("session-"))
            && e["label"] == FIRST_PROMPT
    });
    window.tap(original["key"].as_str().unwrap());
    window.wait("phase", |e| e["text"] == "Saved");
    window.wait("composer-saved-config-model", |_| true);
    wait_text(&window, APPROVED_REPLY);
    window.tap("resume");
    window.wait("phase", |e| e["text"] == "Ready");
    window.wait("composer-config-model", |_| true);
    // Attach a file via the composer attach popover, then use `/` command and `@` file mention popovers.
    window.tap("composer-attach");
    type_into(&window, "attach-path-input", "Cargo.toml");
    window.tap("attach-path-confirm");
    window.wait("attachment-chip-0", |_| true);
    type_into(&window, "draft", "/re");
    window.wait("suggest-item-0", |e| e["label"] == "/review");
    window.tap("suggest-item-0");
    window.call(
        "input",
        json!({"events": [{"type": "type", "text": "@AGENTS.md"}], "awaitFrame": true}),
    );
    window.wait("suggest-item-0", |e| e["label"] == "AGENTS.md");
    window.tap("suggest-item-0");
    window.tap("send");
    wait_text(&window, RESUMED_REPLY);
    window.wait("message-attachment-0", |_| true);
    window.wait("phase", |e| e["text"] == "Ready");
    window.tap("disconnect");
    window.wait("phase", |e| e["text"] == "Saved");
    window.wait("composer-saved-config-model", |_| true);
    window.wait("resume", |_| true);
    wait_text(&window, RESUMED_REPLY);
}

fn wait_text(window: &Window, text: &str) {
    window.find(text, |e| e["text"] == text);
}

fn prompt(window: &Window, text: &str) {
    type_into(window, "draft", text);
    window.tap("send");
}

fn type_into(window: &Window, key: &str, text: &str) {
    window.tap(key);
    window.call(
        "input",
        json!({"events": [{"type": "type", "text": text}], "awaitFrame": true}),
    );
}

fn until<T>(description: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "Missing {description}"
        );
        sleep(Duration::from_millis(25));
    }
}

#[test]
#[ignore = "launched as a subprocess by live_window"]
fn fixture_agent() {
    if env::var_os("RUSTOCO_WINDOW_FIXTURE").is_none() {
        return;
    }
    let config = PathBuf::from(env::var_os("XDG_CONFIG_HOME").unwrap()).join("rustoco");
    let mut input = io::stdin().lock().lines();
    let mut try_read = || {
        input
            .next()
            .transpose()
            .unwrap()
            .map(|line| serde_json::from_str::<Value>(&line).unwrap())
    };
    // Keep libtest output off the ACP pipe.
    let mut output = fs::OpenOptions::new()
        .write(true)
        .open("/proc/self/fd/3")
        .unwrap();
    let mut send = |mut message: Value| {
        message["jsonrpc"] = json!("2.0");
        writeln!(output, "{message}").unwrap();
    };
    let initialize = try_read().unwrap();
    assert_eq!(initialize["method"], "initialize");
    send(json!({"id": initialize["id"], "result": {
        "protocolVersion": 1,
        "agentCapabilities": {
            "sessionCapabilities": {"resume": {}},
            "promptCapabilities": {"image": true, "embeddedContext": true},
        },
    }}));
    let mut model = "fast".to_owned();
    let mut mode = "code".to_owned();
    let config_options = |model: &str, mode: &str| {
        json!([
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": model,
                "options": [
                    { "value": "fast", "name": "Fast" },
                    { "value": "smart", "name": "Smart" },
                ],
            },
            {
                "id": "mode",
                "name": "Mode",
                "category": "mode",
                "type": "select",
                "currentValue": mode,
                "options": [
                    { "value": "code", "name": "Code" },
                    { "value": "plan", "name": "Plan" },
                ],
            },
        ])
    };
    let Some(open) = try_read() else {
        return;
    };
    assert_eq!(open["params"]["cwd"], json!(env::current_dir().unwrap()));
    let resumed = open["method"] == "session/resume";
    let session = if resumed {
        let id = fs::read_to_string(config.join("resume-id")).unwrap();
        assert_eq!(open["params"]["sessionId"], id);
        send(json!({
            "id": open["id"],
            "result": { "configOptions": config_options(&model, &mode) },
        }));
        id
    } else {
        assert_eq!(open["method"], "session/new");
        let id = format!("window-session-{}", std::process::id());
        send(json!({
            "id": open["id"],
            "result": {
                "sessionId": id,
                "configOptions": config_options(&model, &mode),
            },
        }));
        id
    };
    send(json!({"method": "session/update", "params": {
        "sessionId": session,
        "update": {
            "sessionUpdate": "available_commands_update",
            "availableCommands": [{
                "name": "review",
                "description": "Review project files",
                "input": {"hint": "path"},
            }],
        },
    }}));

    let prompt = loop {
        let msg = try_read().unwrap();
        if msg["method"] == "session/set_config_option" {
            match (
                msg["params"]["configId"].as_str(),
                msg["params"]["value"].as_str(),
            ) {
                (Some("model"), Some(v)) => model = v.to_owned(),
                (Some("mode"), Some(v)) => mode = v.to_owned(),
                _ => {}
            }
            send(json!({
                "id": msg["id"],
                "result": { "configOptions": config_options(&model, &mode) },
            }));
            continue;
        }
        break msg;
    };
    assert_eq!(prompt["method"], "session/prompt");
    assert_eq!(prompt["params"]["sessionId"], session);
    let reply = |text: &str| {
        json!({"method": "session/update", "params": {
            "sessionId": session, "update": {
                "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text},
            },
        }})
    };
    let reason = match (resumed, prompt["params"]["prompt"][0]["text"].as_str()) {
        (false, Some(FIRST_PROMPT)) => {
            send(reply(FIRST_CHUNK));
            until("background release", || {
                config.join("release-background").is_file().then_some(())
            });
            send(reply(" continued in the background"));
            send(
                json!({"id": "permission", "method": "session/request_permission", "params": {
                    "sessionId": session,
                    "toolCall": {
                        "toolCallId": "review",
                        "title": "Review fixture change",
                        "kind": "edit",
                        "locations": [{"path": "fixture.txt", "line": 1}],
                        "content": [{
                            "type": "diff",
                            "path": "fixture.txt",
                            "oldText": "before\n",
                            "newText": "after\n",
                        }],
                    },
                    "options": [
                        {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                        {"optionId": "reject", "name": "Reject once", "kind": "reject_once"},
                    ],
                }}),
            );
            let permission = try_read().unwrap();
            assert_eq!(permission["id"], "permission");
            assert_eq!(
                permission["result"]["outcome"],
                json!({"outcome": "selected", "optionId": "allow"})
            );
            send(reply(" and was approved"));
            let cancel = try_read().unwrap();
            assert_eq!(cancel["method"], "session/cancel");
            assert_eq!(cancel["params"]["sessionId"], session);
            "cancelled"
        }
        (false, Some(SECOND_PROMPT)) => {
            send(json!({"method": "session/update", "params": {
                "sessionId": session, "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": {"type": "text", "text": "**Checking status**\nAll clear"},
                },
            }}));
            send(json!({"method": "session/update", "params": {
                "sessionId": session, "update": {
                    "sessionUpdate": "plan",
                    "entries": [
                        {"content": "Inspect", "status": "completed", "priority": "high"},
                        {"content": "Reply", "status": "in_progress"},
                    ],
                },
            }}));
            send(json!({"method": "session/update", "params": {
                "sessionId": session, "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "edit-1",
                    "title": "Update notes",
                    "kind": "edit",
                    "status": "in_progress",
                    "locations": [{"path": "notes.txt", "line": 1}],
                },
            }}));
            send(json!({"method": "session/update", "params": {
                "sessionId": session, "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "edit-1",
                    "status": "completed",
                    "content": [{
                        "type": "diff",
                        "path": "notes.txt",
                        "oldText": "old\n",
                        "newText": "new\n",
                    }],
                },
            }}));
            send(json!({"method": "session/update", "params": {
                "sessionId": session, "update": {
                    "sessionUpdate": "plan",
                    "entries": [
                        {"content": "Inspect", "status": "completed"},
                        {"content": "Reply", "status": "completed"},
                    ],
                },
            }}));
            send(reply(SECOND_REPLY));
            "end_turn"
        }
        (true, Some(text)) if text.starts_with("/review ") => {
            let blocks = prompt["params"]["prompt"].as_array().unwrap();
            assert!(
                blocks.iter().any(|b| {
                    b["type"] == "resource"
                        && b["resource"]["uri"]
                            .as_str()
                            .is_some_and(|u| u.ends_with("/Cargo.toml"))
                }),
                "expected embedded Cargo.toml resource block: {blocks:?}"
            );
            assert!(
                blocks.iter().any(|b| {
                    b["type"] == "resource"
                        && b["resource"]["uri"]
                            .as_str()
                            .is_some_and(|u| u.ends_with("/AGENTS.md"))
                }),
                "expected embedded AGENTS.md mention block: {blocks:?}"
            );
            send(reply(RESUMED_REPLY));
            "end_turn"
        }
        (_, text) => panic!("unexpected fixture prompt {text:?}, resumed={resumed}"),
    };
    send(json!({"id": prompt["id"], "result": {"stopReason": reason}}));
    while let Some(line) = input.next() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        assert_eq!(
            msg["method"], "session/set_config_option",
            "unexpected command after fixture turn: {msg}"
        );
        match (
            msg["params"]["configId"].as_str(),
            msg["params"]["value"].as_str(),
        ) {
            (Some("model"), Some(v)) => model = v.to_owned(),
            (Some("mode"), Some(v)) => mode = v.to_owned(),
            _ => {}
        }
        send(json!({
            "id": msg["id"],
            "result": { "configOptions": config_options(&model, &mode) },
        }));
    }
}
