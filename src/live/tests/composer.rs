use super::*;

#[test]
fn composer_agent_model_and_mode_pickers_persist_and_recall_project_defaults() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let rpc_log = dir.path().join("agent-rpc.log");
    let store = Store(dir.path().into());

    // Scripted agent supports grouped model options, flat mode options, and thought_level,
    // handles set_config_option (rejecting "bad-mode" non-fatally), emits a live
    // current_mode_update, and logs every incoming RPC line.
    let script = format!(
        concat!(
            "read _; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}'; "#,
            "read _; ",
            r#"printf '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"sess-%s","configOptions":[{{"id":"model","name":"Model","description":"Choose a language model","category":"model","type":"select","currentValue":"claude-sonnet","options":[{{"group":"anthropic","name":"Anthropic","options":[{{"value":"claude-sonnet","name":"Claude Sonnet","description":"Fast balanced"}},{{"value":"claude-opus","name":"Claude Opus","description":"Deep reasoning"}}]}},{{"group":"openai","name":"OpenAI","options":[{{"value":"gpt-5","name":"GPT-5"}}]}}]}},{{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"code","options":[{{"value":"code","name":"Code"}},{{"value":"plan","name":"Plan"}},{{"value":"bad-mode","name":"Restricted"}}]}},{{"id":"thought_level","name":"Reasoning","category":"thought_level","type":"select","currentValue":"medium","options":[{{"value":"low","name":"Low"}},{{"value":"medium","name":"Medium"}},{{"value":"high","name":"High"}}]}}]}}}}\n' "$$"; "#,
            "while IFS= read -r line; do ",
            "printf '%s\n' \"$line\" >> '{log}'; ",
            r#"id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p'); "#,
            "case \"$line\" in ",
            "*session/set_config_option*bad-mode*) ",
            r#"printf '{{"jsonrpc":"2.0","id":%s,"error":{{"code":-32602,"message":"Restricted mode unavailable"}}}}\n' "$id"; "#,
            ";; ",
            "*session/set_config_option*claude-opus*) ",
            r#"printf '{{"jsonrpc":"2.0","id":%s,"result":{{"configOptions":[{{"id":"model","name":"Model","category":"model","type":"select","currentValue":"claude-opus","options":[{{"group":"anthropic","name":"Anthropic","options":[{{"value":"claude-sonnet","name":"Claude Sonnet"}},{{"value":"claude-opus","name":"Claude Opus"}}]}},{{"group":"openai","name":"OpenAI","options":[{{"value":"gpt-5","name":"GPT-5"}}]}}]}},{{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"code","options":[{{"value":"code","name":"Code"}},{{"value":"plan","name":"Plan"}},{{"value":"bad-mode","name":"Restricted"}}]}},{{"id":"thought_level","name":"Reasoning","category":"thought_level","type":"select","currentValue":"medium","options":[{{"value":"low","name":"Low"}},{{"value":"medium","name":"Medium"}},{{"value":"high","name":"High"}}]}}]}}}}\n' "$id"; "#,
            ";; ",
            "*session/set_config_option*plan*) ",
            r#"printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"; "#,
            ";; ",
            "*session/prompt*) ",
            r#"printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"sess-%s","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Reply ok"}}}}}}}}\n' "$$"; "#,
            r#"printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "$id"; "#,
            ";; ",
            "esac; ",
            "done",
        ),
        log = rpc_log.display()
    );
    store
        .save_agents(&[
            Agent {
                name: "UnusedAgent".into(),
                program: "/bin/false".into(),
                args: vec![],
            },
            Agent {
                name: "ConfigAgent".into(),
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script],
            },
        ])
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
    assert_eq!(rt.state.sessions[0].session.phase, Phase::Draft);
    assert_eq!(rt.state.sessions[0].session.history.agent, "UnusedAgent");

    // On Draft: editable composer agent selector is shown; no config pickers yet.
    assert!(rt.find("composer-agent").is_some());
    assert!(rt.find("composer-config-model").is_none());
    click(&mut rt, "composer-agent");
    assert!(rt.find("composer-agent-option-1").is_some());
    click(&mut rt, "composer-agent-option-1");
    assert_eq!(rt.state.sessions[0].session.history.agent, "ConfigAgent");
    // Switching draft agent persists project.default_agent immediately.
    let saved_projects = store.projects().unwrap();
    assert_eq!(
        saved_projects[0].default_agent.as_deref(),
        Some("ConfigAgent")
    );

    // Send first prompt -> spawns ConfigAgent, advertises model/mode/thought_level.
    click(&mut rt, "draft");
    type_text(&mut rt, "Hello config");
    click(&mut rt, "send");

    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.sessions[0].session.phase != Phase::Ready
        || rt.state.sessions[0].session.history.messages.len() < 3
    {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(Instant::now() < deadline, "timed out waiting for Ready");
    }
    advance(&mut rt, 0.1);

    // Once bound to history: editable agent selector is replaced by read-only label,
    // and advertised model / mode / thought_level pickers appear.
    assert!(rt.find("composer-agent").is_none());
    assert!(rt.find("composer-agent-readonly").is_some());
    assert!(rt.find("composer-config-model").is_some());
    assert!(rt.find("composer-config-mode").is_some());
    assert!(rt.find("composer-config-thought_level").is_some());

    // A sibling draft predates the change and must pick it up at first submit.
    rt.update(|app, _| {
        app.create_draft_in_project("proj-1").unwrap();
    });
    // Open grouped Model popover -> verifies group headers and selects "Claude Opus" (index 1).
    click(&mut rt, "composer-config-model");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Anthropic"))
    );
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("OpenAI"))
    );
    click(&mut rt, "composer-config-option-1");

    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.sessions[0].session.is_switching_config()
        || rt.state.sessions[0].session.history.config_display("model") != Some("Claude Opus")
    {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(
            Instant::now() < deadline,
            "timed out waiting for model switch"
        );
    }
    advance(&mut rt, 0.1);

    // Project defaults now remember model = claude-opus for ConfigAgent.
    let saved_projects = store.projects().unwrap();
    assert_eq!(
        saved_projects[0]
            .agent_defaults
            .get("ConfigAgent")
            .and_then(|m| m.get("model"))
            .map(String::as_str),
        Some("claude-opus")
    );

    // Open Mode popover and select rejected "bad-mode" (index 2): non-fatal error, stays Ready!
    click(&mut rt, "composer-config-mode");
    click(&mut rt, "composer-config-option-2");
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.sessions[0].session.is_switching_config() || rt.state.error.is_none() {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(
            Instant::now() < deadline,
            "timed out waiting for rejected mode error"
        );
    }
    assert!(
        rt.state
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Restricted mode unavailable"))
    );
    assert_eq!(rt.state.sessions[0].session.phase, Phase::Ready);
    assert_eq!(
        rt.state.sessions[0].session.history.config_display("mode"),
        Some("Code")
    );

    // A second rejection arrives after switching to the sibling draft.
    rt.update(|app, tx| {
        app.select_config_option(0, "mode".into(), "bad-mode".into());
        app.select(1, tx);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rt.state.sessions[0].unread {
        advance(&mut rt, 0.05);
        assert!(Instant::now() < deadline);
    }
    assert!(rt.state.error.is_none());
    assert_eq!(rt.state.sessions[0].sidebar_status(), "Error");
    click(&mut rt, "session-0");
    assert!(
        rt.state
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Restricted mode unavailable"))
    );

    // Disconnect -> interactive pickers disappear, read-only saved config chips remain visible.
    click(&mut rt, "disconnect");
    assert_eq!(rt.state.sessions[0].session.phase, Phase::Saved);
    assert!(rt.find("composer-config-model").is_none());
    assert!(rt.find("composer-saved-config-model").is_some());
    assert!(rt.find("composer-saved-config-mode").is_some());
    assert!(rt.elements().iter().any(|e| {
        e.key.as_deref() == Some("session-subtitle")
            && e.text
                .as_deref()
                .is_some_and(|t| t.contains("ConfigAgent") && t.contains("Claude Opus"))
    }));

    // Reuse the draft in the same project -> recalls default_agent ("ConfigAgent") AND applies
    // saved default model ("claude-opus") on Ready before sending its first prompt!
    click(&mut rt, "project-new-proj-1");
    let second_id = rt.state.active_session_id().unwrap();
    assert_eq!(second_id, 1);
    assert_eq!(
        rt.state
            .find_session(second_id)
            .unwrap()
            .session
            .history
            .agent,
        "ConfigAgent"
    );
    click(&mut rt, "draft");
    type_text(&mut rt, "Second session prompt");
    click(&mut rt, "send");

    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.find_session(second_id).unwrap().session.phase != Phase::Ready
        || rt
            .state
            .find_session(second_id)
            .unwrap()
            .session
            .history
            .messages
            .len()
            < 3
    {
        advance(&mut rt, 0.05);
        std::thread::sleep(Duration::from_millis(10));
        assert!(
            Instant::now() < deadline,
            "timed out waiting for second session"
        );
    }
    assert_eq!(
        rt.state
            .find_session(second_id)
            .unwrap()
            .session
            .history
            .config_display("model"),
        Some("Claude Opus")
    );
}

#[test]
fn composer_pickers_hide_unadvertised_disable_while_running_and_fit_narrow_window() {
    use crate::acp;
    use crate::session::PollOutcome;

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    store
        .create(&History {
            title: "Narrow layout".into(),
            cwd: repo.canonicalize().unwrap(),
            agent: "Claude".into(),
            remote: Some("r-1".into()),
            messages: vec![Message::User("Hi".into())],
            auto_title: false,
            updated_at: 100,
            config: vec![],
        })
        .unwrap();

    let mut rt = boot_sized(store, (800., 540.));

    // Live session with NO advertised options hides all config pickers.
    rt.update(|app, _| {
        app.sessions[0].session.phase = Phase::Ready;
    });
    advance(&mut rt, 0.1);
    assert!(rt.find("composer-config-model").is_none());
    assert!(rt.find("composer-config-mode").is_none());

    // Advertise model + mode + thought_level with long names and check layout bounds at 800x540.
    rt.update(|app, _| {
        let mut out = PollOutcome::default();
        app.sessions[0].session.apply(
            acp::Event::ConfigOptions(vec![
                acp::ConfigOption {
                    id: "model".into(),
                    name: "Model".into(),
                    description: None,
                    category: Some("model".into()),
                    current_value: "claude-opus-4-5-extended".into(),
                    choices: vec![
                        acp::ConfigChoice {
                            value: "claude-opus-4-5-extended".into(),
                            name: "Claude Opus 4.5 Extended Reasoning".into(),
                            description: None,
                            group: None,
                        },
                        acp::ConfigChoice {
                            value: "claude-sonnet".into(),
                            name: "Claude Sonnet".into(),
                            description: None,
                            group: None,
                        },
                    ],
                    source: acp::ConfigOptionSource::ConfigOption,
                },
                acp::ConfigOption {
                    id: "mode".into(),
                    name: "Mode".into(),
                    description: None,
                    category: Some("mode".into()),
                    current_value: "code".into(),
                    choices: vec![
                        acp::ConfigChoice {
                            value: "code".into(),
                            name: "Code".into(),
                            description: None,
                            group: None,
                        },
                        acp::ConfigChoice {
                            value: "plan".into(),
                            name: "Plan".into(),
                            description: None,
                            group: None,
                        },
                    ],
                    source: acp::ConfigOptionSource::ConfigOption,
                },
                acp::ConfigOption {
                    id: "thought_level".into(),
                    name: "Reasoning".into(),
                    description: None,
                    category: Some("thought_level".into()),
                    current_value: "high".into(),
                    choices: vec![
                        acp::ConfigChoice {
                            value: "low".into(),
                            name: "Low".into(),
                            description: None,
                            group: None,
                        },
                        acp::ConfigChoice {
                            value: "high".into(),
                            name: "High".into(),
                            description: None,
                            group: None,
                        },
                    ],
                    source: acp::ConfigOptionSource::ConfigOption,
                },
            ]),
            &mut out,
        );
    });
    advance(&mut rt, 0.1);

    let send_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("send"))
        .expect("send button visible")
        .rect;
    let model_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("composer-config-model"))
        .expect("model picker visible")
        .rect;
    assert!(
        send_rect[0] + send_rect[2] <= 800.5,
        "send button overflowed narrow window: {send_rect:?}"
    );
    assert!(
        model_rect[2] > 20. && model_rect[0] + model_rect[2] <= send_rect[0] + 1.0,
        "model picker overlapped send button: model={model_rect:?}, send={send_rect:?}"
    );

    // Server-initiated current_mode_update reflects live in the composer mode picker.
    rt.update(|app, _| {
        let mut out = PollOutcome::default();
        app.sessions[0]
            .session
            .apply(acp::Event::CurrentMode("plan".into()), &mut out);
    });
    advance(&mut rt, 0.1);
    assert!(rt.elements().iter().any(|e| {
        e.key.as_deref() == Some("composer-config-mode") && e.label.as_deref() == Some("Mode: Plan")
    }));

    // While Running, config pickers are disabled and clicking them does not open a popover.
    rt.update(|app, _| {
        app.sessions[0].session.phase = Phase::Running;
    });
    advance(&mut rt, 0.1);
    let model_btn = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("composer-config-model"))
        .unwrap();
    assert!(
        model_btn.disabled,
        "model picker must be disabled while running"
    );
    click(&mut rt, "composer-config-model");
    assert!(rt.find("composer-config-option-0").is_none());
}

