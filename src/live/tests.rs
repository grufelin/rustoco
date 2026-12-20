use super::*;
use crate::session::Permission;
use crate::storage::{History, Message, Project};
use rune::{Env, Key, KeyEvent};
use runestone::testing::{advance, click, runtime};
use std::fs;

fn boot_sized(store: Store, size: (f32, f32)) -> rune::Runtime<App> {
    let mut spec = spec();
    spec.size = size;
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

fn boot(store: Store) -> rune::Runtime<App> {
    boot_sized(store, (1160., 800.))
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
                config: vec![],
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

    rt.update(|app, _| {
        app.find_session_mut(active).unwrap().draft = TextEdit::new("keep me");
        let named = app.create_draft_in_project("proj-1").unwrap();
        app.find_session_mut(named)
            .unwrap()
            .session
            .rename("Named")
            .unwrap();
        app.create_draft_in_project("proj-1").unwrap();
        // /proc/self has no projects.json and refuses creation of temporary files.
        app.store = Some(Store("/proc/self".into()));
    });
    // Remove project via project menu + confirmation dialog.
    click(&mut rt, "project-menu-proj-1");
    click(&mut rt, "menu-project-remove");
    click(&mut rt, "confirm-remove-project");
    assert!(rt.find("dialog-error").is_some());
    assert_eq!(rt.state.projects.len(), 1);
    assert_eq!(rt.state.sessions.len(), 3);
    rt.update(|app, _| app.store = Some(Store(dir.path().into())));
    click(&mut rt, "confirm-remove-project");
    assert_eq!(rt.state.orphan_sessions().len(), 2);
    assert_eq!(rt.state.find_session(active).unwrap().draft.text, "keep me");
    assert!(
        rt.state
            .orphan_sessions()
            .iter()
            .any(|c| c.session.history.title == "Named")
    );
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
            agent_defaults: BTreeMap::new(),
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
            config: vec![],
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
            config: vec![],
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
            tool_call_id: "call-1".into(),
            title: "Run tests".into(),
            kind: Some("execute".into()),
            locations: vec![],
            content: vec![],
            raw_input: None,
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
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();

    let mut rt = boot(Store(dir.path().into()));
    // Initial draft honors project.default_agent.
    assert_eq!(rt.state.sessions.len(), 1);
    assert_eq!(rt.state.sessions[0].session.history.agent, "SecondAgent");

    // Clicking '+' while an untouched blank draft exists reuses it.
    click(&mut rt, "project-new-proj-1");
    assert_eq!(rt.state.sessions.len(), 1);

    click(&mut rt, "draft");
    type_text(&mut rt, "selected");
    rt.update(|app, _| app.sessions[0].draft.set_selection(0, 8));
    let focused =
        |rt: &rune::Runtime<App>| rt.elements().into_iter().find(|e| e.focused).unwrap().path;
    let before = focused(&rt);
    for key in [
        "project-menu-proj-1",
        "session-menu-0",
        "composer-agent",
        "composer-attach",
    ] {
        click(&mut rt, key);
        rt.key(KeyEvent::from(Key::Escape));
        advance(&mut rt, 0.1);
        let draft = &rt.state.sessions[0].draft;
        assert_eq!((draft.anchor, draft.focus), (0, 8), "{key}");
        assert_eq!(focused(&rt), before, "{key}");
    }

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
                config: vec![],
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
                config: vec![],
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

fn tool_msg(id: &str, title: &str, kind: Option<&str>, status: &str) -> Message {
    Message::Tool {
        id: id.into(),
        title: title.into(),
        kind: kind.map(str::to_owned),
        status: status.into(),
        detail: "OK".into(),
        locations: vec![],
        content: vec![],
        raw_input: None,
        raw_output: None,
        exit_code: None,
    }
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
            .map(|name| tool_msg(name, name, None, "completed"))
            .collect(),
        auto_title: false,
        updated_at: 0,
        config: vec![],
    };
    let dir = tempfile::tempdir().unwrap();
    let mut c = Conversation::new(
        0,
        Session::restore(dir.path().join("session.json"), history),
    );
    assert_eq!(c.rows.len(), 1);
    c.toggle(c.rows[0].id, true);
    assert_eq!(c.rows.len(), 3);
    c.toggle(c.rows[1].id, true);
    let runestone::transcript::Body::Disclosure(d) = &c.rows[1].body else {
        panic!()
    };
    assert!(d.log.is_some());
}

#[test]
fn reasoning_plan_grouping_and_failed_tool_projection() {
    use crate::acp;
    use crate::session::PollOutcome;
    use crate::storage::{PlanEntry, ToolContent, ToolLocation};
    use runestone::transcript::{Body, Status};

    let history = History {
        agent: "Fixture".into(),
        cwd: "/tmp".into(),
        title: "Rich trace".into(),
        remote: None,
        messages: vec![Message::User("Fix tests".into())],
        auto_title: false,
        updated_at: 0,
        config: vec![],
    };
    let dir = tempfile::tempdir().unwrap();
    let mut c = Conversation::new(
        0,
        Session::restore(dir.path().join("session.json"), history),
    );
    c.session.phase = Phase::Running;
    let mut out = PollOutcome::default();

    // 1. Standalone streaming thought starts collapsed with heading summary and Running status.
    c.session.apply(
        acp::Event::Thought("**Checking test failure**\nLine one".into()),
        &mut out,
    );
    c.project();
    assert_eq!(c.rows.len(), 2);
    let thought_row_id = c.rows[1].id;
    let Body::Disclosure(d) = &c.rows[1].body else {
        panic!("expected thought disclosure");
    };
    assert_eq!(d.title, "Checking test failure");
    assert_eq!(d.status, Status::Running);
    assert!(!d.expanded);

    // Open the standalone thought before a second work item arrives.
    c.toggle(thought_row_id, true);
    assert_eq!(c.rows.len(), 3);
    assert!(matches!(&c.rows[2].body, Body::Reasoning(t) if t.contains("Line one")));

    // 2. A command arrives -> wraps thought + command into a live work group that auto-opens
    // because the thought child was already opened!
    c.session.apply(
        acp::Event::Tool(acp::ToolUpdate {
            id: "cmd-1".into(),
            title: Some("Run tests".into()),
            kind: Some("execute".into()),
            status: Some("in_progress".into()),
            locations: None,
            content: None,
            raw_input: Some("{\"command\":\"RUST_LOG=info cargo test\"}".into()),
            raw_output: None,
            exit_code: None,
        }),
        &mut out,
    );
    c.project();
    let group_id = c.rows[1].id;
    let Body::Disclosure(group) = &c.rows[1].body else {
        panic!("expected work group header");
    };
    assert_eq!(group.title, "Running cargo");
    assert_eq!(group.status, Status::Running);
    assert!(
        group.expanded,
        "group auto-opens to keep opened child visible"
    );
    // Child thought stays open inside the group.
    assert!(c.rows.iter().any(|r| matches!(&r.body, Body::Reasoning(_))));

    // Explicitly collapsing the group hides children without erasing child open state.
    c.toggle(group_id, false);
    assert!(!c.rows.iter().any(|r| matches!(&r.body, Body::Reasoning(_))));
    c.toggle(group_id, true);
    assert!(c.rows.iter().any(|r| matches!(&r.body, Body::Reasoning(_))));

    // 3. Plan arrives as a standalone row (closing the preceding work group!).
    c.session.apply(
        acp::Event::Tool(acp::ToolUpdate {
            id: "cmd-1".into(),
            title: None,
            kind: None,
            status: Some("completed".into()),
            locations: None,
            content: None,
            raw_input: None,
            raw_output: Some("ok".into()),
            exit_code: Some(0),
        }),
        &mut out,
    );
    c.session.apply(
        acp::Event::Plan(
            vec![
                PlanEntry {
                    content: "Diagnose".into(),
                    status: "completed".into(),
                    priority: Some("high".into()),
                },
                PlanEntry {
                    content: "Patch parser".into(),
                    status: "in_progress".into(),
                    priority: None,
                },
            ]
            .into_iter()
            .map(|e| acp::PlanEntry {
                content: e.content,
                status: e.status,
                priority: e.priority,
            })
            .collect(),
        ),
        &mut out,
    );
    c.project();

    // Closed group summarizes commands without counting thoughts.
    let Body::Disclosure(closed_group) = &c.rows[1].body else {
        panic!("expected closed group");
    };
    assert_eq!(closed_group.title, "Ran 1 command");
    assert_eq!(closed_group.status, Status::Completed);

    // Plan row is standalone at depth 0, expands to Body::Tasks, and disappears when cleared.
    let plan_row = c
        .rows
        .iter()
        .find(|r| matches!(&r.body, Body::Disclosure(d) if d.title.starts_with("Tasks ")))
        .expect("plan row");
    assert_eq!(plan_row.depth, 0);
    let plan_id = plan_row.id;
    let Body::Disclosure(pd) = &plan_row.body else {
        unreachable!()
    };
    assert_eq!(pd.title, "Tasks 1/2 · Patch parser");
    assert_eq!(pd.status, Status::Running);

    c.toggle(plan_id, true);
    assert!(
        c.rows
            .iter()
            .any(|r| matches!(&r.body, Body::Tasks(steps) if steps.len() == 2))
    );

    c.session.apply(acp::Event::Plan(vec![]), &mut out);
    c.project();
    assert!(
        !c.rows
            .iter()
            .any(|r| r.id == plan_id || matches!(r.body, Body::Tasks(_)))
    );

    // Work on both sides of a cleared plan stays in one group.
    c.session.history.messages.push(Message::Tool {
        id: "e1".into(),
        title: "Edit a.rs".into(),
        kind: Some("edit".into()),
        status: "completed".into(),
        detail: String::new(),
        locations: vec![ToolLocation {
            path: "src/a.rs".into(),
            line: Some(4),
        }],
        content: vec![ToolContent::Diff {
            path: "src/a.rs".into(),
            old_text: Some("let x = 1;\n".into()),
            new_text: "let x = 2;\n".into(),
        }],
        raw_input: None,
        raw_output: None,
        exit_code: None,
    });
    c.session.history.messages.push(Message::Tool {
        id: "c2".into(),
        title: "Verify build".into(),
        kind: Some("execute".into()),
        status: "completed".into(),
        detail: String::new(),
        locations: vec![],
        content: vec![ToolContent::Text {
            text: "error[E0308]".into(),
        }],
        raw_input: Some("{\"command\":\"cargo check\"}".into()),
        raw_output: None,
        exit_code: Some(101),
    });
    c.session
        .history
        .messages
        .push(Message::Assistant("Here is what failed.".into()));
    c.session
        .apply(acp::Event::Finished("end_turn".into()), &mut out);
    c.project();

    // Group containing failed tool auto-expands with Failed status and accurate summary.
    let failed_group = c
        .rows
        .iter()
        .find(|r| matches!(&r.body, Body::Disclosure(d) if d.title == "Ran 2 commands and edited 1 file"))
        .expect("work across the cleared plan");
    let Body::Disclosure(fg) = &failed_group.body else {
        unreachable!()
    };
    assert_eq!(fg.status, Status::Failed);
    assert!(fg.expanded, "group with failed tool opens by default");
    assert!(
        c.rows
            .iter()
            .any(|r| r.depth == 1 && matches!(&r.body, Body::Disclosure(d) if d.title == "Verify build" && d.status == Status::Failed))
    );
    // Final assistant answer stays visible at depth 0; end_turn produces no noisy attention card.
    let last = c.rows.last().unwrap();
    assert_eq!(last.depth, 0);
    assert!(matches!(&last.body, Body::Assistant(t) if t == "Here is what failed."));
    assert!(
        !c.rows
            .iter()
            .any(|r| matches!(&r.body, Body::Attention { .. }))
    );
}

#[test]
fn tool_detail_formats_locations_input_unified_diff_and_output() {
    use crate::storage::{ToolContent, ToolLocation};
    use runestone::transcript::Status;

    let rendered = transcript::format_tool_detail(
        Status::Completed,
        Some("edit"),
        "",
        &[ToolLocation {
            path: "src/lib.rs".into(),
            line: Some(10),
        }],
        &[
            ToolContent::Diff {
                path: "src/lib.rs".into(),
                old_text: Some("line 1\nline 2\nline 3\n".into()),
                new_text: "line 1\nline TWO\nline 3\n".into(),
            },
            ToolContent::Text {
                text: "Saved file".into(),
            },
        ],
        Some("{\"path\":\"src/lib.rs\"}"),
        None,
        None,
    );
    assert!(rendered.contains("LOCATIONS\nsrc/lib.rs:10"));
    assert!(rendered.contains("DIFF\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@"));
    assert!(rendered.contains("-line 2\n+line TWO"));
    assert!(rendered.contains("OUTPUT\nSaved file"));

    let new_file_diff =
        transcript::format_unified_diff("src/new.rs", None, "fn a() {}\nfn b() {}\n");
    assert_eq!(
        new_file_diff,
        "--- /dev/null\n+++ b/src/new.rs\n@@ -0,0 +1,2 @@\n+fn a() {}\n+fn b() {}"
    );
}

#[test]
fn live_running_spinner_respects_reduced_motion_and_scroll_preserves_place_while_streaming() {
    use crate::acp;
    use crate::session::PollOutcome;

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());

    // Build a tall conversation so the transcript overflows the viewport.
    let mut messages = Vec::new();
    for i in 0..24 {
        messages.push(Message::User(format!("Prompt number {i}").into()));
        messages.push(Message::Assistant(format!(
            "Detailed assistant reply {i} with enough content to fill vertical space cleanly.\n\nSecond paragraph for item {i}."
        )));
    }
    messages.push(Message::Tool {
        id: "live-cmd".into(),
        title: "cargo test".into(),
        kind: Some("execute".into()),
        status: "in_progress".into(),
        detail: String::new(),
        locations: vec![],
        content: vec![],
        raw_input: Some("{\"command\":\"cargo test\"}".into()),
        raw_output: None,
        exit_code: None,
    });
    store
        .create(&History {
            title: "Scroll test".into(),
            cwd: repo.canonicalize().unwrap(),
            agent: "Alpha".into(),
            remote: None,
            messages,
            auto_title: false,
            updated_at: 100,
            config: vec![],
        })
        .unwrap();

    let mut rt = boot(store);
    rt.update(|app, _| {
        app.sessions[0].session.phase = Phase::Running;
        app.sessions[0].project();
    });
    advance(&mut rt, 0.2);

    // 1. Live running tool spinner animates when motion is enabled and stops under reduced motion.
    let tool_row_id = rt.state.sessions[0].rows.last().unwrap().id;
    let trace_key = format!("trace-{tool_row_id}");
    let spinner_phase = |rt: &rune::Runtime<App>| {
        rt.elements().iter().find_map(|e| {
            if e.path.contains(&format!("/{trace_key}/")) {
                e.loop_phase
            } else {
                None
            }
        })
    };
    let before = spinner_phase(&rt).expect("animated running spinner");
    advance(&mut rt, 0.2);
    assert_ne!(spinner_phase(&rt), Some(before));

    rt.set_system_reduced_motion(true);
    advance(&mut rt, 0.2);
    assert!(spinner_phase(&rt).is_none());
    assert!(rt.elements().iter().any(
        |e| e.path.contains(&format!("/{trace_key}/")) && e.label.as_deref() == Some("Running")
    ));

    // 2. At the bottom initially -> "latest" button is hidden.
    assert!(rt.find("latest").is_none());

    // Scroll up inside the transcript with mouse wheel -> preserves place and shows "latest".
    let ([vx, vy, vw, vh], _) = rt.presented("thread-1").unwrap();
    rt.wheel(vx + vw * 0.5, vy + vh * 0.5, 280.);
    advance(&mut rt, 0.2);
    assert!(
        rt.find("latest").is_some(),
        "Scroll to latest button should appear when scrolled up"
    );

    let first_visible_before = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.text
                .as_deref()
                .is_some_and(|t| t.starts_with("Prompt number "))
        })
        .map(|e| (e.text.unwrap(), e.rect[1]));
    assert!(first_visible_before.is_some());

    // Streaming new text while scrolled up must NOT pull the viewport back to the bottom.
    rt.update(|app, _| {
        let mut out = PollOutcome::default();
        app.sessions[0].session.apply(
            acp::Event::Text("Newly streamed tail chunk\n\nMore lines.\n\nEven more lines.".into()),
            &mut out,
        );
        app.sessions[0].project();
    });
    advance(&mut rt, 0.2);
    assert!(
        rt.find("latest").is_some(),
        "Streaming while scrolled up must keep latest button visible"
    );
    let first_visible_after = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == first_visible_before.as_ref().map(|(t, _)| t.as_str()))
        .map(|e| e.rect[1]);
    assert!(
        first_visible_after
            .is_some_and(|y| (y - first_visible_before.as_ref().unwrap().1).abs() < 2.),
        "Scroll position drifted during background streaming: before={first_visible_before:?}, after={first_visible_after:?}"
    );

    // Clicking "latest" jumps back to the bottom and hides the button.
    click(&mut rt, "latest");
    advance(&mut rt, 0.2);
    assert!(rt.find("latest").is_none());
    assert!(rt.elements().iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t.contains("Newly streamed tail chunk"))
    }));
}

