use super::*;

#[test]
fn live_settings_appearance_controls_persist_and_apply_across_restart() {
    use crate::appearance::{AppearanceSettings, ThemePreference};
    use rune::ColorScheme;

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    store
        .create(&History {
            title: "Settings session".into(),
            cwd: repo.canonicalize().unwrap(),
            agent: "Alpha".into(),
            remote: None,
            messages: vec![
                Message::User("Hello".into()),
                Message::Assistant("World".into()),
            ],
            auto_title: false,
            updated_at: 100,
            config: vec![],
        })
        .unwrap();

    // Verify clean behavior at the minimum window size (800x540).
    let mut rt = boot_sized(Store(dir.path().into()), (800., 540.));
    assert_eq!(rt.state.page, Page::Session(0));
    assert_eq!(rt.state.shell.appearance.scheme(), ColorScheme::System);
    assert_eq!(rt.state.shell.appearance.base_size(), Some(16.));
    assert_eq!(rt.state.shell.appearance.reduced_motion, None);

    // Open Settings via sidebar button.
    click(&mut rt, "settings");
    assert_eq!(rt.state.page, Page::Settings);
    assert!(rt.find("settings-back").is_some());
    assert!(rt.find("theme-dark").is_some());
    assert!(rt.find("text-size-value").is_some());
    assert!(rt.find("reduced-motion").is_some());
    assert!(rt.find("settings-restart-note").is_some());
    assert!(rt.find("save-agent").is_some());

    // Switch theme to Dark, then Light, then Dark.
    click(&mut rt, "theme-dark");
    assert_eq!(rt.state.shell.appearance.scheme(), ColorScheme::Dark);
    assert_eq!(rt.state.appearance.saved().theme, ThemePreference::Dark);
    click(&mut rt, "theme-light");
    assert_eq!(rt.state.shell.appearance.scheme(), ColorScheme::Light);
    click(&mut rt, "theme-dark");
    assert_eq!(rt.state.shell.appearance.scheme(), ColorScheme::Dark);

    // Step text size up to 18 px and verify controls stay within 800 px width.
    click(&mut rt, "text-size-inc");
    click(&mut rt, "text-size-inc");
    assert_eq!(rt.state.shell.appearance.base_size(), Some(18.));
    let size_text = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("text-size-value"))
        .and_then(|e| e.text);
    assert_eq!(size_text, Some("18 px".into()));
    for key in [
        "settings-back",
        "theme-dark",
        "text-size-inc",
        "reduced-motion",
    ] {
        let rect = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing settings control {key}"))
            .rect;
        assert!(
            rect[0] >= 0. && rect[0] + rect[2] <= 800.5,
            "{key} overflowed 800px window: {rect:?}"
        );
    }

    // Toggle reduced motion on and verify overlays remain distinct and dismissible.
    click(&mut rt, "reduced-motion");
    assert_eq!(rt.state.shell.appearance.reduced_motion, Some(true));
    assert_eq!(rt.state.appearance.saved().reduced_motion, Some(true));

    click(&mut rt, "add-project");
    assert!(rt.find("add-project-path").is_some());
    rt.key(KeyEvent::from(Key::Escape));
    advance(&mut rt, 0.05);
    assert!(rt.find("add-project-path").is_none());

    // Back button returns to the remembered active session.
    click(&mut rt, "settings-back");
    assert_eq!(rt.state.page, Page::Session(0));

    // Pressing mod+i toggles Settings open and closed back to the session.
    rt.key(KeyEvent {
        key: Key::Text("i".into()),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        ..KeyEvent::from(Key::Text("i".into()))
    });
    advance(&mut rt, 0.05);
    assert_eq!(rt.state.page, Page::Settings);
    rt.key(KeyEvent {
        key: Key::Text("i".into()),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        ..KeyEvent::from(Key::Text("i".into()))
    });
    advance(&mut rt, 0.05);
    assert_eq!(rt.state.page, Page::Session(0));

    // Restart with the same config directory and verify appearance survived.
    let reloaded = boot_sized(Store(dir.path().into()), (800., 540.));
    assert_eq!(
        reloaded.state.appearance.saved(),
        AppearanceSettings {
            theme: ThemePreference::Dark,
            text_size: 18,
            reduced_motion: Some(true),
        }
    );
    assert_eq!(reloaded.state.shell.appearance.scheme(), ColorScheme::Dark);
    assert_eq!(reloaded.state.shell.appearance.base_size(), Some(18.));
    assert_eq!(reloaded.state.shell.appearance.reduced_motion, Some(true));
    let sidebar = reloaded
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("sidebar-scope"))
        .unwrap();
    assert_eq!(sidebar.fill, rune_adwaita::tokens(true).surface.panel);
}

