use super::*;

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