#[test]
fn expanded_live_tool_plan_and_reasoning_update_in_place_and_survive_session_switch() {
    use crate::acp;
    use crate::session::PollOutcome;

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let store = Store(dir.path().into());
    store
        .create(&History {
            title: "Other".into(),
            cwd: repo.canonicalize().unwrap(),
            agent: "Alpha".into(),
            remote: None,
            messages: vec![Message::User("Hi".into()), Message::Assistant("Yo".into())],
            auto_title: false,
            updated_at: 90,
            config: vec![],
        })
        .unwrap();
    store
        .create(&History {
            title: "Active".into(),
            cwd: repo.canonicalize().unwrap(),
            agent: "Alpha".into(),
            remote: None,
            messages: vec![Message::User("Refactor".into())],
            auto_title: false,
            updated_at: 100,
            config: vec![],
        })
        .unwrap();

    let mut rt = boot(store);
    assert_eq!(rt.state.page, Page::Session(0));

    // Stream thought, plan, and a running edit tool into session 0.
    rt.update(|app, _| {
        let conv = app.find_session_mut(0).unwrap();
        conv.session.phase = Phase::Running;
        let mut out = PollOutcome::default();
        conv.session.apply(
            acp::Event::Thought("**Plan approach**\nInspect files".into()),
            &mut out,
        );
        conv.session.apply(
            acp::Event::Plan(vec![
                acp::PlanEntry {
                    content: "Read module".into(),
                    status: "completed".into(),
                    priority: Some("high".into()),
                },
                acp::PlanEntry {
                    content: "Apply edit".into(),
                    status: "in_progress".into(),
                    priority: None,
                },
            ]),
            &mut out,
        );
        conv.session.apply(
            acp::Event::Tool(acp::ToolUpdate {
                id: "edit-1".into(),
                title: Some("Update lib.rs".into()),
                kind: Some("edit".into()),
                status: Some("in_progress".into()),
                locations: Some(vec![acp::ToolLocation {
                    path: "src/lib.rs".into(),
                    line: Some(3),
                }]),
                content: None,
                raw_input: None,
                raw_output: None,
                exit_code: None,
            }),
            &mut out,
        );
        conv.project();
    });
    advance(&mut rt, 0.2);

    // Expand thought, plan, and tool rows via UI clicks.
    let thought_id = rt.state.find_session(0).unwrap().rows[1].id;
    let plan_id = rt.state.find_session(0).unwrap().rows[2].id;
    let tool_id = rt.state.find_session(0).unwrap().rows[3].id;
    click(&mut rt, &format!("trace-{thought_id}"));
    click(&mut rt, &format!("trace-{plan_id}"));
    click(&mut rt, &format!("trace-{tool_id}"));
    assert!(rt.find("reasoning").is_some());
    assert!(rt.find("tasks").is_some());
    assert!(rt.find(&format!("thread-1-log-{tool_id}")).is_some());

    // Stream updates into the already-open plan and tool; both stay open and update in place.
    rt.update(|app, _| {
        let conv = app.find_session_mut(0).unwrap();
        let mut out = PollOutcome::default();
        conv.session.apply(
            acp::Event::Plan(vec![
                acp::PlanEntry {
                    content: "Read module".into(),
                    status: "completed".into(),
                    priority: None,
                },
                acp::PlanEntry {
                    content: "Apply edit".into(),
                    status: "completed".into(),
                    priority: None,
                },
            ]),
            &mut out,
        );
        conv.session.apply(
            acp::Event::Tool(acp::ToolUpdate {
                id: "edit-1".into(),
                title: None,
                kind: None,
                status: Some("completed".into()),
                locations: None,
                content: Some(vec![acp::ToolContent::Diff {
                    path: "src/lib.rs".into(),
                    old_text: Some("let a = 1;\n".into()),
                    new_text: "let a = 2;\n".into(),
                }]),
                raw_input: None,
                raw_output: None,
                exit_code: None,
            }),
            &mut out,
        );
        conv.project();
    });
    advance(&mut rt, 0.2);
    assert!(rt.find("tasks").is_some());
    assert!(rt.find(&format!("thread-1-log-{tool_id}")).is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Tasks 2/2"))
    );
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t.contains("+let a = 2;")))
    );

    // Switch to session 1 and back to session 0: all open disclosures survive intact.
    click(&mut rt, "session-1");
    assert_eq!(rt.state.page, Page::Session(1));
    click(&mut rt, "session-0");
    assert_eq!(rt.state.page, Page::Session(0));
    assert!(rt.find("reasoning").is_some());
    assert!(rt.find("tasks").is_some());
    assert!(rt.find(&format!("thread-1-log-{tool_id}")).is_some());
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
        app.set_agent_entries(Vec::new());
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
    type_text(&mut rt, "/bin/echo");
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
        app.set_agent_entries(vec![AgentEntry {
            agent: Agent {
                name: "Discovered".into(),
                program: "/usr/bin/opencode".into(),
                args: vec!["acp".into()],
            },
            source: AgentSource::Discovered,
        }]);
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

