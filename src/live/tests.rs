use super::*;
use crate::session::Permission;
use crate::storage::{History, Message, Project};
use rune::{Env, Key, KeyEvent};
use runestone::testing::{advance, click, runtime};
use std::fs;

fn boot(store: Store) -> rune::Runtime<App> {
    let mut spec = spec();
    spec.init = || {
        App::load(
            Err(std::io::Error::other("test")),
            RenderPreference::default(),
        )
    };
    let mut rt = runtime(spec, Env::new(false, 1.));
    rt.update(move |app, _| *app = App::load(Ok(store), RenderPreference::default()));
    advance(&mut rt, 0.2);
    rt
}

fn type_text(rt: &mut rune::Runtime<App>, text: &str) {
    rt.key(KeyEvent::from(Key::Text(text.into())));
    advance(rt, 0.05);
}

#[test]
fn saved_sessions_keep_separate_drafts_and_never_start_agents_on_selection() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("workspace");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    for (idx, title) in ["First", "Second"].iter().enumerate() {
        store
            .create(&History {
                agent: "Offline fixture".into(),
                cwd: repo.clone(),
                title: (*title).into(),
                remote: Some((*title).into()),
                messages: vec![
                    Message::User("Question".into()),
                    Message::Assistant("Answer".into()),
                ],
                auto_title: false,
                updated_at: 100 + idx as u64,
            })
            .unwrap();
    }
    let mut rt = boot(store);

    // One-time migration auto-registered the session directory as proj-1.
    assert_eq!(rt.state.projects.len(), 1);
    assert_eq!(rt.state.projects[0].name, "workspace");
    assert!(rt.find("project-proj-1").is_some());
    assert!(rt.find("resume").is_some());
    assert!(rt.find("mode-replay").is_none());

    // Most recent session ("Second", id 0) is selected initially.
    assert_eq!(rt.state.page, Page::Session(0));
    click(&mut rt, "draft");
    type_text(&mut rt, "unsent");
    click(&mut rt, "session-1");
    assert_eq!(rt.state.page, Page::Session(1));
    assert!(rt.state.find_session(1).unwrap().draft.text.is_empty());
    click(&mut rt, "session-0");
    assert_eq!(rt.state.find_session(0).unwrap().draft.text, "unsent");
    assert!(
        rt.state
            .sessions
            .iter()
            .all(|s| s.session.phase == Phase::Saved)
    );
    click(&mut rt, "settings");
    assert!(rt.find("save-agent").is_some());
}

#[test]
fn project_add_collapse_persistence_and_remove_preserves_disk_files() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("my-repo");
    fs::create_dir(&repo).unwrap();
    let marker = repo.join("README.md");
    fs::write(&marker, "keep me").unwrap();

    let store = Store(dir.path().into());
    store
        .save_agents(&[Agent {
            name: "Alpha".into(),
            program: "/bin/true".into(),
            args: vec![],
        }])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    assert_eq!(rt.state.page, Page::Empty);
    assert!(rt.find("empty-state").is_some());

    // Open Add project dialog and verify validation error on nonexistent path.
    click(&mut rt, "add-project");
    assert!(rt.find("add-project-path").is_some());
    click(&mut rt, "add-project-path");
    type_text(&mut rt, "/definitely/not/a/real/rustoco-dir");
    click(&mut rt, "confirm-add-project");
    assert!(rt.find("dialog-error").is_some());
    assert!(rt.state.projects.is_empty());

    // Enter valid folder path and submit.
    rt.update(|app, _| app.add_project_path = TextEdit::new(repo.to_str().unwrap()));
    advance(&mut rt, 0.05);
    click(&mut rt, "confirm-add-project");
    assert_eq!(rt.state.projects.len(), 1);
    assert_eq!(rt.state.projects[0].id, "proj-1");
    assert_eq!(rt.state.projects[0].name, "my-repo");
    assert!(rt.state.projects[0].expanded);
    // Adding a project opens a draft session immediately.
    let active = rt.state.active_session_id().unwrap();
    assert_eq!(
        rt.state.find_session(active).unwrap().session.phase,
        Phase::Draft
    );

    // Toggle collapse and verify persistence across restart.
    click(&mut rt, "project-proj-1");
    assert!(!rt.state.projects[0].expanded);
    assert!(rt.find(&format!("session-{active}")).is_none());
    let reloaded = store.projects().unwrap();
    assert_eq!(reloaded.len(), 1);
    assert!(!reloaded[0].expanded);

    // Remove project via project menu + confirmation dialog.
    click(&mut rt, "project-menu-proj-1");
    click(&mut rt, "menu-project-remove");
    click(&mut rt, "confirm-remove-project");
    assert!(rt.state.projects.is_empty());
    assert!(store.projects().unwrap().is_empty());
    // User files on disk must never be touched.
    assert!(repo.is_dir());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "keep me");
}

