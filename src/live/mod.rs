mod forms;
mod transcript;
mod view;

use crate::{
    rendering::RenderPreference,
    session::{Phase, Session},
    storage::{Agent, Store},
};
use rune::{TextEdit, Tx, Waker};
use runestone::shell::{Action, Shell};
use transcript::Conversation;

#[derive(PartialEq, Clone, Copy)]
enum Page {
    New,
    Settings,
    Session(usize),
}

struct App {
    shell: Shell,
    actions: Vec<Action<Self>>,
    rendering: RenderPreference,
    store: Option<Store>,
    agents: Vec<Agent>,
    sessions: Vec<Conversation>,
    page: Page,
    form: forms::Form,
    error: Option<String>,
    waker: Option<Waker>,
}

impl App {
    fn new() -> Self {
        Self::load(Store::open(), RenderPreference::load())
    }

    fn load(storage: std::io::Result<Store>, rendering: RenderPreference) -> Self {
        let mut shell = Shell::new(rune_adwaita::theme());
        shell.appearance.set_text_weight(Some(400.));
        shell.appearance.set_base_size(Some(16.));
        shell.sidebar_ratio = 0.26;
        let mut error = None;
        let mut agents = vec![];
        let mut sessions = vec![];
        let store = match storage {
            Ok(store) => {
                match store.agents() {
                    Ok(config) => agents = config,
                    Err(e) => error = Some(format!("Cannot load agents.json: {e}")),
                }
                match store.histories() {
                    Ok(histories) => {
                        for (path, record) in histories {
                            match record {
                                Ok(h) => sessions.push(Conversation::new(
                                    sessions.len(),
                                    Session::restore(path, h),
                                )),
                                Err(e) => {
                                    error = Some(format!("Cannot read {}: {e}", path.display()))
                                }
                            }
                        }
                    }
                    Err(e) => error = Some(format!("Cannot read sessions: {e}")),
                }
                Some(store)
            }
            Err(e) => {
                error = Some(e.to_string());
                None
            }
        };
        let page = if sessions.is_empty() {
            Page::New
        } else {
            Page::Session(0)
        };
        Self {
            shell,
            actions: vec![
                Action::new("new", "New session", "mod+n", |s: &mut Self, _| {
                    s.show(Page::New)
                }),
                Action::new("settings", "Settings", "mod+i", |s: &mut Self, _| {
                    s.show(Page::Settings)
                }),
            ],
            rendering,
            store,
            agents,
            sessions,
            page,
            form: forms::Form::new(),
            error,
            waker: None,
        }
    }

    fn show(&mut self, page: Page) {
        self.page = page;
        self.error = None;
    }

    fn select(&mut self, index: usize, tx: &mut Tx) {
        self.show(Page::Session(index));
        tx.instant();
        self.sessions[index].transcript.restore(tx);
    }

    fn begin(&mut self, tx: &mut Tx) -> Result<(), String> {
        let store = self.store.as_ref().ok_or("No writable config directory")?;
        let agent = self
            .agents
            .get(self.form.agent)
            .ok_or("Add an agent in Settings")?;
        let cwd = self.form.cwd.text.trim();
        let title = match self.form.title.text.trim() {
            "" => format!(
                "{} · {}",
                agent.name,
                std::path::Path::new(cwd)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            ),
            title => title.to_owned(),
        };
        let session = Session::create(store, agent, cwd.into(), title)?;
        let index = self.sessions.len();
        self.sessions.push(Conversation::new(index, session));
        self.form.title.clear();
        self.select(index, tx);
        self.connect(index);
        Ok(())
    }

    fn connect(&mut self, index: usize) {
        let session = &mut self.sessions[index].session;
        let Some(agent) = self.agents.iter().find(|a| a.name == session.history.agent) else {
            self.error = Some(format!(
                "Configure {} in Settings to resume this session.",
                session.history.agent
            ));
            return;
        };
        let wake = self.waker.clone();
        self.error = None;
        session.connect(agent, move || {
            if let Some(w) = &wake {
                w()
            }
        });
    }

    fn poll(&mut self, _: f64, _: &mut Tx) -> bool {
        let mut changed = false;
        for conversation in &mut self.sessions {
            if conversation.session.poll() {
                conversation.project();
                changed = true;
            }
        }
        changed
    }

    fn current_mut(&mut self) -> &mut Conversation {
        let Page::Session(index) = self.page else {
            unreachable!("only conversation pages have a composer")
        };
        &mut self.sessions[index]
    }
    fn submit(&mut self, tx: &mut Tx) {
        let thread = self.current_mut();
        if thread.draft.text.trim().is_empty() || thread.session.phase != Phase::Ready {
            return;
        }
        match thread.session.prompt(&thread.draft.text) {
            Ok(()) => {
                thread.draft.clear();
                thread.project();
                thread.transcript.latest(tx);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }
}

fn spec() -> rune::AppSpec<App> {
    let mut spec =
        runestone::shell::spec("Rustoco", (1160., 800.), &rune_adwaita::theme(), App::new);
    spec.min_size = Some((800., 540.));
    spec.setup = Some(|s, w| s.waker = Some(w));
    spec.poll = Some(App::poll);
    spec
}
pub fn run() {
    let app = App::new();
    let mode = app.rendering.saved().cpu_first();
    spec().with_init(move || app).cpu_first(mode).run();
}

#[cfg(test)]
mod tests;
