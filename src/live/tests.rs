use super::*;
use crate::storage::{History, Message};
use rune::{Env, Key, KeyEvent};
use runestone::testing::{advance, click, runtime};

#[test]
fn saved_sessions_keep_separate_drafts_and_never_start_agents_on_selection() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    for title in ["First", "Second"] {
        store
            .create(&History {
                agent: "Offline fixture".into(),
                cwd: dir.path().into(),
                title: title.into(),
                remote: Some(title.into()),
                messages: vec![
                    Message::User("Question".into()),
                    Message::Assistant("Answer".into()),
                ],
            })
            .unwrap();
    }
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
    assert!(rt.find("resume").is_some());
    assert!(rt.find("mode-replay").is_none());
    click(&mut rt, "draft");
    rt.key(KeyEvent::from(Key::Text("unsent".into())));
    click(&mut rt, "session-1");
    assert!(rt.state.sessions[1].draft.text.is_empty());
    click(&mut rt, "session-0");
    assert_eq!(rt.state.sessions[0].draft.text, "unsent");
    assert!(
        rt.state
            .sessions
            .iter()
            .all(|s| s.session.phase == Phase::Saved)
    );
    click(&mut rt, "settings");
    assert!(rt.find("save-agent").is_some());
    click(&mut rt, "new-session");
    assert!(rt.find("start-session").is_some());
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