#[test]
fn composer_attachments_chips_persist_per_session_paste_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();

    let store = Store(dir.path().into());
    store
        .save_projects(&[Project {
            id: "proj-1".into(),
            name: "repo".into(),
            path: repo.canonicalize().unwrap(),
            expanded: true,
            default_agent: Some("Local".into()),
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();
    store
        .save_agents(&[Agent {
            name: "Local".into(),
            program: "/bin/true".into(),
            args: vec![],
        }])
        .unwrap();
    for (idx, title) in ["Session A", "Session B"].iter().enumerate() {
        store
            .create(&History {
                title: (*title).into(),
                cwd: repo.canonicalize().unwrap(),
                agent: "Local".into(),
                remote: Some(format!("rem-{idx}")),
                messages: vec![Message::User("Hello".into())],
                auto_title: false,
                updated_at: 100 + idx as u64,
                config: vec![],
            })
            .unwrap();
    }

    let mut rt = boot(Store(dir.path().into()));
    assert_eq!(rt.state.page, Page::Session(0));

    // Open Attach popover, validate invalid path error, then add a relative project file.
    click(&mut rt, "composer-attach");
    assert!(rt.find("attach-path-input").is_some());
    type_text(&mut rt, "missing.rs");
    click(&mut rt, "attach-path-confirm");
    assert!(rt.find("attach-error").is_some());

    rt.update(|app, _| app.attach_path_input = TextEdit::new("src/lib.rs"));
    advance(&mut rt, 0.05);
    click(&mut rt, "attach-path-confirm");
    assert!(rt.find("composer-attachments").is_some());
    assert!(rt.find("attachment-chip-0").is_some());

    // Paste a PNG image via Rune's ClipboardContent hook.
    let png = [
        &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
        &[0, 0, 0, 2, 0, 0, 0, 3],
    ]
    .concat();
    let clip_img = rune::ClipboardImage::from_png(png).unwrap();
    let clip = rune::ClipboardContent::new("").with_image(clip_img);
    rt.update(move |app, tx| {
        assert!(app.handle_composer_paste(&clip, tx));
    });
    advance(&mut rt, 0.05);
    assert!(rt.find("attachment-chip-1").is_some());
    assert_eq!(rt.state.find_session(0).unwrap().attachments.len(), 2);

    // Also type draft text and verify both draft and attachments stay isolated per session.
    click(&mut rt, "draft");
    type_text(&mut rt, "Check attached");
    click(&mut rt, "session-1");
    assert_eq!(rt.state.page, Page::Session(1));
    assert!(rt.find("composer-attachments").is_none());
    assert!(rt.state.find_session(1).unwrap().attachments.is_empty());

    click(&mut rt, "session-0");
    assert_eq!(
        rt.state.find_session(0).unwrap().draft.text,
        "Check attached"
    );
    assert_eq!(rt.state.find_session(0).unwrap().attachments.len(), 2);
    assert!(rt.find("attachment-chip-0").is_some());
    assert!(rt.find("attachment-chip-1").is_some());

    // Remove the first attachment chip via its × button.
    click(&mut rt, "attachment-remove-0");
    assert_eq!(rt.state.find_session(0).unwrap().attachments.len(), 1);
    assert!(rt.find("attachment-chip-0").is_some());
    assert!(rt.find("attachment-chip-1").is_none());
}

#[test]
fn composer_at_mentions_shift_enter_and_structured_acp_send() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join(".gitignore"), "ignored.log\n").unwrap();
    fs::write(repo.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(repo.join("src/view.rs"), "// view file\n").unwrap();
    fs::create_dir(repo.join("docs")).unwrap();
    fs::write(repo.join("docs/Release"), "wrong file").unwrap();
    fs::write(repo.join("docs/Release Notes.md"), "correct file").unwrap();
    fs::write(repo.join("ignored.log"), "do not index\n").unwrap();

    let capture = dir.path().join("captured-prompt.json");
    let script = format!(
        concat!(
            "read _;",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{"promptCapabilities":{{"image":true,"embeddedContext":true}}}}}}}}';"#,
            "read _;",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"mention-1"}}}}';"#,
            "read -r prompt_line;",
            "printf '%s' \"$prompt_line\" > {};",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"mention-1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Reviewed view"}}}}}}}}';"#,
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn"}}}}';"#,
            "sleep 5"
        ),
        capture.display()
    );

    let store = Store(dir.path().into());
    store
        .save_projects(&[Project {
            id: "proj-1".into(),
            name: "repo".into(),
            path: repo.canonicalize().unwrap(),
            expanded: true,
            default_agent: Some("MentionAgent".into()),
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();
    store
        .save_agents(&[Agent {
            name: "MentionAgent".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script],
        }])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    click(&mut rt, "draft");
    type_text(&mut rt, "Check @vi");

    // Wait for background project indexer to populate suggestions.
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.find("suggest-item-0").is_none() {
        advance(&mut rt, 0.05);
        assert!(
            Instant::now() < deadline,
            "mention popover did not populate"
        );
    }
    assert!(rt.elements().iter().any(|e| {
        e.key.as_deref() == Some("suggest-item-0") && e.label.as_deref() == Some("src/view.rs")
    }));

    // Enter while popover is open accepts the suggestion without submitting the prompt!
    rt.key(KeyEvent::from(Key::Enter));
    advance(&mut rt, 0.05);
    assert!(rt.find("composer-suggest-list").is_none());
    let active = rt.state.active_session_id().unwrap();
    assert_eq!(
        rt.state.find_session(active).unwrap().draft.text,
        "Check @src/view.rs "
    );
    assert_eq!(
        rt.state.find_session(active).unwrap().session.phase,
        Phase::Draft
    );

    type_text(&mut rt, "@Notes");
    rt.key(KeyEvent::from(Key::Tab));
    advance(&mut rt, 0.05);
    assert_eq!(
        rt.state.find_session(active).unwrap().draft.text,
        "Check @src/view.rs @\"docs/Release Notes.md\" "
    );

    // Shift+Enter inserts a newline without submitting.
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    advance(&mut rt, 0.05);
    type_text(&mut rt, "please");
    assert_eq!(
        rt.state.find_session(active).unwrap().draft.text,
        "Check @src/view.rs @\"docs/Release Notes.md\" \nplease"
    );
    assert_eq!(
        rt.state.find_session(active).unwrap().session.phase,
        Phase::Draft
    );

    // Plain Enter now submits the prompt and encodes the @ mention as an embedded ACP resource.
    rt.key(KeyEvent::from(Key::Enter));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture.exists() || rt.state.find_session(active).unwrap().session.phase != Phase::Ready
    {
        advance(&mut rt, 0.05);
        assert!(Instant::now() < deadline, "prompt did not finish");
    }

    let wire: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&capture).unwrap()).unwrap();
    let blocks = wire["params"]["prompt"].as_array().unwrap();
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[2]["resource"]["text"], "correct file");
    assert_eq!(blocks[0]["type"], "text");
    assert_eq!(
        blocks[0]["text"],
        "Check @src/view.rs @\"docs/Release Notes.md\" \nplease"
    );
    assert_eq!(blocks[1]["type"], "resource");
    assert_eq!(blocks[1]["resource"]["text"], "// view file\n");

    // Transcript bubble renders the @ mention chip alongside the user message.
    assert!(rt.find("message-attachment-0").is_some());
}

