use super::*;
use rune::{Env, Key, KeyEvent, Runtime};
use runestone::testing::{advance, click, runtime};

fn app() -> Runtime<Simulation> {
    let mut spec = spec();
    spec.setup = None;
    let mut rt = runtime(spec, Env::new(false, 1.));
    rt.set_system_reduced_motion(true);
    rt
}

fn publish(rt: &mut Runtime<Simulation>, mode: &str, run: u64, cmd: Option<u64>, body: &str) {
    let data = BridgeSnapshot::from_json_value(json!({
        "schema_version":1,"fixture_id":"test","section":mode,"selected":"demo","run_revision":run,
        "command_id":cmd,"title":"Example","snapshot":{"thread_id":"demo","responses":[{
            "id":"turn","items":[
                {"id":"user","kind":"user","text":"Question"},
                {"id":"internal","kind":"checkpoint"},
                {"id":"call","kind":"command","title":"Read file","status":"completed"},
                {"id":"answer","kind":"assistant","text":body}
            ]
        }]}
    }))
    .unwrap();
    rt.update(move |s, tx| s.accept(data, tx));
    advance(rt, 0.2);
}

#[test]
fn disclosures_and_local_notes_survive_updates_but_not_reset() {
    let mut rt = app();
    publish(&mut rt, "replay", 0, None, "Partial");
    assert_eq!(rt.state.current().unwrap().rows.len(), 3);
    click(&mut rt, "trace-1");
    click(&mut rt, "trace-3");
    assert!(rt.find("thread-1-log-3").is_some());
    click(&mut rt, "draft");
    rt.key(KeyEvent::from(Key::Text("Note".into())));
    rt.key(KeyEvent::from(Key::Enter));
    advance(&mut rt, 0.2);
    publish(&mut rt, "replay", 0, None, "Complete");
    assert!(rt.find("thread-1-log-3").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Note"))
    );
    rt.state.pending = Some(10);
    publish(&mut rt, "replay", 0, None, "Late");
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Late"))
    );
    publish(&mut rt, "replay", 1, Some(10), "New");
    assert!(rt.find("thread-1-log-3").is_none());
    assert_eq!(rt.state.current().unwrap().rows.len(), 3);
}

#[test]
fn settings_open_above_sidebar_navigation_without_a_command_palette() {
    let mut rt = app();
    publish(&mut rt, "patterns", 0, None, "Answer");
    assert!(rt.presented("main").unwrap().0[1] < 1.);
    assert!(rt.find("commands").is_none());
    let mut shortcut = KeyEvent::from(Key::Command('k'));
    shortcut.mods = rune::Mods {
        cmd: true,
        ctrl: true,
        ..Default::default()
    };
    rt.key(shortcut);
    advance(&mut rt, 0.2);
    assert!(rt.find("command-search").is_none());
    rt.update(|_, tx| tx.select_text("message", 0..3));
    advance(&mut rt, 0.2);
    assert_eq!(rt.selection().unwrap().text(), "Que");
    let ([x, y, _, _], _) = rt.presented("settings").unwrap();
    assert!(y > rt.presented("mode-stress").unwrap().0[1]);
    click(&mut rt, "settings");
    let ([left, top, _, height], _) = rt.presented("popup-body").unwrap();
    assert!((x - left).abs() < 20. && top + height <= y);
    click(&mut rt, "scheme-trigger");
    assert_eq!(rt.selection().unwrap().text(), "Que");
    click(&mut rt, "option2");
    assert_eq!(rt.selection().unwrap().text(), "Que");
    assert_eq!(rt.state.shell.appearance.scheme(), rune::ColorScheme::Dark);
    click(&mut rt, "weight-trigger");
    click(&mut rt, "option1");
    assert_eq!(rt.state.shell.appearance.text_weight(), Some(500.));
    rt.key(KeyEvent::from(Key::Escape));
    advance(&mut rt, 0.2);
    assert!(rt.find("settings-content").is_none());
    click(&mut rt, "draft");
    rt.key(KeyEvent::from(Key::Text("Local note".into())));
    advance(&mut rt, 0.2);
    let draft = rt
        .elements()
        .into_iter()
        .find(|e| e.focused && e.text.as_deref() == Some("Local note"))
        .unwrap();
    assert_eq!(draft.text_style.unwrap().weight, 500.);
}

