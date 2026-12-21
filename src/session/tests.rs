use super::*;
use crate::storage::{PlanEntry, ToolContent, ToolLocation};
#[test]
fn interleaved_turns_and_permissions_stay_with_their_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let new = || {
        Session::create(
            &store,
            &Agent {
                name: "Test".into(),
                program: "example".into(),
                args: vec![],
            },
            dir.path().into(),
            "Test".into(),
        )
        .unwrap()
    };
    let mut a = new();
    let mut b = new();
    a.phase = Phase::Running;
    b.phase = Phase::Running;
    let mut out = PollOutcome::default();
    a.apply(Event::Text("fir".into()), &mut out);
    b.apply(
        Event::Permission(Permission {
            id: 1.into(),
            tool_call_id: "call-1".into(),
            title: "Review".into(),
            kind: None,
            locations: vec![],
            content: vec![],
            raw_input: None,
            options: vec![],
        }),
        &mut out,
    );
    assert!(out.permission_requested);
    a.apply(Event::Text("st".into()), &mut out);
    assert_eq!(a.history.messages, [Message::Assistant("first".into())]);
    assert!(a.requests.is_empty());
    assert_eq!(b.requests.len(), 1);
    b.apply(Event::Failed("exited".into()), &mut out);
    assert!(out.failed);
    assert!(b.requests.is_empty());
    assert!(b.answer(1.into(), Some("yes")).is_err());
    assert_eq!(a.phase, Phase::Running);
}

#[test]
fn draft_session_auto_titles_respects_manual_rename_and_deletes_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let agent = Agent {
        name: "Test".into(),
        program: "/nonexistent/agent-binary".into(),
        args: vec![],
    };

    // Draft starts unpersisted and allows switching agent.
    let mut draft = Session::draft(dir.path().into(), "Other".into());
    assert!(!draft.is_persisted());
    assert_eq!(draft.phase, Phase::Draft);
    draft.set_agent("Test".into(), BTreeMap::new()).unwrap();
    assert_eq!(draft.history.agent, "Test");

    // First prompt auto-titles and persists even if spawn fails, restoring failed prompt.
    draft
        .start_with_prompt(&store, &agent, "  Fix   broken   build\nplease ", || {})
        .unwrap();
    assert!(draft.is_persisted());
    assert_eq!(draft.history.title, "Fix broken build please");
    assert!(!draft.history.auto_title);
    assert_eq!(
        draft.take_failed_prompt().as_deref(),
        Some("  Fix   broken   build\nplease ")
    );

    // Rename persists and rejects empty titles.
    assert!(draft.rename("   ").is_err());
    draft.rename("Custom title").unwrap();
    let loaded = store.histories().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].1.as_ref().unwrap().title, "Custom title");

    // Deleting a running session removes its file and Drop does not recreate it.
    draft.phase = Phase::Running;
    draft.stop_and_delete(&store).unwrap();
    drop(draft);
    assert!(store.histories().unwrap().is_empty());

    // Manual rename before first prompt prevents auto-title overwrite.
    let mut named = Session::draft(dir.path().into(), "Test".into());
    named.rename("My explicit name").unwrap();
    named
        .start_with_prompt(&store, &agent, "First prompt text", || {})
        .unwrap();
    assert_eq!(named.history.title, "My explicit name");
}