#[test]
fn composer_slash_commands_and_skills_popover_navigation_and_escape() {
    use crate::acp;
    use crate::session::PollOutcome;

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join(".agents/skills/review")).unwrap();
    fs::create_dir_all(repo.join(".agents/skills/lint")).unwrap();
    fs::write(
        repo.join(".agents/skills/review/SKILL.md"),
        "---\nname: review\ndescription: Local duplicate\n---\nBody",
    )
    .unwrap();
    fs::write(
        repo.join(".agents/skills/lint/SKILL.md"),
        "---\nname: lint\ndescription: Run project linter\n---\nBody",
    )
    .unwrap();

    let store = Store(dir.path().into());
    store
        .save_projects(&[Project {
            id: "proj-1".into(),
            name: "repo".into(),
            path: repo.canonicalize().unwrap(),
            expanded: true,
            default_agent: Some("Local".into()),
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();
    store
        .save_agents(&[Agent {
            name: "Local".into(),
            program: "/bin/true".into(),
            args: vec![],
        }])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    let active = rt.state.active_session_id().unwrap();
    rt.update(|app, _| {
        let mut out = PollOutcome::default();
        let conv = app.find_session_mut(active).unwrap();
        conv.session.phase = Phase::Ready;
        conv.session.apply(
            acp::Event::AvailableCommands(vec![
                acp::AvailableCommand {
                    name: "review".into(),
                    description: "Review git diff".into(),
                    input_hint: Some("branch".into()),
                },
                acp::AvailableCommand {
                    name: "test".into(),
                    description: "Run test suite".into(),
                    input_hint: None,
                },
            ]),
            &mut out,
        );
    });
    advance(&mut rt, 0.05);

    // Type `/` to trigger commands & skills popover.
    click(&mut rt, "draft");
    type_text(&mut rt, "/");
    assert!(rt.find("composer-suggest-list").is_some());
    assert!(rt.elements().iter().any(|e| {
        e.key.as_deref() == Some("suggest-item-0") && e.label.as_deref() == Some("/review")
    }));
    // ACP `review` must NOT be duplicated by local `review` skill; `lint` skill is present.
    let review_count = rt
        .elements()
        .iter()
        .filter(|e| e.label.as_deref() == Some("/review"))
        .count();
    assert_eq!(review_count, 1);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.label.as_deref() == Some("/lint"))
    );

    rt.update(|app, _| {
        let commands = (0..24)
            .map(|i| acp::AvailableCommand {
                name: format!("cmd{i:02}"),
                description: "Command".into(),
                input_hint: None,
            })
            .collect();
        app.find_session_mut(active).unwrap().session.apply(
            acp::Event::AvailableCommands(commands),
            &mut PollOutcome::default(),
        );
    });
    advance(&mut rt, 0.1);
    for (key, index) in [(Key::Up, 23), (Key::Down, 0)] {
        rt.key(KeyEvent::from(key));
        advance(&mut rt, 0.4);
        let ([_, y, _, h], _) = rt.presented("popup-body").unwrap();
        let ([_, top, _, height], _) = rt.presented(&format!("suggest-item-{index}")).unwrap();
        assert!(
            top >= y - 1. && top + height <= y + h + 1.,
            "item {index}: {top}+{height}, viewport {y}+{h}"
        );
    }
    // Down arrow moves selection, Escape dismisses without losing draft text.
    rt.key(KeyEvent::from(Key::Down));
    advance(&mut rt, 0.05);
    assert_eq!(rt.state.suggest.as_ref().unwrap().selected, 1);
    rt.key(KeyEvent::from(Key::Escape));
    advance(&mut rt, 0.05);
    assert!(rt.find("composer-suggest-list").is_none());
    assert_eq!(rt.state.find_session(active).unwrap().draft.text, "/");

    // A fresh query can complete a local command.
    rt.update(|app, _| {
        app.find_session_mut(active).unwrap().draft.clear();
        app.suggest_dismissed = None;
    });
    advance(&mut rt, 0.05);
    click(&mut rt, "draft");
    type_text(&mut rt, "/lin");
    assert!(rt.find("suggest-item-0").is_some());
    rt.key(KeyEvent::from(Key::Tab));
    advance(&mut rt, 0.05);
    assert!(rt.find("composer-suggest-list").is_none());
    assert_eq!(rt.state.find_session(active).unwrap().draft.text, "/lint ");
}