#[test]
fn saved_tools_and_cached_project_paths_survive_missing_symlink() {
    use runestone::transcript::{Body, Status};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let alias = root.join("alias");
    std::os::unix::fs::symlink(root, &alias).unwrap();
    let store = Store(root.into());
    store
        .save_projects(&[Project {
            id: "proj".into(),
            name: "Repo".into(),
            path: alias.clone(),
            expanded: true,
            default_agent: None,
            agent_defaults: BTreeMap::new(),
        }])
        .unwrap();
    store
        .create(&History {
            agent: "Test".into(),
            cwd: root.into(),
            title: "saved".into(),
            remote: None,
            messages: vec![
                tool_msg("1", "one", None, "running"),
                tool_msg("2", "two", None, "pending"),
            ],
            auto_title: false,
            updated_at: 1,
            config: vec![],
        })
        .unwrap();
    let mut app = App::load(Ok(store), RenderPreference::default());
    fs::remove_file(alias).unwrap();
    assert_eq!(app.sessions_for_project(&app.projects[0]).len(), 1);
    assert!(app.orphan_sessions().is_empty());
    let c = &mut app.sessions[0];
    c.toggle(c.rows[0].id, true);
    assert_eq!(c.rows.len(), 3);
    assert!(
        c.rows
            .iter()
            .all(|r| matches!(&r.body, Body::Disclosure(d) if d.status == Status::Cancelled))
    );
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

#[test]
fn image_attachment_rejects_special_files() {
    let image = ComposerAttachment::File {
        path: "/dev/null".into(),
        name: "special.png".into(),
        is_image: true,
        mime_type: None,
        bytes: None,
    };
    assert!(image.to_prompt_part().unwrap_err().contains("regular file"));
}
