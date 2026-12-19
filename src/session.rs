//! Live state is scoped to one agent process. Restoring a file never starts it.
use crate::acp::{Client, Event};
use crate::storage::{Agent, History, Message, Store, write_json};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub enum Phase {
    Saved,
    Connecting,
    Ready,
    Running,
    Stopping,
    Disconnected(String),
}

pub struct Permission {
    pub id: Value,
    pub title: String,
    pub options: Vec<(String, String)>,
}

pub struct Session {
    pub history: History,
    pub phase: Phase,
    pub requests: VecDeque<Permission>,
    pub save_error: Option<String>,
    path: PathBuf,
    client: Option<Client>,
}

impl Session {
    pub fn restore(path: PathBuf, history: History) -> Self {
        Self {
            history,
            path,
            phase: Phase::Saved,
            requests: VecDeque::new(),
            client: None,
            save_error: None,
        }
    }

    pub fn create(
        store: &Store,
        agent: &Agent,
        cwd: PathBuf,
        title: String,
    ) -> Result<Self, String> {
        let cwd = cwd
            .canonicalize()
            .map_err(|e| format!("Working directory: {e}"))?;
        if !cwd.is_dir() {
            return Err("Choose a directory".into());
        }
        let history = History {
            title,
            cwd,
            agent: agent.name.clone(),
            remote: None,
            messages: vec![],
        };
        let path = store
            .create(&history)
            .map_err(|e| format!("Create session: {e}"))?;
        Ok(Self::restore(path, history))
    }

    pub fn connect(&mut self, agent: &Agent, wake: impl Fn() + Send + Sync + 'static) {
        if self.client.is_some() {
            return;
        }
        if agent.name != self.history.agent {
            self.phase =
                Phase::Disconnected("Agent configuration does not match this session".into());
            return;
        }
        match Client::spawn(
            &agent.program,
            &agent.args,
            &self.history.cwd,
            self.history.remote.as_deref(),
            wake,
        ) {
            Ok(client) => {
                self.client = Some(client);
                self.phase = Phase::Connecting;
            }
            Err(error) => self.phase = Phase::Disconnected(error),
        }
    }

    fn client(&mut self) -> Result<&mut Client, String> {
        self.client
            .as_mut()
            .ok_or_else(|| "Agent disconnected".into())
    }

    pub fn prompt(&mut self, text: &str) -> Result<(), String> {
        if self.phase != Phase::Ready || text.trim().is_empty() {
            return Err("Wait for a ready session and enter a prompt".into());
        }
        self.client()?.prompt(text)?;
        self.phase = Phase::Running;
        self.history.messages.push(Message::User(text.into()));
        self.save();
        Ok(())
    }

    pub fn cancel(&mut self) -> Result<(), String> {
        if self.phase != Phase::Running {
            return Err("No active prompt".into());
        }
        self.client()?.cancel()?;
        self.requests.clear();
        self.phase = Phase::Stopping;
        Ok(())
    }

    pub fn answer(&mut self, id: Value, option: Option<&str>) -> Result<(), String> {
        if self.requests.front().is_none_or(|p| p.id != id) {
            return Err("This request is no longer pending".into());
        }
        self.client()?.answer(id, option)?;
        self.requests.pop_front();
        Ok(())
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let mut checkpoint = false;
        while let Some(event) = self.client.as_ref().and_then(Client::receive) {
            changed = true;
            checkpoint |= matches!(
                event,
                Event::Ready(_) | Event::Finished(_) | Event::Failed(_) | Event::Permission { .. }
            );
            self.apply(event);
        }
        if checkpoint {
            self.save();
        }
        changed
    }

    fn save(&mut self) {
        self.save_error = write_json(&self.path, &self.history)
            .err()
            .map(|e| format!("Saving session failed: {e}"));
    }

    fn apply(&mut self, event: Event) {
        let messages = &mut self.history.messages;
        match event {
            Event::Ready(id) => {
                self.history.remote = Some(id);
                self.phase = Phase::Ready;
            }
            Event::Failed(error) => {
                self.requests.clear();
                self.client = None;
                self.phase = Phase::Disconnected(error);
            }
            Event::Permission { id, title, options } => {
                if self.phase == Phase::Running {
                    self.requests.push_back(Permission { id, title, options });
                }
            }
            Event::Finished(reason) => {
                self.requests.clear();
                if reason != "end_turn" {
                    messages.push(Message::Notice(reason));
                }
                self.phase = Phase::Ready;
            }
            // session/load may replay history while the agent opens the session.
            // Keep the saved transcript intact rather than duplicating those messages.
            _ if !matches!(self.phase, Phase::Running | Phase::Stopping) => {}
            Event::Text(text) => match messages.last_mut() {
                Some(Message::Assistant(s)) => s.push_str(&text),
                _ => messages.push(Message::Assistant(text)),
            },
            Event::Thought(text) => match messages.last_mut() {
                Some(Message::Thought(s)) => s.push_str(&text),
                _ => messages.push(Message::Thought(text)),
            },
            Event::Tool {
                id,
                title,
                status,
                detail,
            } => {
                let current = messages
                    .iter_mut()
                    .rev()
                    .take_while(|m| !matches!(m, Message::User(_)))
                    .find(|m| matches!(m,Message::Tool{id: old,..} if *old==id));
                if let Some(Message::Tool {
                    title: t,
                    status: s,
                    detail: d,
                    ..
                }) = current
                {
                    if let Some(title) = title {
                        *t = title
                    }
                    if let Some(status) = status {
                        *s = status
                    }
                    if let Some(detail) = detail {
                        *d = detail
                    }
                } else {
                    messages.push(Message::Tool {
                        id,
                        title: title.unwrap_or_else(|| "Tool".into()),
                        status: status.unwrap_or_else(|| "pending".into()),
                        detail: detail.unwrap_or_default(),
                    });
                }
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if matches!(self.phase, Phase::Running | Phase::Stopping) {
            self.save()
        }
    }
}

#[test]
fn interleaved_turns_and_permissions_stay_with_their_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let new = || {
        Session::create(
            &store,
            &Agent {
                name: "Test".into(),
                program: "example".into(),
                args: vec![],
            },
            dir.path().into(),
            "Test".into(),
        )
        .unwrap()
    };
    let mut a = new();
    let mut b = new();
    a.phase = Phase::Running;
    b.phase = Phase::Running;
    a.apply(Event::Text("fir".into()));
    b.apply(Event::Permission {
        id: 1.into(),
        title: "Review".into(),
        options: vec![],
    });
    a.apply(Event::Text("st".into()));
    assert_eq!(a.history.messages, [Message::Assistant("first".into())]);
    assert!(a.requests.is_empty());
    assert_eq!(b.requests.len(), 1);
    b.apply(Event::Failed("exited".into()));
    assert!(b.requests.is_empty());
    assert!(b.answer(1.into(), Some("yes")).is_err());
    assert_eq!(a.phase, Phase::Running);
}