#[test]
fn plan_replacement_partial_tool_patches_and_drop_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let agent = Agent {
        name: "Test".into(),
        program: "example".into(),
        args: vec![],
    };
    let mut session = Session::create(&store, &agent, dir.path().into(), "Trace".into()).unwrap();
    session.phase = Phase::Running;
    session.turn_started = Some(Instant::now());
    let mut out = PollOutcome::default();

    // Empty chunks are ignored; non-empty chunks coalesce.
    session.apply(Event::Thought(String::new()), &mut out);
    session.apply(Event::Thought("Step 1. ".into()), &mut out);
    session.apply(Event::Thought("Step 2.".into()), &mut out);
    assert_eq!(
        session.history.messages,
        vec![Message::Thought("Step 1. Step 2.".into())]
    );

    // Plan appears once, then updates in place even after a tool arrives.
    session.apply(
        Event::Plan(vec![
            acp::PlanEntry {
                content: "Inspect".into(),
                status: "in_progress".into(),
                priority: Some("high".into()),
            },
            acp::PlanEntry {
                content: "Patch".into(),
                status: "pending".into(),
                priority: None,
            },
        ]),
        &mut out,
    );
    session.apply(
        Event::Tool(acp::ToolUpdate {
            id: "call-1".into(),
            title: Some("Edit main".into()),
            kind: Some("edit".into()),
            status: Some("in_progress".into()),
            locations: Some(vec![acp::ToolLocation {
                path: "src/main.rs".into(),
                line: Some(10),
            }]),
            content: None,
            raw_input: Some("{\"path\":\"src/main.rs\"}".into()),
            raw_output: None,
            exit_code: None,
        }),
        &mut out,
    );
    // Partial patch omits title, kind, locations, raw_input -> all preserved.
    session.apply(
        Event::Tool(acp::ToolUpdate {
            id: "call-1".into(),
            title: None,
            kind: None,
            status: Some("completed".into()),
            locations: None,
            content: Some(vec![acp::ToolContent::Diff {
                path: "src/main.rs".into(),
                old_text: Some("a\n".into()),
                new_text: "b\n".into(),
            }]),
            raw_input: None,
            raw_output: Some("ok".into()),
            exit_code: Some(0),
        }),
        &mut out,
    );
    // Second plan update replaces entries in place without duplicating row.
    session.apply(
        Event::Plan(vec![acp::PlanEntry {
            content: "Patch".into(),
            status: "completed".into(),
            priority: None,
        }]),
        &mut out,
    );
    assert_eq!(session.history.messages.len(), 3);
    assert_eq!(
        session.history.messages[1],
        Message::Plan {
            entries: vec![PlanEntry {
                content: "Patch".into(),
                status: "completed".into(),
                priority: None,
            }],
        }
    );
    assert_eq!(
        session.history.messages[2],
        Message::Tool {
            id: "call-1".into(),
            title: "Edit main".into(),
            kind: Some("edit".into()),
            status: "completed".into(),
            detail: String::new(),
            locations: vec![ToolLocation {
                path: "src/main.rs".into(),
                line: Some(10),
            }],
            content: vec![ToolContent::Diff {
                path: "src/main.rs".into(),
                old_text: Some("a\n".into()),
                new_text: "b\n".into(),
            }],
            raw_input: Some("{\"path\":\"src/main.rs\"}".into()),
            raw_output: Some("ok".into()),
            exit_code: Some(0),
        }
    );

    // Empty plan update clears the plan in place.
    session.apply(Event::Plan(vec![]), &mut out);
    assert_eq!(
        session.history.messages[1],
        Message::Plan { entries: vec![] }
    );

    // Turn finishes with TurnEnd metadata.
    session.apply(Event::Finished("end_turn".into()), &mut out);
    assert!(matches!(
        session.history.messages.last(),
        Some(Message::TurnEnd {
            stop_reason,
            duration_ms: Some(_),
        }) if stop_reason == "end_turn"
    ));

    // Next turn creates its own separate plan without overwriting the earlier turn.
    session.phase = Phase::Running;
    session.history.messages.push(Message::User("Next".into()));
    session.apply(
        Event::Plan(vec![acp::PlanEntry {
            content: "Turn 2 step".into(),
            status: "pending".into(),
            priority: None,
        }]),
        &mut out,
    );
    assert_eq!(
        session.history.messages[1],
        Message::Plan { entries: vec![] }
    );
    assert_eq!(
        session.history.messages.last(),
        Some(&Message::Plan {
            entries: vec![PlanEntry {
                content: "Turn 2 step".into(),
                status: "pending".into(),
                priority: None,
            }],
        })
    );

    // Dropping persists dirty state even without an explicit checkpoint.
    let expected = session.history.messages.clone();
    drop(session);
    let restored = store.histories().unwrap().pop().unwrap().1.unwrap();
    assert_eq!(restored.messages, expected);
}