#[test]
fn orphan_sessions_remain_accessible_when_projects_file_exists() {
    let dir = tempfile::tempdir().unwrap();
    let repo_a = dir.path().join("repo-a");
    let repo_b = dir.path().join("repo-b");
    fs::create_dir(&repo_a).unwrap();
    fs::create_dir(&repo_b).unwrap();

    let store = Store(dir.path().into());
    store
        .save_projects(&[Project {
            id: "proj-1".into(),
            name: "repo-a".into(),
            path: repo_a.canonicalize().unwrap(),
            expanded: true,
            default_agent: None,
        }])
        .unwrap();
    store
        .create(&History {
            title: "Orphan thread".into(),
            cwd: repo_b.canonicalize().unwrap(),
            agent: "Alpha".into(),
            remote: None,
            messages: vec![Message::User("Hello".into())],
            auto_title: false,
            updated_at: 200,
        })
        .unwrap();

    let mut rt = boot(store);
    assert_eq!(rt.state.projects.len(), 1);
    assert_eq!(rt.state.orphan_sessions().len(), 1);
    assert!(rt.find("project-orphans").is_some());
    assert!(rt.find("session-0").is_some());
    click(&mut rt, "session-0");
    assert_eq!(rt.state.page, Page::Session(0));
}

#[test]
fn collapsed_project_shows_attention_indicator_for_running_and_permission() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    store
        .create(&History {
            title: "Background task".into(),
            cwd: repo.canonicalize().unwrap(),
            agent: "Alpha".into(),
            remote: None,
            messages: vec![],
            auto_title: false,
            updated_at: 100,
        })
        .unwrap();

    let mut rt = boot(store);
    click(&mut rt, "project-proj-1");
    assert!(rt.find("project-attention-proj-1").is_none());

    // Running child session surfaces attention indicator on collapsed project.
    rt.update(|app, _| app.sessions[0].session.phase = Phase::Running);
    advance(&mut rt, 0.1);
    assert!(rt.find("project-attention-proj-1").is_some());
    let children = rt.state.sessions_for_project(&rt.state.projects[0]);
    assert_eq!(
        App::attention_for(&children),
        Some(ProjectAttention::Running)
    );

    // Pending permission escalates attention priority.
    rt.update(|app, _| {
        app.sessions[0].session.requests.push_back(Permission {
            id: 1.into(),
            title: "Run tests".into(),
            options: vec![],
        });
    });
    advance(&mut rt, 0.1);
    let children = rt.state.sessions_for_project(&rt.state.projects[0]);
    assert_eq!(
        App::attention_for(&children),
        Some(ProjectAttention::NeedsPermission)
    );
    assert!(rt.find("project-attention-proj-1").is_some());
}

#[test]
fn draft_reuses_blank_switches_agent_renames_and_deletes_session() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("app");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    store
        .save_agents(&[
            Agent {
                name: "FirstAgent".into(),
                program: "/bin/true".into(),
                args: vec![],
            },
            Agent {
                name: "SecondAgent".into(),
                program: "/bin/true".into(),
                args: vec![],
            },
        ])
        .unwrap();
    store
        .save_projects(&[Project {
            id: "proj-1".into(),
            name: "app".into(),
            path: repo.canonicalize().unwrap(),
            expanded: true,
            default_agent: Some("SecondAgent".into()),
        }])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    // Initial draft honors project.default_agent.
    assert_eq!(rt.state.sessions.len(), 1);
    assert_eq!(rt.state.sessions[0].session.history.agent, "SecondAgent");

    // Clicking '+' while an untouched blank draft exists reuses it.
    click(&mut rt, "project-new-proj-1");
    assert_eq!(rt.state.sessions.len(), 1);

    // Switch agent before the first turn.
    click(&mut rt, "draft-agent-0");
    assert_eq!(rt.state.sessions[0].session.history.agent, "FirstAgent");

    // Rename via session menu dialog.
    click(&mut rt, "session-menu-0");
    click(&mut rt, "menu-session-rename");
    rt.update(|app, _| app.rename_input = TextEdit::new("Refactor sidebar"));
    advance(&mut rt, 0.05);
    click(&mut rt, "confirm-rename-session");
    assert_eq!(
        rt.state.sessions[0].session.history.title,
        "Refactor sidebar"
    );
    assert!(!rt.state.sessions[0].session.history.auto_title);

    // Delete via header delete button + confirmation dialog.
    click(&mut rt, "delete-session");
    click(&mut rt, "confirm-delete-session");
    assert!(rt.state.sessions.is_empty());
    assert_eq!(rt.state.page, Page::Empty);
}

