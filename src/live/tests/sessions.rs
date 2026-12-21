use super::*;

#[test]
fn draft_first_prompt_spawns_agent_auto_titles_and_persists_reply() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("demo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    let script = concat!(
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}\n';"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"live-1"}}\n';"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"live-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"All done"}}}}\n';"#,
        r#"printf '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}\n';"#,
        "sleep 5",
    );
    store
        .save_agents(&[Agent {
            name: "Scripted".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
        }])
        .unwrap();
    store
        .save_projects(&[Project {
            id: "proj-1".into(),
            name: "demo".into(),
            path: repo.canonicalize().unwrap(),
            expanded: true,
            default_agent: None,
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    assert_eq!(rt.state.sessions[0].session.phase, Phase::Draft);
    assert_eq!(rt.state.sessions[0].session.history.title, "New session");

    click(&mut rt, "draft");
    type_text(&mut rt, "Summarize project status");
    click(&mut rt, "send");

    // Auto-title applied immediately and agent handshake + first prompt completes.
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.sessions[0].session.phase != Phase::Ready
        || rt.state.sessions[0].session.history.messages.len() < 2
    {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(
            Instant::now() < deadline,
            "timed out waiting for scripted turn; phase={:?}, msgs={:?}",
            rt.state.sessions[0].session.phase,
            rt.state.sessions[0].session.history.messages
        );
    }
    assert_eq!(
        rt.state.sessions[0].session.history.title,
        "Summarize project status"
    );
    assert_eq!(rt.state.sessions[0].session.history.messages.len(), 3);
    assert_eq!(
        rt.state.sessions[0].session.history.messages[0],
        Message::User("Summarize project status".into())
    );
    assert_eq!(
        rt.state.sessions[0].session.history.messages[1],
        Message::Assistant("All done".into())
    );
    assert!(matches!(
        &rt.state.sessions[0].session.history.messages[2],
        Message::TurnEnd {
            stop_reason,
            duration_ms: Some(_),
        } if stop_reason == "end_turn"
    ));
    assert_eq!(
        rt.state.sessions[0].session.history.remote.as_deref(),
        Some("live-1")
    );

    // Deleting the live session stops the process and removes its file from disk.
    click(&mut rt, "delete-session");
    click(&mut rt, "confirm-delete-session");
    assert!(rt.state.sessions.is_empty());
    assert!(store.histories().unwrap().is_empty());
}

#[test]
fn approval_card_renders_context_queue_and_scoped_keyboard_shortcuts() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    // Scripted agent queues two permission requests (first with diff, second with command),
    // reads both answers, and finishes cleanly.
    let script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"perm-sess"}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"perm-sess","toolCall":{"toolCallId":"edit-1","title":"Patch Cargo.toml","kind":"edit","locations":[{"path":"Cargo.toml","line":4}],"content":[{"type":"diff","path":"Cargo.toml","oldText":"version = \"0.1.0\"\n","newText":"version = \"0.2.0\"\n"}]},"options":[{"optionId":"allow-once","name":"Allow once","kind":"allow_once"},{"optionId":"reject-once","name":"Reject once","kind":"reject_once"}]}}';"#,
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":"p2","method":"session/request_permission","params":{"sessionId":"perm-sess","toolCall":{"toolCallId":"cmd-1","title":"Run cargo test","kind":"execute","rawInput":{"command":"cargo test --offline"}},"options":[{"optionId":"allow-always","name":"Allow always","kind":"allow_always"},{"optionId":"reject-always","name":"Reject always","kind":"reject_always"}]}}';"#,
        "read ans1;",
        "read ans2;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"perm-sess","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Approved both"}}}}';"#,
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}';"#,
        "sleep 5",
    );
    store
        .save_agents(&[Agent {
            name: "Scripted".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
        }])
        .unwrap();
    store
        .save_projects(&[Project {
            id: "proj-1".into(),
            name: "repo".into(),
            path: repo.canonicalize().unwrap(),
            expanded: true,
            default_agent: None,
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    click(&mut rt, "draft");
    type_text(&mut rt, "Update version and test");
    click(&mut rt, "send");

    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.sessions[0].session.requests.len() < 2 {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(
            Instant::now() < deadline,
            "timed out waiting for permissions"
        );
    }
    advance(&mut rt, 0.1);

    // Rich approval card shows queue count, agent + kind, title, preview log, and buttons.
    assert!(rt.find("request").is_some());
    assert!(rt.find("permission-queue").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("1 of 2 pending"))
    );
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Scripted requests permission · Edit"))
    );
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Patch Cargo.toml"))
    );
    assert!(rt.find("permission-preview").is_some());
    assert!(rt.elements().iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t.contains("+version = \"0.2.0\""))
    }));

    // Preview can be collapsed and re-expanded.
    click(&mut rt, "permission-toggle-preview");
    assert!(rt.find("permission-preview").is_none());
    click(&mut rt, "permission-toggle-preview");
    assert!(rt.find("permission-preview").is_some());

    // While typing in composer, '1' and Esc must NOT trigger approval shortcuts.
    click(&mut rt, "draft");
    type_text(&mut rt, "1");
    rt.key(KeyEvent::from(Key::Escape));
    advance(&mut rt, 0.05);
    assert_eq!(rt.state.sessions[0].draft.text, "1");
    assert_eq!(rt.state.sessions[0].session.requests.len(), 2);

    // Clicking the approval card moves focus off the composer so '1' selects option 0.
    click(&mut rt, "request");
    rt.key(KeyEvent::from(Key::Text("1".into())));
    advance(&mut rt, 0.1);
    assert_eq!(rt.state.sessions[0].session.requests.len(), 1);
    // Second queued permission now displays without the queue badge and shows command preview.
    assert!(rt.find("permission-queue").is_none());
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Run cargo test"))
    );
    assert!(rt.elements().iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t.contains("cargo test --offline"))
    }));

    // Pressing Esc dismisses the second permission request when not typing in composer.
    rt.key(KeyEvent::from(Key::Escape));
    advance(&mut rt, 0.1);
    assert!(rt.state.sessions[0].session.requests.is_empty());

    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.sessions[0].session.phase != Phase::Ready {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(Instant::now() < deadline, "timed out waiting for turn end");
    }
    assert!(
        rt.state.sessions[0]
            .session
            .history
            .messages
            .contains(&Message::Assistant("Approved both".into()))
    );
}