#[test]
fn live_settings_agent_add_edit_remove_and_malformed_file_protection() {
    use crate::storage::{AgentEntry, AgentSource};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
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
    let draft_id = rt.state.active_session_id().unwrap();
    click(&mut rt, "settings");

    // 1. Add a custom agent via the Settings form.
    rt.update(move |app, _| {
        app.agent_entries.clear();
        app.find_session_mut(draft_id)
            .unwrap()
            .session
            .history
            .agent
            .clear();
    });
    advance(&mut rt, 0.05);
    let ([fx, fy, fw, fh], _) = rt.presented("form").unwrap();
    rt.wheel(fx + fw * 0.5, fy + fh * 0.5, -400.);
    advance(&mut rt, 0.05);
    click(&mut rt, "agent-name");
    type_text(&mut rt, "LocalACP");
    click(&mut rt, "program");
    type_text(&mut rt, "/bin/");
    click(&mut rt, "project-menu-proj-1");
    assert!(rt.find("menu-project-remove").is_some());
    rt.key(KeyEvent::from(Key::Escape));
    advance(&mut rt, 0.2);
    type_text(&mut rt, "echo");
    click(&mut rt, "arguments");
    type_text(&mut rt, r#"["acp"]"#);
    click(&mut rt, "save-agent");

    assert!(rt.find("agent-form-error").is_none());
    let configured = store.configured_agents().unwrap();
    assert_eq!(configured.len(), 1);
    assert_eq!(configured[0].name, "LocalACP");
    assert_eq!(configured[0].program, "/bin/echo");
    assert_eq!(configured[0].args, vec!["acp".to_owned()]);
    assert!(rt.find("agent-source-0").is_some());
    assert!(rt.find("agent-remove-0").is_some());
    assert_eq!(
        rt.state
            .find_session(draft_id)
            .unwrap()
            .session
            .history
            .agent,
        "LocalACP"
    );

    // 2. Edit and rename the custom agent in place.
    click(&mut rt, "agent-0");
    rt.update(|app, _| {
        app.form_set_for_test("LocalACP2", "/bin/true", "[]");
    });
    advance(&mut rt, 0.05);
    let ([fx, fy, fw, fh], _) = rt.presented("form").unwrap();
    rt.wheel(fx + fw * 0.5, fy + fh * 0.5, -400.);
    advance(&mut rt, 0.05);
    click(&mut rt, "save-agent");
    let configured = store.configured_agents().unwrap();
    assert_eq!(configured.len(), 1);
    assert_eq!(configured[0].name, "LocalACP2");
    assert_eq!(configured[0].program, "/bin/true");
    assert_eq!(
        rt.state
            .find_session(draft_id)
            .unwrap()
            .session
            .history
            .agent,
        "LocalACP2"
    );

    // 3. Malformed agents.json on disk must not be overwritten when Remove is clicked.
    fs::write(store.agents_path(), "{corrupt json").unwrap();
    rt.wheel(fx + fw * 0.5, fy + fh * 0.5, 400.);
    advance(&mut rt, 0.05);
    click(&mut rt, "agent-remove-0");
    assert!(rt.find("agent-form-error").is_some());
    assert_eq!(
        fs::read_to_string(store.agents_path()).unwrap(),
        "{corrupt json"
    );

    // 4. Restore valid agents.json and remove the custom agent cleanly.
    store.save_agents(&configured).unwrap();
    click(&mut rt, "agent-remove-0");
    assert!(rt.find("agent-form-error").is_none());
    assert!(store.configured_agents().unwrap().is_empty());

    // 5. Auto-discovered PATH entries show a PATH badge and omit the Remove button.
    rt.update(|app, _| {
        app.agent_entries = vec![AgentEntry {
            agent: Agent {
                name: "Discovered".into(),
                program: "/usr/bin/opencode".into(),
                args: vec!["acp".into()],
            },
            source: AgentSource::Discovered,
        }];
    });
    advance(&mut rt, 0.05);
    assert!(rt.find("agent-source-0").is_some());
    assert!(rt.find("agent-0").is_some());
    assert!(rt.find("agent-test-0").is_some());
    assert!(rt.find("agent-remove-0").is_none());
}

#[test]
fn live_settings_test_connection_reports_success_and_stderr_failure() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let good_script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"Demo","version":"1.0"},"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}';"#,
        "sleep 5",
    );
    let broken_script = "echo 'bad config flag' >&2; exit 2";
    store
        .save_agents(&[
            Agent {
                name: "GoodAgent".into(),
                program: "/bin/sh".into(),
                args: vec!["-c".into(), good_script.into()],
            },
            Agent {
                name: "BrokenAgent".into(),
                program: "/bin/sh".into(),
                args: vec!["-c".into(), broken_script.into()],
            },
        ])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    click(&mut rt, "settings");

    // 1. Test listed working agent -> reports Connected (ACP v1, ...).
    click(&mut rt, "agent-test-0");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(el) = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("agent-probe-0"))
            && el
                .text
                .as_deref()
                .is_some_and(|t| t.starts_with("Connected"))
        {
            assert_eq!(
                el.text.as_deref(),
                Some("Connected (ACP v1, Demo 1.0, resume)")
            );
            break;
        }
        advance(&mut rt, 0.05);
        assert!(
            Instant::now() < deadline,
            "timed out waiting for GoodAgent probe"
        );
    }

    // 2. Test listed broken agent -> reports failure and inline stderr.
    click(&mut rt, "agent-test-1");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if rt.find("agent-probe-1-stderr").is_some() {
            let has_stderr = rt.elements().into_iter().any(|e| {
                e.path.contains("/agent-probe-1-stderr/")
                    && e.text
                        .as_deref()
                        .is_some_and(|t| t.contains("bad config flag"))
            });
            assert!(
                has_stderr,
                "expected stderr text inside agent-probe-1-stderr"
            );
            break;
        }
        advance(&mut rt, 0.05);
        assert!(
            Instant::now() < deadline,
            "timed out waiting for BrokenAgent probe"
        );
    }

    // 3. Test form command directly without saving.
    let form_script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}';"#,
        "sleep 5",
    );
    let form_args = serde_json::to_string(&vec!["-c", form_script]).unwrap();
    rt.update(move |app, _| {
        app.form_set_for_test("Unsaved", "/bin/sh", &form_args);
    });
    advance(&mut rt, 0.05);
    let ([fx, fy, fw, fh], _) = rt.presented("form").unwrap();
    rt.wheel(fx + fw * 0.5, fy + fh * 0.5, -400.);
    advance(&mut rt, 0.05);
    click(&mut rt, "test-form-agent");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(el) = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("form-probe-status"))
            && el
                .text
                .as_deref()
                .is_some_and(|t| t.starts_with("Connected"))
        {
            assert_eq!(el.text.as_deref(), Some("Connected (ACP v1)"));
            break;
        }
        advance(&mut rt, 0.05);
        assert!(
            Instant::now() < deadline,
            "timed out waiting for form probe"
        );
    }
}

#[test]
fn failed_appearance_save_is_included_in_next_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut rt = boot(Store(dir.path().into()));
    let path = dir.path().join("appearance.json");
    fs::create_dir(&path).unwrap();
    rt.update(|app, tx| app.set_theme(ThemePreference::Dark, tx));
    assert!(rt.state.appearance.error().is_some());
    fs::remove_dir(&path).unwrap();
    rt.update(|app, _| app.set_text_size(20));
    let settings = AppearancePreference::from_config_dir(dir.path()).saved();
    assert_eq!(settings.theme, ThemePreference::Dark);
    assert_eq!(settings.text_size, 20);
}