#[test]
fn sidebar_arrow_keys_are_scoped_to_sidebar() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    for (idx, title) in ["Older", "Newer"].iter().enumerate() {
        store
            .create(&History {
                title: (*title).into(),
                cwd: repo.canonicalize().unwrap(),
                agent: "Alpha".into(),
                remote: None,
                messages: vec![],
                auto_title: false,
                updated_at: 100 + idx as u64,
            })
            .unwrap();
    }
    let mut rt = boot(store);
    assert_eq!(rt.state.page, Page::Session(0));

    // Focus composer: Down/Up must not switch sessions.
    click(&mut rt, "draft");
    rt.key(KeyEvent::from(Key::Down));
    advance(&mut rt, 0.05);
    assert_eq!(rt.state.page, Page::Session(0));

    // Focus a sidebar row: Down switches to the next session, Up switches back.
    click(&mut rt, "session-0");
    rt.key(KeyEvent::from(Key::Down));
    advance(&mut rt, 0.05);
    assert_eq!(rt.state.page, Page::Session(1));
    rt.key(KeyEvent::from(Key::Up));
    advance(&mut rt, 0.05);
    assert_eq!(rt.state.page, Page::Session(0));
}

#[test]
fn background_completion_marks_unread_and_clears_on_select() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    for (idx, title) in ["Background", "Foreground"].iter().enumerate() {
        store
            .create(&History {
                title: (*title).into(),
                cwd: repo.canonicalize().unwrap(),
                agent: "Alpha".into(),
                remote: None,
                messages: vec![],
                auto_title: false,
                updated_at: 100 + idx as u64,
            })
            .unwrap();
    }
    let mut rt = boot(store);
    // "Foreground" (updated_at 101) is id 0 and selected; "Background" is id 1.
    assert_eq!(rt.state.page, Page::Session(0));
    rt.update(|app, _| {
        let bg = app.find_session_mut(1).unwrap();
        bg.session.phase = Phase::Ready;
        bg.unread = true;
    });
    advance(&mut rt, 0.1);
    assert_eq!(
        rt.state.find_session(1).unwrap().status_kind(),
        transcript::SessionStatus::Unread
    );
    assert_eq!(
        rt.state.find_session(1).unwrap().sidebar_status(),
        "Completed"
    );

    // Collapsed project shows unread attention indicator.
    click(&mut rt, "project-proj-1");
    assert!(rt.find("project-attention-proj-1").is_some());
    let children = rt.state.sessions_for_project(&rt.state.projects[0]);
    assert_eq!(
        App::attention_for(&children),
        Some(ProjectAttention::Unread)
    );

    // Re-expand and select the background session: unread clears.
    click(&mut rt, "project-proj-1");
    click(&mut rt, "session-1");
    assert!(!rt.state.find_session(1).unwrap().unread);
    assert_eq!(
        rt.state.find_session(1).unwrap().status_kind(),
        transcript::SessionStatus::Ready
    );
}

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
    assert_eq!(
        rt.state.sessions[0].session.history.messages,
        vec![
            Message::User("Summarize project status".into()),
            Message::Assistant("All done".into()),
        ]
    );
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
fn consecutive_tool_calls_expand_individually() {
    let history = History {
        agent: "Fixture".into(),
        cwd: "/tmp".into(),
        title: "Work".into(),
        remote: None,
        messages: ["Read", "Write"]
            .iter()
            .map(|name| Message::Tool {
                id: name.to_string(),
                title: name.to_string(),
                status: "completed".into(),
                detail: "OK".into(),
            })
            .collect(),
        auto_title: false,
        updated_at: 0,
    };
    let mut c = Conversation::new(0, Session::restore("unused".into(), history));
    assert_eq!(c.rows.len(), 1);
    c.toggle(c.rows[0].id, true);
    assert_eq!(c.rows.len(), 3);
    c.toggle(c.rows[1].id, true);
    let runestone::transcript::Body::Disclosure(d) = &c.rows[1].body else {
        panic!()
    };
    assert!(d.log.is_some());
}