#[test]
fn explicit_disconnect_clears_permissions_reaps_child_and_preserves_history() {
    use std::path::Path;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    // Script emits its own PID as remote sessionId, streams a partial answer and permission request,
    // then waits until reaped.
    let script = concat!(
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}\n';"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"%s"}}\n' "$$";"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"In-flight reply"}}}}\n' "$$";"#,
        r#"printf '{"jsonrpc":"2.0","id":"perm-1","method":"session/request_permission","params":{"sessionId":"%s","toolCall":{"toolCallId":"cmd-1","title":"Run build","kind":"execute","rawInput":{"command":"cargo build"}},"options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]}}\n' "$$";"#,
        "sleep 30",
    );
    let agent = Agent {
        name: "Scripted".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
    };
    let mut session =
        Session::create(&store, &agent, dir.path().into(), "Disconnect".into()).unwrap();
    session.connect(&agent, || {});

    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready {
        session.poll();
        assert!(Instant::now() < deadline, "timed out waiting for Ready");
        std::thread::sleep(Duration::from_millis(5));
    }
    let pid = session.history.remote.clone().expect("remote pid");
    let proc_path = Path::new("/proc").join(&pid);
    assert!(proc_path.exists(), "child process should be running");

    session.prompt("Start work").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.requests.is_empty() {
        session.poll();
        assert!(
            Instant::now() < deadline,
            "timed out waiting for permission"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.requests.len(), 1);
    assert_eq!(session.requests[0].kind.as_deref(), Some("execute"));

    // Explicit disconnect clears pending permissions, reaps subprocess, preserves history,
    // and transitions back to Saved.
    session.stop();
    assert_eq!(session.phase, Phase::Saved);
    assert!(session.requests.is_empty());
    assert!(!proc_path.exists(), "child process must be reaped on stop");
    assert_eq!(session.history.remote.as_deref(), Some(pid.as_str()));
    assert!(
        session
            .history
            .messages
            .contains(&Message::Assistant("In-flight reply".into()))
    );

    // Persisted file has history and never persists pending permissions.
    let restored = store.histories().unwrap().pop().unwrap().1.unwrap();
    assert_eq!(restored.messages, session.history.messages);
    assert_eq!(restored.remote.as_deref(), Some(pid.as_str()));
}

#[test]
fn permission_enriches_missing_context_from_turn_and_drop_reaps_and_saves() {
    use std::path::Path;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let script = concat!(
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}\n';"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"%s"}}\n' "$$";"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"tool_call","toolCallId":"t-1","title":"Run cargo test","kind":"execute","locations":[{"path":"Cargo.toml","line":1}],"rawInput":{"command":"cargo test"}}}}\n' "$$";"#,
        r#"printf '{"jsonrpc":"2.0","id":"p-1","method":"session/request_permission","params":{"sessionId":"%s","toolCall":{"toolCallId":"t-1"},"options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]}}\n' "$$";"#,
        r#"printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Checkpointed before drop"}}}}\n' "$$";"#,
        "sleep 30",
    );
    let agent = Agent {
        name: "Scripted".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
    };
    let mut session =
        Session::create(&store, &agent, dir.path().into(), "Shutdown".into()).unwrap();
    session.connect(&agent, || {});

    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let pid = session.history.remote.clone().expect("remote pid");
    let proc_path = Path::new("/proc").join(&pid);
    assert!(proc_path.exists());

    session.prompt("Check").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.requests.is_empty() {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }

    // Minimal permission request inherited rich title, kind, location, and raw_input from tool_call.
    let req = session.requests.front().unwrap();
    assert_eq!(req.title, "Run cargo test");
    assert_eq!(req.kind.as_deref(), Some("execute"));
    assert_eq!(req.locations.len(), 1);
    assert_eq!(req.locations[0].path, "Cargo.toml");
    assert!(req.raw_input.as_deref().unwrap().contains("cargo test"));

    // Give the last chunk a brief moment to arrive in the channel, then drop without calling poll().
    std::thread::sleep(Duration::from_millis(50));
    drop(session);

    assert!(!proc_path.exists(), "child process must be reaped on drop");
    let restored = store.histories().unwrap().pop().unwrap().1.unwrap();
    assert!(
        restored
            .messages
            .contains(&Message::Assistant("Checkpointed before drop".into()))
    );
}