#[test]
fn rendering_changes_only_write_to_rustoco() {
    use rendering::RenderMode;

    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("runestone-conversation-demo/rendering");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, "cpu\n").unwrap();

    let mut preference = RenderPreference::from_config_home(dir.path());
    assert_eq!(preference.saved(), RenderMode::PreferCpu);
    preference.save(RenderMode::Gpu);
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "cpu\n");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("rustoco/rendering")).unwrap(),
        "gpu\n"
    );
    let restarted = RenderPreference::from_config_home(dir.path());
    assert_eq!(restarted.saved(), RenderMode::Gpu);
}

#[test]
fn window_rendering_choice_applies_on_restart() {
    use rendering::RenderMode;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config/rendering");
    let mut rt = app();
    rt.state.rendering = RenderPreference::read(file.clone());
    assert_eq!(rt.state.rendering.saved().cpu_first(), rune::CpuFirst::Auto);
    assert!(!file.exists());

    rt.set_render_tier(Some(rune::RenderTier::HardwareGpu));
    advance(&mut rt, 0.2);
    click(&mut rt, "settings");
    let has_restart_note = |rt: &Runtime<Simulation>| {
        rt.elements().iter().any(|element| {
            element.key.as_deref() == Some("settings-restart-note")
                && element.text.as_deref() == Some("* Restart to apply changes.")
        })
    };
    assert!(has_restart_note(&rt));
    assert!(rt.elements().iter().any(|element| {
        element.key.as_deref() == Some("window-rendering-trigger")
            && element.label.as_deref() == Some("Window rendering *")
    }));
    click(&mut rt, "window-rendering-trigger");
    click(&mut rt, "option1");

    assert_eq!(rt.state.rendering.saved(), RenderMode::PreferCpu);
    assert!(has_restart_note(&rt));
    assert_eq!(rt.render_tier(), Some(rune::RenderTier::HardwareGpu));
    let restarted = RenderPreference::read(file.clone());
    assert_eq!(restarted.saved().cpu_first(), rune::CpuFirst::Only);

    click(&mut rt, "window-rendering-trigger");
    click(&mut rt, "option2");
    assert_eq!(
        RenderPreference::read(file.clone()).saved().cpu_first(),
        rune::CpuFirst::Off
    );

    click(&mut rt, "window-rendering-trigger");
    click(&mut rt, "option0");
    assert_eq!(
        RenderPreference::read(file).saved().cpu_first(),
        rune::CpuFirst::Auto
    );
}

#[test]
fn invalid_or_unwritable_rendering_preferences_leave_a_usable_choice() {
    use rendering::RenderMode;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rendering");
    std::fs::write(&file, "unknown\n").unwrap();
    let mut preference = RenderPreference::read(file.clone());
    assert_eq!(preference.saved(), RenderMode::Automatic);
    assert!(preference.error().is_some());
    preference.save(RenderMode::PreferCpu);
    assert_eq!(
        RenderPreference::read(file.clone()).saved(),
        RenderMode::PreferCpu
    );
    assert!(preference.error().is_none());

    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    preference.save(RenderMode::Gpu);
    assert_eq!(preference.saved(), RenderMode::PreferCpu);
    assert!(preference.error().is_some());
    assert!(file.is_dir());
}

