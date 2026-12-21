mod composer;
mod history;
mod projects;
mod sessions;
mod settings;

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
