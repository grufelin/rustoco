//! Live state is scoped to one agent process. Restoring a file never starts it.
use crate::acp::{Client, Event};
use crate::storage::{Agent, History, Message, Store, derive_title, now_millis, write_json};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub enum Phase {
    Draft,
    Saved,
    Connecting,
    Ready,
    Running,
    Stopping,
    Disconnected(String),
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollOutcome {
    pub changed: bool,
    pub completed_turn: bool,
    pub failed: bool,
    pub permission_requested: bool,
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
    path: Option<PathBuf>,
    client: Option<Client>,
    pending_prompt: Option<String>,
    failed_prompt: Option<String>,
}

impl Session {
    pub fn draft(cwd: PathBuf, agent: String) -> Self {
        Self {
            history: History {
                title: "New session".into(),
                cwd,
                agent,
                remote: None,
                messages: vec![],
                auto_title: true,
                updated_at: now_millis(),
            },
            path: None,
            phase: Phase::Draft,
            requests: VecDeque::new(),
            client: None,
            save_error: None,
            pending_prompt: None,
            failed_prompt: None,
        }
    }

    pub fn restore(path: PathBuf, history: History) -> Self {
        Self {
            history,
            path: Some(path),
            phase: Phase::Saved,
            requests: VecDeque::new(),
            client: None,
            save_error: None,
            pending_prompt: None,
            failed_prompt: None,
        }
    }

    #[cfg(test)]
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
            auto_title: false,
            updated_at: now_millis(),
        };
        let path = store
            .create(&history)
            .map_err(|e| format!("Create session: {e}"))?;
        Ok(Self::restore(path, history))
    }

    pub fn is_persisted(&self) -> bool {
        self.path.is_some()
    }

    pub fn is_live(&self) -> bool {
        matches!(
            self.phase,
            Phase::Connecting | Phase::Ready | Phase::Running | Phase::Stopping
        )
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.phase,
            Phase::Connecting | Phase::Running | Phase::Stopping
        )
    }

    pub fn set_agent(&mut self, agent_name: String) -> Result<(), String> {
        if self.phase != Phase::Draft || self.client.is_some() || !self.history.messages.is_empty()
        {
            return Err("Agent can only be changed before the first turn".into());
        }
        self.history.agent = agent_name;
        Ok(())
    }

    pub fn rename(&mut self, title: &str) -> Result<(), String> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err("Enter a session name".into());
        }
        self.history.title = trimmed.to_owned();
        self.history.auto_title = false;
        if self.path.is_some() {
            self.save();
        }
        Ok(())
    }

    pub fn ensure_persisted(&mut self, store: &Store) -> Result<(), String> {
        if self.path.is_some() {
            return Ok(());
        }
        let cwd = self
            .history
            .cwd
            .canonicalize()
            .map_err(|e| format!("Working directory: {e}"))?;
        if !cwd.is_dir() {
            return Err("Choose a directory".into());
        }
        self.history.cwd = cwd;
        self.history.updated_at = now_millis();
        let path = store
            .create(&self.history)
            .map_err(|e| format!("Create session: {e}"))?;
        self.path = Some(path);
        Ok(())
    }

    pub fn start_with_prompt(
        &mut self,
        store: &Store,
        agent: &Agent,
        text: &str,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<(), String> {
        if self.phase != Phase::Draft {
            return Err("Session has already started".into());
        }
        if text.trim().is_empty() {
            return Err("Enter a prompt".into());
        }
        if agent.name != self.history.agent {
            return Err("Agent configuration does not match this session".into());
        }
        if self.history.auto_title {
            self.history.title = derive_title(text);
            self.history.auto_title = false;
        }
        self.ensure_persisted(store)?;
        self.pending_prompt = Some(text.to_owned());
        self.connect(agent, wake);
        Ok(())
    }

    pub fn connect(&mut self, agent: &Agent, wake: impl Fn() + Send + Sync + 'static) {
        if self.client.is_some() {
            return;
        }
        if agent.name != self.history.agent {
            self.failed_prompt = self.pending_prompt.take();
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
            Err(error) => {
                self.failed_prompt = self.pending_prompt.take();
                self.phase = Phase::Disconnected(error);
            }
        }
    }

    pub fn take_failed_prompt(&mut self) -> Option<String> {
        self.failed_prompt.take()
    }

    pub fn stop(&mut self) {
        let should_save =
            matches!(self.phase, Phase::Running | Phase::Stopping) && self.path.is_some();
        self.client = None;
        self.requests.clear();
        self.pending_prompt = None;
        if should_save {
            self.save();
        }
        self.phase = if self.path.is_some() {
            Phase::Saved
        } else {
            Phase::Draft
        };
    }

    pub fn stop_and_delete(&mut self, store: &Store) -> Result<(), String> {
        self.client = None;
        self.requests.clear();
        self.pending_prompt = None;
        self.failed_prompt = None;
        self.phase = Phase::Draft;
        if let Some(path) = self.path.take() {
            store
                .delete_session(&path)
                .map_err(|e| format!("Delete session: {e}"))?;
        }
        Ok(())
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
        if self.history.auto_title && self.history.messages.is_empty() {
            self.history.title = derive_title(text);
            self.history.auto_title = false;
        }
        self.phase = Phase::Running;
        self.history.messages.push(Message::User(text.into()));
        self.history.updated_at = now_millis();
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

    pub fn poll(&mut self) -> PollOutcome {
        let mut outcome = PollOutcome::default();
        let mut checkpoint = false;
        while let Some(event) = self.client.as_ref().and_then(Client::receive) {
            outcome.changed = true;
            checkpoint |= matches!(
                event,
                Event::Ready(_) | Event::Finished(_) | Event::Failed(_) | Event::Permission { .. }
            );
            self.apply(event, &mut outcome);
        }
        if checkpoint {
            self.save();
        }
        outcome
    }

    fn save(&mut self) {
        let Some(path) = &self.path else {
            return;
        };
        self.save_error = write_json(path, &self.history)
            .err()
            .map(|e| format!("Saving session failed: {e}"));
    }

    fn apply(&mut self, event: Event, outcome: &mut PollOutcome) {
        match event {
            Event::Ready(id) => {
                self.history.remote = Some(id);
                self.phase = Phase::Ready;
                self.history.updated_at = now_millis();
                if let Some(prompt) = self.pending_prompt.take()
                    && let Err(error) = self.prompt(&prompt)
                {
                    self.failed_prompt = Some(prompt);
                    self.phase = Phase::Disconnected(error);
                    outcome.failed = true;
                }
            }
            Event::Failed(error) => {
                self.requests.clear();
                self.client = None;
                self.failed_prompt = self.pending_prompt.take();
                self.phase = Phase::Disconnected(error);
                outcome.failed = true;
            }
            Event::Permission { id, title, options } => {
                if self.phase == Phase::Running {
                    self.requests.push_back(Permission { id, title, options });
                    self.history.updated_at = now_millis();
                    outcome.permission_requested = true;
                }
            }
            Event::Finished(reason) => {
                self.requests.clear();
                if reason != "end_turn" {
                    self.history.messages.push(Message::Notice(reason));
                }
                self.phase = Phase::Ready;
                self.history.updated_at = now_millis();
                outcome.completed_turn = true;
            }
            // session/load may replay history while the agent opens the session.
            // Keep the saved transcript intact rather than duplicating those messages.
            _ if !matches!(self.phase, Phase::Running | Phase::Stopping) => {}
            Event::Text(text) => {
                let messages = &mut self.history.messages;
                match messages.last_mut() {
                    Some(Message::Assistant(s)) => s.push_str(&text),
                    _ => messages.push(Message::Assistant(text)),
                }
            }
            Event::Thought(text) => {
                let messages = &mut self.history.messages;
                match messages.last_mut() {
                    Some(Message::Thought(s)) => s.push_str(&text),
                    _ => messages.push(Message::Thought(text)),
                }
            }
            Event::Tool {
                id,
                title,
                status,
                detail,
            } => {
                let messages = &mut self.history.messages;
                let current = messages
                    .iter_mut()
                    .rev()
                    .take_while(|m| !matches!(m, Message::User(_)))
                    .find(|m| matches!(m, Message::Tool { id: old, .. } if *old == id));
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
        if matches!(self.phase, Phase::Running | Phase::Stopping) && self.path.is_some() {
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
    let mut out = PollOutcome::default();
    a.apply(Event::Text("fir".into()), &mut out);
    b.apply(
        Event::Permission {
            id: 1.into(),
            title: "Review".into(),
            options: vec![],
        },
        &mut out,
    );
    assert!(out.permission_requested);
    a.apply(Event::Text("st".into()), &mut out);
    assert_eq!(a.history.messages, [Message::Assistant("first".into())]);
    assert!(a.requests.is_empty());
    assert_eq!(b.requests.len(), 1);
    b.apply(Event::Failed("exited".into()), &mut out);
    assert!(out.failed);
    assert!(b.requests.is_empty());
    assert!(b.answer(1.into(), Some("yes")).is_err());
    assert_eq!(a.phase, Phase::Running);
}

#[test]
fn draft_session_auto_titles_respects_manual_rename_and_deletes_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let agent = Agent {
        name: "Test".into(),
        program: "/nonexistent/agent-binary".into(),
        args: vec![],
    };

    // Draft starts unpersisted and allows switching agent.
    let mut draft = Session::draft(dir.path().into(), "Other".into());
    assert!(!draft.is_persisted());
    assert_eq!(draft.phase, Phase::Draft);
    draft.set_agent("Test".into()).unwrap();
    assert_eq!(draft.history.agent, "Test");

    // First prompt auto-titles and persists even if spawn fails, restoring failed prompt.
    draft
        .start_with_prompt(&store, &agent, "  Fix   broken   build\nplease ", || {})
        .unwrap();
    assert!(draft.is_persisted());
    assert_eq!(draft.history.title, "Fix broken build please");
    assert!(!draft.history.auto_title);
    assert_eq!(
        draft.take_failed_prompt().as_deref(),
        Some("  Fix   broken   build\nplease ")
    );

    // Rename persists and rejects empty titles.
    assert!(draft.rename("   ").is_err());
    draft.rename("Custom title").unwrap();
    let loaded = store.histories().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].1.as_ref().unwrap().title, "Custom title");

    // Deleting a running session removes its file and Drop does not recreate it.
    draft.phase = Phase::Running;
    draft.stop_and_delete(&store).unwrap();
    drop(draft);
    assert!(store.histories().unwrap().is_empty());

    // Manual rename before first prompt prevents auto-title overwrite.
    let mut named = Session::draft(dir.path().into(), "Test".into());
    named.rename("My explicit name").unwrap();
    named
        .start_with_prompt(&store, &agent, "First prompt text", || {})
        .unwrap();
    assert_eq!(named.history.title, "My explicit name");
}