#[test]
fn inline_stderr_diagnostic_renders_disclosure_and_reconnects_on_retry() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let marker = dir.path().join("second-try");
    let store = Store(dir.path().into());
    // First run prints diagnostics to stderr and exits 1; second run (after marker exists) succeeds.
    let script = format!(
        concat!(
            "if [ ! -f '{marker}' ]; then ",
            "echo 'Error: token expired' >&2; echo 'Please re-authenticate' >&2; exit 1; ",
            "fi; ",
            "read _; ",
            r#"printf '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}\n'; "#,
            "read _; ",
            r#"printf '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"recovered-1"}}}}\n'; "#,
            "sleep 5",
        ),
        marker = marker.display()
    );
    store
        .save_agents(&[Agent {
            name: "Flaky".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script],
        }])
        .unwrap();
    store
        .save_projects(&[Project {
            id: "proj-1".into(),
            name: "repo".into(),
            path: repo.canonicalize().unwrap(),
            expanded: true,
            default_agent: None,
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    click(&mut rt, "draft");
    type_text(&mut rt, "Hello");
    click(&mut rt, "send");

    let deadline = Instant::now() + Duration::from_secs(5);
    while !matches!(
        rt.state.sessions[0].session.phase,
        Phase::Disconnected { .. }
    ) {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(Instant::now() < deadline, "timed out waiting for failure");
    }
    advance(&mut rt, 0.1);

    // Inline diagnostic card shows error summary, Retry button, and collapsed stderr disclosure.
    assert!(rt.find("disconnected").is_some());
    assert!(rt.find("diagnostic-error").is_some());
    assert!(rt.find("diagnostic-retry").is_some());
    assert!(rt.find("stderr-toggle").is_some());
    assert!(rt.find("stderr-log").is_none());

    // Expanding stderr shows captured output in the log view.
    click(&mut rt, "stderr-toggle");
    assert!(rt.find("stderr-log").is_some());
    assert!(rt.elements().iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t.contains("Error: token expired"))
    }));

    // Allow the next launch to succeed and click Retry inside the diagnostic card.
    fs::write(&marker, b"ok").unwrap();
    click(&mut rt, "diagnostic-retry");
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.sessions[0].session.phase != Phase::Ready {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(Instant::now() < deadline, "timed out waiting for reconnect");
    }
    advance(&mut rt, 0.1);
    assert!(rt.find("disconnected").is_none());
    assert!(rt.find("disconnect").is_some());
}