#[test]
fn composer_unsupported_image_error_preserves_draft_and_attachment() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();

    let script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":false}}}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"no-img-1"}}';"#,
        "sleep 5",
    );
    let store = Store(dir.path().into());
    store
        .save_projects(&[Project {
            id: "proj-1".into(),
            name: "repo".into(),
            path: repo.canonicalize().unwrap(),
            expanded: true,
            default_agent: Some("TextOnly".into()),
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();
    store
        .save_agents(&[Agent {
            name: "TextOnly".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
        }])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    let active = rt.state.active_session_id().unwrap();
    let png = [
        &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
        &[0, 0, 0, 2, 0, 0, 0, 3],
    ]
    .concat();
    let clip =
        rune::ClipboardContent::new("").with_image(rune::ClipboardImage::from_png(png).unwrap());
    rt.update(move |app, tx| {
        assert!(app.handle_composer_paste(&clip, tx));
    });
    advance(&mut rt, 0.05);
    click(&mut rt, "draft");
    type_text(&mut rt, "Describe this screenshot");
    let file = dir.path().join("explicit-outside.txt");
    let extra = dir.path().join("extra.txt");
    fs::write(&file, "hello").unwrap();
    fs::write(&extra, "extra").unwrap();
    rt.update(|app, tx| {
        app.attach_file_path(active, file.clone()).unwrap();
        app.submit(tx);
        assert_eq!(
            app.find_session(active).unwrap().session.phase,
            Phase::Connecting
        );
        app.find_session_mut(active).unwrap().draft = TextEdit::new("later text");
        app.attach_file_path(active, file.clone()).unwrap();
        app.attach_file_path(active, extra.clone()).unwrap();
        app.show(Page::Settings);
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    while !rt.state.find_session(active).unwrap().unread {
        advance(&mut rt, 0.05);
        assert!(
            Instant::now() < deadline,
            "expected image unsupported error"
        );
    }
    assert_eq!(
        rt.state.find_session(active).unwrap().session.phase,
        Phase::Ready
    );
    assert!(rt.state.error.is_none());
    rt.update(|app, tx| app.select(active, tx));
    advance(&mut rt, 0.05);
    assert!(rt.find("error").is_some());
    assert_eq!(
        rt.state.find_session(active).unwrap().draft.text,
        "Describe this screenshot\n\nlater text"
    );
    assert_eq!(rt.state.find_session(active).unwrap().attachments.len(), 3);
    assert!(rt.find("attachment-chip-0").is_some());
}

#[test]
fn first_submit_and_agent_change_keep_project_save_errors_visible() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    store
        .save_projects(&[Project {
            id: "proj".into(),
            name: "Repo".into(),
            path: dir.path().into(),
            expanded: true,
            default_agent: None,
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();
    store
        .save_agents(&[Agent {
            name: "Test".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "read _; read _".into()],
        }])
        .unwrap();
    let mut rt = boot(store);
    fs::remove_file(dir.path().join("projects.json")).unwrap();
    fs::create_dir(dir.path().join("projects.json")).unwrap();
    rt.update(|app, tx| {
        app.set_draft_agent(0, "Test".into());
        assert!(app.error.as_deref().unwrap().contains("projects.json"));
        app.projects[0].default_agent = None;
        app.sessions[0].draft = TextEdit::new("start");
        app.submit(tx);
        assert!(app.error.as_deref().unwrap().contains("projects.json"));
    });
}

#[test]
fn startup_failure_dismisses_stale_mentions_when_restoring_unicode_text() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    fs::write(repo.join("notes.txt"), "notes").unwrap();
    let store = Store(dir.path().into());
    store
        .save_projects(&[Project {
            id: "proj".into(),
            name: "Repo".into(),
            path: repo.clone(),
            expanded: true,
            default_agent: Some("Fail".into()),
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();
    store
        .save_agents(&[Agent {
            name: "Fail".into(),
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "read _; while [ ! -f exit ]; do sleep 0.01; done; exit 1".into(),
            ],
        }])
        .unwrap();

    let mut rt = boot(store);
    let id = rt.state.active_session_id().unwrap();
    click(&mut rt, "draft");
    type_text(&mut rt, "éclair");
    click(&mut rt, "send");
    click(&mut rt, "draft");
    type_text(&mut rt, "@");
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.find("suggest-item-0").is_none() {
        advance(&mut rt, 0.05);
        assert!(Instant::now() < deadline, "expected a file suggestion");
    }

    // The old mention ends at byte 1, inside the restored é.
    fs::write(repo.join("exit"), "").unwrap();
    while rt.state.find_session(id).unwrap().draft.text == "@" {
        advance(&mut rt, 0.05);
        assert!(Instant::now() < deadline, "expected the first prompt back");
    }
    assert_eq!(rt.state.find_session(id).unwrap().draft.text, "éclair\n\n@");
    assert!(rt.find("composer-suggest-list").is_none());
    rt.key(KeyEvent::from(Key::Tab));
    advance(&mut rt, 0.05);
    assert_eq!(rt.state.find_session(id).unwrap().draft.text, "éclair\n\n@");
}