#[test]
#[ignore = "requires .data/demo-v2.sqlite and a built rustoco-simulator"]
fn recorded_catalogue_and_background_playback() {
    use std::time::{Duration, Instant};
    fn wait(rt: &mut Runtime<Simulation>, ready: impl Fn(&Simulation) -> bool) {
        let start = Instant::now();
        while !ready(&rt.state) {
            assert!(rt.state.error.is_none(), "{:?}", rt.state.error);
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "timed out in {:?}",
                rt.state.data.section
            );
            std::thread::sleep(Duration::from_millis(15));
            rt.frame(1. / 60.);
        }
    }
    let mut rt = runtime(spec(), Env::new(false, 1.));
    wait(&mut rt, |s| s.current().is_some());
    assert_eq!(rt.state.data.patterns.len(), 18);
    for case in rt.state.data.patterns.clone() {
        rt.update(move |s, _| s.control(json!({"select":case.id})));
        wait(&mut rt, |s| !s.busy());
        let t = rt.state.current().unwrap();
        let ids: std::collections::HashSet<_> = t.rows.iter().map(|row| row.id).collect();
        assert!(!ids.is_empty());
        assert_eq!(ids.len(), t.rows.len());
    }
    click(&mut rt, "mode-replay");
    wait(&mut rt, |s| s.data.section == Section::Replay);
    assert_eq!(rt.state.current().unwrap().rows.len(), 1);
    let initial = rt.state.data.playback.progress.cursor;
    click(&mut rt, "play");
    wait(&mut rt, |s| s.data.playback.progress.cursor > initial);
    click(&mut rt, "mode-stress");
    wait(&mut rt, |s| s.data.section == Section::Stress);
    click(&mut rt, "populate");
    wait(&mut rt, |s| {
        !s.busy() && s.data.threads.iter().filter(|c| c.running).count() > 1
    });
    assert_eq!(rt.state.data.threads.len(), 10);
    click(&mut rt, "case-1");
    wait(&mut rt, |s| {
        s.data.selected.as_deref() == Some(&s.data.threads[1].id)
    });
    advance(&mut rt, 0.5);
    assert!(
        rt.find("latest").is_none(),
        "new Stress view should follow the tail"
    );
    click(&mut rt, "clear");
    wait(&mut rt, |s| s.data.threads.is_empty());
    assert!(rt.state.current().is_none());
    click(&mut rt, "mode-replay");
    wait(&mut rt, |s| {
        s.data.section == Section::Replay
            && s.data.playback.progress.state == model::PlaybackState::Completed
    });
    assert!(rt.state.current().unwrap().rows.len() > 1);
}

#[test]
fn activity_controls_change_visible_work_and_preserve_the_answer() {
    let mut rt = app();
    let data=BridgeSnapshot::from_json_value(json!({
        "schema_version":1,"fixture_id":"test","section":"patterns","selected":"demo",
        "title":"Activity","snapshot":{"thread_id":"demo","responses":[{
            "id":"turn","status":"completed","final":"answer","items":[
                {"id":"user","kind":"user","text":"Question"},
                {"id":"call","kind":"command","title":"Read file","status":"completed"},
                {"id":"approval","kind":"attention","title":"Approval requested","text":"Read file?"},
                {"id":"answer","kind":"assistant","text":"**Done**"}
            ]
        }]}
    })).unwrap();
    rt.update(move |s, tx| s.accept(data, tx));
    advance(&mut rt, 0.2);
    assert!(rt.find("attention").is_some());
    assert!(rt.find("prose").is_some());
    click(&mut rt, "settings");
    click(&mut rt, "group-work");
    let has_text = |rt: &Runtime<Simulation>, value: &str| {
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some(value))
    };
    assert!(has_text(&rt, "Read file"));
    click(&mut rt, "expand-tools");
    assert!(has_text(&rt, "Loading…"));
    click(&mut rt, "visibility-trigger");
    click(&mut rt, "option1");
    assert!(!has_text(&rt, "Read file"));
    assert!(rt.find("attention").is_some());
    click(&mut rt, "expand-tools");
    click(&mut rt, "visibility-trigger");
    click(&mut rt, "option0");
    assert!(has_text(&rt, "Read file"));
    click(&mut rt, "fold-response");
    assert!(!has_text(&rt, "Read file"));
    assert!(rt.find("attention").is_some());
    assert!(rt.find("prose").is_some());
    assert!(has_text(&rt, "Question"));
}