#[test]
fn header_disconnect_stops_live_session_and_background_attention_distinguishes_error_vs_permission()
{
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    let script = concat!(
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}\n';"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"live-disc"}}\n';"#,
        "sleep 30",
    );
    store
        .save_agents(&[Agent {
            name: "Scripted".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
        }])
        .unwrap();
    for (idx, title) in ["Session A", "Session B"].iter().enumerate() {
        store
            .create(&History {
                title: (*title).into(),
                cwd: repo.canonicalize().unwrap(),
                agent: "Scripted".into(),
                remote: None,
                messages: vec![Message::User("Saved history".into())],
                auto_title: false,
                updated_at: 100 + idx as u64,
                config: vec![],
            })
            .unwrap();
    }

    let mut rt = boot(Store(dir.path().into()));
    // Session 0 ("Session B") is selected and Saved: Connect button visible, Disconnect absent.
    assert!(rt.find("resume").is_some());
    assert!(rt.find("disconnect").is_none());

    click(&mut rt, "resume");
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.sessions[0].session.phase != Phase::Ready {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(Instant::now() < deadline);
    }
    advance(&mut rt, 0.1);
    assert!(rt.find("disconnect").is_some());
    assert!(rt.find("resume").is_none());

    // Clicking Disconnect stops the agent, returns to Saved, and keeps history intact.
    click(&mut rt, "disconnect");
    assert_eq!(rt.state.sessions[0].session.phase, Phase::Saved);
    assert_eq!(
        rt.state.sessions[0].session.history.remote.as_deref(),
        Some("live-disc")
    );
    assert!(rt.find("resume").is_some());
    assert!(rt.find("disconnect").is_none());

    // Background attention distinguishes Disconnected (error) vs NeedsPermission distinctly.
    rt.update(|app, _| {
        let s0 = app.find_session_mut(0).unwrap();
        s0.session.phase = Phase::Disconnected {
            error: "crashed".into(),
            stderr: "boom".into(),
        };
        s0.project();
        let s1 = app.find_session_mut(1).unwrap();
        s1.session.phase = Phase::Ready;
        s1.unread = true;
        s1.project();
    });
    advance(&mut rt, 0.1);

    // Collapse project: Disconnected takes priority over Unread and shows "Disconnected" label.
    click(&mut rt, "project-proj-1");
    let badge = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("project-attention-proj-1"))
        .expect("disconnected attention badge");
    assert_eq!(badge.label.as_deref(), Some("Disconnected"));

    // Adding a pending permission on session 1 escalates above Disconnected with distinct label.
    rt.update(|app, _| {
        let s1 = app.find_session_mut(1).unwrap();
        s1.session.phase = Phase::Running;
        s1.session.requests.push_back(Permission {
            id: 1.into(),
            tool_call_id: "call-1".into(),
            title: "Approve".into(),
            kind: Some("execute".into()),
            locations: vec![],
            content: vec![],
            raw_input: None,
            options: vec![],
        });
        s1.project();
    });
    advance(&mut rt, 0.1);
    let badge = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("project-attention-proj-1"))
        .expect("permission attention badge");
    assert_eq!(badge.label.as_deref(), Some("Needs permission"));
}

#[test]
fn approval_preview_quotes_arguments_and_keeps_mixed_json_intact() {
    let preview = |raw: &str| {
        transcript::format_permission_preview(&Permission {
            id: 1.into(),
            tool_call_id: "tool".into(),
            title: "Command".into(),
            kind: Some("execute".into()),
            locations: vec![],
            content: vec![],
            raw_input: Some(raw.into()),
            options: vec![],
        })
        .unwrap()
    };
    assert_eq!(
        preview(r#"{"command":["echo","a b","","$HOME","don't"]}"#),
        "COMMAND\necho 'a b' '' '$HOME' 'don'\\''t'"
    );
    assert_eq!(preview(r#"{"cmd":["echo","a","b"]}"#), "COMMAND\necho a b");
    let mixed = r#"{"command":["echo",42]}"#;
    assert_eq!(preview(mixed), format!("COMMAND\n{mixed}"));
}