#[test]
fn startup_defaults_apply_before_first_prompt_and_preserve_config_on_disconnect() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let log_file = dir.path().join("rpc-order.log");
    // Script records each incoming RPC method/params to rpc-order.log, advertises model+mode,
    // handles set_config_option for model, rejects a later invalid choice without exiting,
    // and answers the prompt.
    let script = format!(
        concat!(
            "read _; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}'; "#,
            "read _; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s-cfg","configOptions":[{{"id":"model","name":"Model","category":"model","type":"select","currentValue":"fast","options":[{{"value":"fast","name":"Fast"}},{{"value":"smart","name":"Smart"}}]}},{{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"code","options":[{{"value":"code","name":"Code"}},{{"value":"plan","name":"Plan"}}]}}]}}}}'; "#,
            "read r3; printf '%s\n' \"$r3\" >> '{log}'; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":3,"result":{{"configOptions":[{{"id":"model","name":"Model","category":"model","type":"select","currentValue":"smart","options":[{{"value":"fast","name":"Fast"}},{{"value":"smart","name":"Smart"}}]}},{{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"code","options":[{{"value":"code","name":"Code"}},{{"value":"plan","name":"Plan"}}]}}]}}}}'; "#,
            "read r4; printf '%s\n' \"$r4\" >> '{log}'; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-cfg","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Applied smart"}}}}}}}}'; "#,
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":4,"result":{{"stopReason":"end_turn"}}}}'; "#,
            // Next user-initiated mode switch returns an error (must stay Ready!)
            "read r5; printf '%s\n' \"$r5\" >> '{log}'; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":5,"error":{{"code":-32602,"message":"Mode locked"}}}}'; "#,
            "sleep 5",
        ),
        log = log_file.display()
    );
    let agent = Agent {
        name: "Scripted".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script],
    };
    let defaults = BTreeMap::from([
        ("model".into(), "smart".into()),
        ("mode".into(), "code".into()), // already current -> must NOT send redundant RPC
        ("unknown".into(), "bogus".into()), // unadvertised -> skipped silently
        ("thought_level".into(), "high".into()), // unadvertised -> skipped silently
    ]);
    let mut session = Session::draft_with_defaults(dir.path().into(), agent.name.clone(), defaults);
    session
        .start_with_prompt(&store, &agent, "First prompt", || {})
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready || session.history.messages.len() < 3 {
        session.poll();
        assert!(
            Instant::now() < deadline,
            "timed out; phase={:?}, msgs={:?}",
            session.phase,
            session.history.messages
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    // Verify set_config_option ran BEFORE session/prompt.
    let rpc_lines: Vec<Value> = std::fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rpc_lines.len(), 2);
    assert_eq!(rpc_lines[0]["method"], "session/set_config_option");
    assert_eq!(rpc_lines[0]["params"]["configId"], "model");
    assert_eq!(rpc_lines[0]["params"]["value"], "smart");
    assert_eq!(rpc_lines[1]["method"], "session/prompt");

    assert_eq!(session.history.config_display("model"), Some("Smart"));
    assert_eq!(session.history.config_display("mode"), Some("Code"));

    // User-initiated switch rejected by agent reports non-fatal config_error and keeps session Ready.
    session.set_config_option("mode", "plan").unwrap();
    assert!(session.is_switching_config());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got_error = None;
    while session.is_switching_config() {
        let out = session.poll();
        if out.config_error.is_some() {
            got_error = out.config_error;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        got_error
            .as_deref()
            .is_some_and(|e| e.contains("Mode locked"))
    );
    assert_eq!(session.phase, Phase::Ready);
    assert_eq!(session.history.config_display("mode"), Some("Code"));

    // Disconnecting clears live options but preserves History.config on disk.
    session.stop();
    assert_eq!(session.phase, Phase::Saved);
    assert!(session.config_options().is_empty());
    assert_eq!(session.history.config_display("model"), Some("Smart"));
    let restored = store.histories().unwrap().pop().unwrap().1.unwrap();
    assert_eq!(restored.config_display("model"), Some("Smart"));
    assert_eq!(restored.config_display("mode"), Some("Code"));
}

#[test]
fn legacy_models_and_modes_switch_via_session_api_and_handle_current_mode_update() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"leg-1","models":{"currentModelId":"gpt-4","availableModels":[{"modelId":"gpt-4","name":"GPT-4"},{"modelId":"gpt-5","name":"GPT-5"}]},"modes":{"currentModeId":"code","availableModes":[{"id":"code","name":"Code"},{"id":"plan","name":"Plan"}]}}}';"#,
        "read req_model;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{}}';"#,
        "read req_mode;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"currentModeId":"plan"}}';"#,
        r#"printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"leg-1","update":{"sessionUpdate":"current_mode_update","currentModeId":"code"}}}';"#,
        "sleep 5",
    );
    let agent = Agent {
        name: "Legacy".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
    };
    let mut session = Session::create(&store, &agent, dir.path().into(), "Legacy".into()).unwrap();
    session.connect(&agent, || {});

    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.config_options().len(), 2);
    assert_eq!(session.history.config_display("model"), Some("GPT-4"));
    assert_eq!(session.history.config_display("mode"), Some("Code"));

    session.set_config_option("model", "gpt-5").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut confirmed = Vec::new();
    while session.is_switching_config() {
        let out = session.poll();
        confirmed.extend(out.confirmed_user_configs);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(confirmed, vec![("model".into(), "gpt-5".into())]);
    assert_eq!(session.history.config_display("model"), Some("GPT-5"));

    session.set_config_option("mode", "plan").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.is_switching_config() || session.history.config_display("mode") != Some("Code") {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    // Live current_mode_update switched mode back to Code cleanly.
    assert_eq!(session.history.config_display("mode"), Some("Code"));
}

#[test]
fn session_tracks_capabilities_commands_and_preserves_submission_on_capability_error() {
    use crate::{
        acp::PromptPart,
        storage::{AttachmentKind, SavedAttachment},
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":false,"embeddedContext":true}}}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"cmd-1"}}';"#,
        r#"printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cmd-1","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"review","description":"Review changes","input":{"hint":"branch"}}]}}}' ;"#,
        "read prompt;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}';"#,
        "sleep 5",
    );
    let agent = Agent {
        name: "NoImages".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
    };
    let mut session = Session::draft(dir.path().into(), "NoImages".into());
    let submission = PromptSubmission {
        text: "Look at this".into(),
        parts: vec![
            PromptPart::Text("Look at this".into()),
            PromptPart::Image {
                name: "clip.png".into(),
                mime_type: "image/png".into(),
                data: vec![1, 2, 3],
                uri: None,
            },
        ],
        saved_attachments: vec![SavedAttachment {
            name: "clip.png".into(),
            kind: AttachmentKind::Image,
            path: None,
            mime_type: Some("image/png".into()),
            bytes: Some(3),
        }],
    };
    session
        .start_with_submission(&store, &agent, submission.clone(), || {})
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut prompt_error = None;
    while session.phase != Phase::Ready || session.available_commands().is_empty() {
        let out = session.poll();
        if out.prompt_error.is_some() {
            prompt_error = out.prompt_error;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    // Agent rejected image capability without disconnecting the session!
    assert_eq!(session.phase, Phase::Ready);
    assert!(
        prompt_error
            .as_deref()
            .is_some_and(|e| e.contains("does not advertise image")),
        "got {prompt_error:?}"
    );
    assert_eq!(session.take_failed_submission(), Some(submission));
    assert!(!session.prompt_capabilities().image);
    assert!(session.prompt_capabilities().embedded_context);
    assert_eq!(session.available_commands().len(), 1);
    assert_eq!(session.available_commands()[0].name, "review");

    // Text-only prompt still succeeds on the live session.
    session.prompt("Text fallback").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(
        session.history.messages.first(),
        Some(Message::User(m)) if m.text == "Text fallback" && m.attachments.is_empty()
    ));
}

#[cfg(test)]
mod turn_tests {
    use super::*;
    use std::{fs, thread, time::Duration};

    fn scripted_turn(store: &Store, body: &str) -> Session {
        let script = format!(
            r#"
read _
echo '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}'
read _
echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s"}}}}'
read _
permission() {{
    printf '{{"jsonrpc":"2.0","id":"%s","method":"session/request_permission","params":{{"sessionId":"s","toolCall":{{"toolCallId":"t"}},"options":[{{"optionId":"allow","name":"Allow"}}]}}}}\n' "$1"
}}
update() {{
    printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s","update":%s}}}}\n' "$1"
}}
{body}
"#
        );
        let agent = Agent {
            name: "Scripted".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script],
        };
        let mut session = Session::draft(store.0.clone(), agent.name.clone());
        session
            .start_with_prompt(store, &agent, "first", || {})
            .unwrap();
        session
    }

    fn poll_until(
        session: &mut Session,
        done: impl Fn(&Session, &PollOutcome) -> bool,
    ) -> PollOutcome {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let outcome = session.poll();
            if done(session, &outcome) {
                return outcome;
            }
            assert!(
                Instant::now() < deadline,
                "phase: {:?}, requests: {:?}",
                session.phase,
                session.requests
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn withdrawn_permissions_leave_next_answerable() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(
            &store,
            r#"
permission first
permission second
permission third
echo '{"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":"third"}}'
echo '{"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":"first"}}'
read third
read first
read second
case "$third $first $second" in
    *third*cancelled*first*cancelled*second*selected*) echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}';;
esac
read _
"#,
        );
        poll_until(&mut session, |s, _| {
            s.requests.len() == 1 && s.requests[0].id == "second"
        });
        session.answer("second".into(), Some("allow")).unwrap();
        poll_until(&mut session, |_, out| out.completed_turn);
        assert!(session.requests.is_empty());
    }

    #[test]
    fn prompt_errors_allow_followup_and_preserve_terminal_tool_status() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(
            &store,
            r#"
update '{"sessionUpdate":"tool_call_update","toolCallId":"t","status":"failed"}'
update '{"sessionUpdate":"tool_call","toolCallId":"t","title":"late"}'
update '{"sessionUpdate":"tool_call","toolCallId":"t","title":"duplicate","status":"pending"}'
update '{"sessionUpdate":"tool_call","toolCallId":"u"}'
echo '{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"Try again"}}'
read _
echo '{"jsonrpc":"2.0","id":4,"result":{}}'
read _
update '{"sessionUpdate":"tool_call","toolCallId":"v","status":"running"}'
echo '{"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}'
read _
"#,
        );
        for (error, prompt) in [("Try again", "second"), ("stopReason", "third")] {
            let outcome = poll_until(&mut session, |_, out| out.prompt_error.is_some());
            assert!(outcome.prompt_error.unwrap().contains(error));
            assert_eq!(session.phase, Phase::Ready);
            assert!(session.turn_started.is_none());
            session.prompt(prompt).unwrap();
        }
        poll_until(&mut session, |_, out| out.completed_turn);
        let statuses: Vec<_> = session
            .history
            .messages
            .iter()
            .filter_map(|m| match m {
                Message::Tool { status, .. } => Some(status.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(statuses, ["failed", "cancelled", "completed"]);
    }

    #[test]
    fn agent_exit_with_inherited_pipes_clears_permission_and_settles_history() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(
            &store,
            r#"
sleep 30 &
echo $! > helper.pid
update '{"sessionUpdate":"tool_call","toolCallId":"t","status":"in_progress"}'
permission first
echo "lost agent" >&2
exit 9
"#,
        );
        poll_until(&mut session, |_, out| out.failed);
        assert!(
            matches!(&session.phase, Phase::Disconnected { error, stderr } if error.contains("exit status: 9") && stderr.contains("lost agent"))
        );
        assert!(session.requests.is_empty());
        let pid = fs::read_to_string(dir.path().join("helper.pid")).unwrap();
        crate::platform::assert_process_dead(pid.trim());
        let history = store.histories().unwrap().pop().unwrap().1.unwrap();
        assert!(
            matches!(&history.messages[1], Message::Tool { status, .. } if status == "cancelled")
        );
    }

    #[test]
    fn cancelled_turn_reloads_with_settled_tool() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(
            &store,
            r#"
update '{"sessionUpdate":"tool_call","toolCallId":"t"}'
permission first
read _
echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}'
read _
"#,
        );
        poll_until(&mut session, |s, _| !s.requests.is_empty());
        session.cancel().unwrap();
        poll_until(&mut session, |_, out| out.completed_turn);
        let history = store.histories().unwrap().pop().unwrap().1.unwrap();
        assert!(
            matches!(&history.messages[1], Message::Tool { status, .. } if status == "cancelled")
        );
    }

    #[test]
    fn stop_and_drop_checkpoint_queued_output_from_streaming_agent() {
        for explicit_stop in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let store = Store(dir.path().into());
            let mut session = scripted_turn(
                &store,
                r#"
while [ ! -f start ]; do sleep 0.01; done
update '{"sessionUpdate":"tool_call","toolCallId":"t","status":"running"}'
update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"buffered"}}'
touch streaming
while :; do update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"."}}'; done
"#,
            );
            poll_until(&mut session, |s, _| s.phase == Phase::Running);
            fs::write(dir.path().join("start"), "").unwrap();
            let start = Instant::now();
            while !dir.path().join("streaming").exists() {
                assert!(start.elapsed() < Duration::from_secs(3));
                thread::yield_now();
            }
            if explicit_stop {
                session.stop();
            } else {
                drop(session);
            }
            assert!(start.elapsed() < Duration::from_secs(3));
            let history = store.histories().unwrap().pop().unwrap().1.unwrap();
            assert!(
                matches!(&history.messages[1], Message::Tool { status, .. } if status == "cancelled")
            );
            assert!(
                matches!(&history.messages[2], Message::Assistant(text) if text.starts_with("buffered"))
            );
        }
    }

    #[test]
    fn failed_delete_keeps_saved_session_and_retry_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(&store, "read _");
        poll_until(&mut session, |s, _| s.phase == Phase::Running);
        let path = session.path.clone().unwrap();
        let backup = path.with_extension("bak");
        fs::rename(&path, &backup).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(session.stop_and_delete(&store).is_err());
        assert_eq!(session.phase, Phase::Saved);
        assert_eq!(session.path.as_ref(), Some(&path));
        fs::remove_dir(&path).unwrap();
        fs::rename(backup, &path).unwrap();
        session.rename("Recovered").unwrap();
        assert_eq!(
            store.histories().unwrap().pop().unwrap().1.unwrap().title,
            "Recovered"
        );
        session.stop_and_delete(&store).unwrap();
        drop(session);
        assert!(store.histories().unwrap().is_empty());
    }
}

#[test]
fn exit_before_first_poll_returns_the_unsent_prompt_once() {
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let script = r#"
        read _
        echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
        read _
        echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"short"}}'
    "#;
    let agent = Agent {
        name: "Short".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
    };
    let mut session = Session::draft(dir.path().into(), agent.name.clone());
    let (wake, wakes) = mpsc::channel();
    session
        .start_with_prompt(&store, &agent, "recover me", move || {
            let _ = wake.send(());
        })
        .unwrap();

    // Allow Ready and the process exit to accumulate in the same poll.
    for _ in 0..2 {
        wakes.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    assert!(session.poll().failed);
    assert_eq!(session.history.remote.as_deref(), Some("short"));
    assert!(session.history.messages.is_empty());
    assert_eq!(session.take_failed_prompt().as_deref(), Some("recover me"));
    assert_eq!(session.take_failed_prompt(), None);
}