#[test]
fn running_disclosure_respects_motion_and_column_width() {
    let mut spec = spec();
    spec.size = (1550., 800.);
    spec.setup = None;
    let mut rt = runtime(spec, Env::new(false, 1.));
    let data = BridgeSnapshot::from_json_value(json!({
        "schema_version":1,"fixture_id":"test","section":"patterns","selected":"demo",
        "title":"Activity","snapshot":{"thread_id":"demo","responses":[{
            "id":"turn","status":"running","items":[
                {"id":"user","kind":"user","text":"Question"},
                {"id":"call","kind":"command","title":"Read file","status":"running"}
            ]
        }]}
    }))
    .unwrap();
    rt.update(move |s, tx| s.accept(data, tx));
    advance(&mut rt, 0.2);
    let rect = |key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap()
            .rect
    };
    let header = rect("trace-1");
    let viewport = rect("thread-1");
    let bubble = rect("message");
    assert!((header[2] - 810.).abs() < 1.);
    assert!((header[0] + header[2] / 2. - viewport[0] - viewport[2] / 2.).abs() < 1.);
    assert!((bubble[0] + bubble[2] - header[0] - header[2]).abs() < 1.);
    let phase = |rt: &Runtime<Simulation>| {
        rt.elements().iter().find_map(|e| {
            if e.path.contains("/trace-1/") {
                e.loop_phase
            } else {
                None
            }
        })
    };
    let before = phase(&rt).expect("running indicator");
    advance(&mut rt, 0.2);
    assert_ne!(phase(&rt), Some(before));
    rt.set_system_reduced_motion(true);
    advance(&mut rt, 0.2);
    assert!(phase(&rt).is_none());
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.label.as_deref() == Some("Running"))
    );
}

#[test]
fn focus_scopes_default_to_sidebar_and_switch_by_click_or_f6() {
    let mut rt = app();
    let data = BridgeSnapshot::from_json_value(json!({
        "schema_version": 1, "fixture_id": "test", "section": "replay",
        "selected": "first", "run_revision": 0, "title": "Replay",
        "replays": [
            {"id": "first", "title": "First case"},
            {"id": "second", "title": "Second case"}
        ],
        "snapshot": {
            "thread_id": "first",
            "responses": [{
                "id": "turn",
                "items": [
                    {"id": "user", "kind": "user", "text": "Question"},
                    {"id": "answer", "kind": "assistant", "text": "Answer"}
                ]
            }]
        }
    }))
    .unwrap();
    rt.update(move |s, tx| s.accept(data, tx));
    advance(&mut rt, 0.2);

    let focused = |rt: &Runtime<Simulation>| {
        rt.elements()
            .into_iter()
            .find(|e| e.focused)
            .map(|e| (e.key.unwrap_or(e.path), e.focus_visible))
    };

    assert_eq!(focused(&rt), Some(("sidebar-scope".into(), false)));

    rt.key(KeyEvent::from(Key::Down));
    advance(&mut rt, 0.2);
    assert_eq!(focused(&rt), Some(("case-1".into(), false)));

    // Simulate an in-flight simulator reply: sidebar buttons stay enabled and hold focus.
    rt.state.pending = Some(99);
    advance(&mut rt, 0.2);
    assert_eq!(focused(&rt), Some(("case-1".into(), false)));
    rt.state.pending = None;
    advance(&mut rt, 0.2);

    // Clicking blank space in the transcript switches focus to the main area.
    let ([tx, ty, _, _], _) = rt.presented("thread-1").unwrap();
    rt.pointer_down(tx + 8., ty + 8.);
    rt.pointer_up(tx + 8., ty + 8.);
    advance(&mut rt, 0.2);
    assert_eq!(focused(&rt), Some(("thread-1".into(), false)));

    // Up/Down inside main does not jump back to sidebar.
    rt.key(KeyEvent::from(Key::Down));
    advance(&mut rt, 0.2);
    assert_eq!(focused(&rt).map(|(k, _)| k), Some("thread-1".into()));

    // Clicking composer and controls switches focus into each area.
    click(&mut rt, "draft");
    assert_eq!(focused(&rt).map(|(k, _)| k), Some("input".into()));
    click(&mut rt, "play");
    assert_eq!(focused(&rt).map(|(k, _)| k), Some("play".into()));

    // F6 cycles through all four landmarks: controls -> transcript -> composer -> sidebar -> controls.
    let mut visited = Vec::new();
    for _ in 0..4 {
        rt.key(KeyEvent::from(Key::Function(6)));
        advance(&mut rt, 0.2);
        visited.push(focused(&rt).unwrap().0);
    }
    assert_eq!(visited, vec!["thread-1", "input", "case-1", "play"]);
}
