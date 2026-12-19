//! Live state is scoped to one agent process. Restoring a file never starts it.
use crate::acp::{self, Client, Event};
pub use crate::acp::{PermissionOptionKind, PermissionRequest as Permission};
use crate::storage::{
    Agent, History, Message, PlanEntry, Store, ToolContent, ToolLocation, derive_title, now_millis,
    write_json,
};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Debug, PartialEq)]
pub enum Phase {
    Draft,
    Saved,
    Connecting,
    Ready,
    Running,
    Stopping,
    Disconnected { error: String, stderr: String },
}

impl Phase {
    pub fn disconnected(error: impl Into<String>) -> Self {
        Self::Disconnected {
            error: error.into(),
            stderr: String::new(),
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollOutcome {
    pub changed: bool,
    pub completed_turn: bool,
    pub failed: bool,
    pub permission_requested: bool,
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
    turn_started: Option<Instant>,
    dirty: bool,
    event_seq: u64,
    message_seq: HashMap<usize, u64>,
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
            turn_started: None,
            dirty: false,
            event_seq: 0,
            message_seq: HashMap::new(),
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
            turn_started: None,
            dirty: false,
            event_seq: 0,
            message_seq: HashMap::new(),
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
            self.phase = Phase::disconnected("Agent configuration does not match this session");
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
                self.phase = Phase::disconnected(error);
            }
        }
    }

    pub fn take_failed_prompt(&mut self) -> Option<String> {
        self.failed_prompt.take()
    }

    pub fn message_seq(&self, index: usize) -> u64 {
        self.message_seq
            .get(&index)
            .copied()
            .unwrap_or(index as u64)
    }

    fn touch_message(&mut self, index: usize) {
        self.event_seq += 1;
        self.message_seq.insert(index, self.event_seq);
        self.dirty = true;
    }

    pub fn stop(&mut self) {
        let pending = self.pending_prompt.take();
        if pending.is_some() {
            self.failed_prompt = pending;
        }
        if self.path.is_some() && self.client.is_some() {
            let mut outcome = PollOutcome::default();
            while let Some(event) = self.client.as_ref().and_then(Client::receive) {
                if matches!(event, Event::Failed(_) | Event::Permission(_)) {
                    continue;
                }
                self.apply(event, &mut outcome);
            }
        }
        let should_save = (self.dirty || matches!(self.phase, Phase::Running | Phase::Stopping))
            && self.path.is_some();
        if self.phase == Phase::Running
            && let Some(client) = self.client.as_mut()
        {
            let _ = client.cancel();
        }
        self.client = None;
        self.requests.clear();
        self.turn_started = None;
        if should_save {
            self.save();
        }
        self.phase = if self.path.is_some() {
            Phase::Saved
        } else {
            Phase::Draft
        };
    }

    pub fn shutdown(&mut self) {
        self.pending_prompt = None;
        if self.path.is_some() && self.client.is_some() {
            let mut outcome = PollOutcome::default();
            while let Some(event) = self.client.as_ref().and_then(Client::receive) {
                if matches!(event, Event::Failed(_) | Event::Permission(_)) {
                    continue;
                }
                self.apply(event, &mut outcome);
            }
        }
        let should_save = (self.dirty || matches!(self.phase, Phase::Running | Phase::Stopping))
            && self.path.is_some();
        if self.phase == Phase::Running
            && let Some(client) = self.client.as_mut()
        {
            let _ = client.cancel();
        }
        self.client = None;
        self.requests.clear();
        self.turn_started = None;
        if should_save {
            self.save();
        }
    }

    pub fn stop_and_delete(&mut self, store: &Store) -> Result<(), String> {
        self.client = None;
        self.requests.clear();
        self.pending_prompt = None;
        self.failed_prompt = None;
        self.turn_started = None;
        self.dirty = false;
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
        self.turn_started = Some(Instant::now());
        self.history.messages.push(Message::User(text.into()));
        let idx = self.history.messages.len() - 1;
        self.touch_message(idx);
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
                Event::Ready(_) | Event::Finished(_) | Event::Failed(_) | Event::Permission(_)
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
        match write_json(path, &self.history) {
            Ok(()) => {
                self.save_error = None;
                self.dirty = false;
            }
            Err(e) => {
                self.save_error = Some(format!("Saving session failed: {e}"));
            }
        }
    }

    pub(crate) fn apply(&mut self, event: Event, outcome: &mut PollOutcome) {
        match event {
            Event::Ready(id) => {
                self.history.remote = Some(id);
                self.phase = Phase::Ready;
                self.history.updated_at = now_millis();
                self.dirty = true;
                if let Some(prompt) = self.pending_prompt.take()
                    && let Err(error) = self.prompt(&prompt)
                {
                    let stderr = self.client.as_ref().map(Client::stderr).unwrap_or_default();
                    self.client = None;
                    self.failed_prompt = Some(prompt);
                    self.phase = Phase::Disconnected { error, stderr };
                    outcome.failed = true;
                }
            }
            Event::Failed(error) => {
                let stderr = self.client.as_ref().map(Client::stderr).unwrap_or_default();
                self.requests.clear();
                self.client = None;
                self.turn_started = None;
                self.failed_prompt = self.pending_prompt.take();
                self.phase = Phase::Disconnected { error, stderr };
                outcome.failed = true;
            }
            Event::Permission(mut request) => {
                if self.phase == Phase::Running {
                    self.enrich_permission_from_turn(&mut request);
                    self.requests.push_back(request);
                    self.history.updated_at = now_millis();
                    outcome.permission_requested = true;
                }
            }
            Event::Finished(reason) => {
                self.requests.clear();
                let duration_ms = self
                    .turn_started
                    .take()
                    .map(|start| start.elapsed().as_millis().min(u64::MAX as u128) as u64);
                self.history.messages.push(Message::TurnEnd {
                    stop_reason: reason,
                    duration_ms,
                });
                let idx = self.history.messages.len() - 1;
                self.touch_message(idx);
                self.phase = Phase::Ready;
                self.history.updated_at = now_millis();
                outcome.completed_turn = true;
            }
            // session/load may replay history while the agent opens the session.
            // Keep the saved transcript intact rather than duplicating those messages.
            _ if !matches!(self.phase, Phase::Running | Phase::Stopping) => {}
            Event::Text(text) => {
                if text.is_empty() {
                    return;
                }
                let messages = &mut self.history.messages;
                match messages.last_mut() {
                    Some(Message::Assistant(s)) => s.push_str(&text),
                    _ => messages.push(Message::Assistant(text)),
                }
                let idx = self.history.messages.len() - 1;
                self.touch_message(idx);
            }
            Event::Thought(text) => {
                if text.is_empty() {
                    return;
                }
                let messages = &mut self.history.messages;
                match messages.last_mut() {
                    Some(Message::Thought(s)) => s.push_str(&text),
                    _ => messages.push(Message::Thought(text)),
                }
                let idx = self.history.messages.len() - 1;
                self.touch_message(idx);
            }
            Event::Plan(entries) => {
                let entries: Vec<PlanEntry> = entries
                    .into_iter()
                    .map(|entry| PlanEntry {
                        content: entry.content,
                        status: entry.status,
                        priority: entry.priority,
                    })
                    .collect();
                let existing = self
                    .history
                    .messages
                    .iter()
                    .enumerate()
                    .rev()
                    .take_while(|(_, m)| !matches!(m, Message::User(_) | Message::TurnEnd { .. }))
                    .find_map(|(i, m)| matches!(m, Message::Plan { .. }).then_some(i));
                if let Some(idx) = existing {
                    if let Message::Plan { entries: old } = &mut self.history.messages[idx] {
                        *old = entries;
                    }
                    self.touch_message(idx);
                } else if !entries.is_empty() {
                    self.history.messages.push(Message::Plan { entries });
                    let idx = self.history.messages.len() - 1;
                    self.touch_message(idx);
                }
            }
            Event::Tool(update) => {
                let locations = update.locations.map(|locs| {
                    locs.into_iter()
                        .map(|loc| ToolLocation {
                            path: loc.path,
                            line: loc.line,
                        })
                        .collect::<Vec<_>>()
                });
                let content = update.content.map(|items| {
                    items
                        .into_iter()
                        .map(|item| match item {
                            acp::ToolContent::Text(text) => ToolContent::Text { text },
                            acp::ToolContent::Diff {
                                path,
                                old_text,
                                new_text,
                            } => ToolContent::Diff {
                                path,
                                old_text,
                                new_text,
                            },
                            acp::ToolContent::Terminal(id) => ToolContent::Terminal { id },
                        })
                        .collect::<Vec<_>>()
                });
                let existing = self
                    .history
                    .messages
                    .iter()
                    .enumerate()
                    .rev()
                    .take_while(|(_, m)| !matches!(m, Message::User(_) | Message::TurnEnd { .. }))
                    .find_map(|(i, m)| {
                        matches!(m, Message::Tool { id: old, .. } if *old == update.id).then_some(i)
                    });
                if let Some(idx) = existing {
                    if let Message::Tool {
                        title,
                        kind,
                        status,
                        locations: old_locations,
                        content: old_content,
                        raw_input,
                        raw_output,
                        exit_code,
                        ..
                    } = &mut self.history.messages[idx]
                    {
                        if let Some(new_title) = update.title
                            && !new_title.is_empty()
                        {
                            *title = new_title;
                        }
                        if let Some(new_kind) = update.kind {
                            *kind = Some(new_kind);
                        }
                        if let Some(new_status) = update.status {
                            *status = new_status;
                        }
                        if let Some(new_locations) = locations {
                            *old_locations = new_locations;
                        }
                        if let Some(new_content) = content {
                            *old_content = new_content;
                        }
                        if let Some(new_input) = update.raw_input {
                            *raw_input = Some(new_input);
                        }
                        if let Some(new_output) = update.raw_output {
                            *raw_output = Some(new_output);
                        }
                        if let Some(new_exit) = update.exit_code {
                            *exit_code = Some(new_exit);
                        }
                    }
                    self.touch_message(idx);
                } else {
                    let fallback_title = default_tool_title(update.kind.as_deref());
                    let title = update
                        .title
                        .filter(|t| !t.is_empty())
                        .unwrap_or(fallback_title);
                    self.history.messages.push(Message::Tool {
                        id: update.id,
                        title,
                        kind: update.kind,
                        status: update.status.unwrap_or_else(|| "pending".into()),
                        detail: String::new(),
                        locations: locations.unwrap_or_default(),
                        content: content.unwrap_or_default(),
                        raw_input: update.raw_input,
                        raw_output: update.raw_output,
                        exit_code: update.exit_code,
                    });
                    let idx = self.history.messages.len() - 1;
                    self.touch_message(idx);
                }
            }
        }
    }
}

fn default_tool_title(kind: Option<&str>) -> String {
    match kind {
        Some("execute") => "Command".into(),
        Some("edit") => "Edit file".into(),
        Some("read") => "Read file".into(),
        Some("search") => "Search".into(),
        Some("delete") => "Delete file".into(),
        Some("move") => "Move file".into(),
        Some("fetch") => "Fetch".into(),
        Some("think") => "Think".into(),
        _ => "Tool".into(),
    }
}

impl Session {
    fn enrich_permission_from_turn(&self, request: &mut Permission) {
        let fallback_title = format!("Permission for {}", request.tool_call_id);
        let matching_tool = self
            .history
            .messages
            .iter()
            .rev()
            .take_while(|m| !matches!(m, Message::User(_) | Message::TurnEnd { .. }))
            .find(|m| matches!(m, Message::Tool { id, .. } if *id == request.tool_call_id));
        let Some(Message::Tool {
            title,
            kind,
            locations,
            content,
            raw_input,
            ..
        }) = matching_tool
        else {
            return;
        };
        if request.title == fallback_title && !title.is_empty() {
            request.title = title.clone();
        }
        if request.kind.is_none() {
            request.kind = kind.clone();
        }
        if request.locations.is_empty() && !locations.is_empty() {
            request.locations = locations
                .iter()
                .map(|loc| acp::ToolLocation {
                    path: loc.path.clone(),
                    line: loc.line,
                })
                .collect();
        }
        if request.content.is_empty() && !content.is_empty() {
            request.content = content
                .iter()
                .map(|item| match item {
                    ToolContent::Text { text } => acp::ToolContent::Text(text.clone()),
                    ToolContent::Diff {
                        path,
                        old_text,
                        new_text,
                    } => acp::ToolContent::Diff {
                        path: path.clone(),
                        old_text: old_text.clone(),
                        new_text: new_text.clone(),
                    },
                    ToolContent::Terminal { id } => acp::ToolContent::Terminal(id.clone()),
                })
                .collect();
        }
        if request.raw_input.is_none() {
            request.raw_input = raw_input.clone();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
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
        Event::Permission(Permission {
            id: 1.into(),
            tool_call_id: "call-1".into(),
            title: "Review".into(),
            kind: None,
            locations: vec![],
            content: vec![],
            raw_input: None,
            options: vec![],
        }),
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

#[test]
fn plan_replacement_partial_tool_patches_and_drop_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let agent = Agent {
        name: "Test".into(),
        program: "example".into(),
        args: vec![],
    };
    let mut session = Session::create(&store, &agent, dir.path().into(), "Trace".into()).unwrap();
    session.phase = Phase::Running;
    session.turn_started = Some(Instant::now());
    let mut out = PollOutcome::default();

    // Empty chunks are ignored; non-empty chunks coalesce.
    session.apply(Event::Thought(String::new()), &mut out);
    session.apply(Event::Thought("Step 1. ".into()), &mut out);
    session.apply(Event::Thought("Step 2.".into()), &mut out);
    assert_eq!(
        session.history.messages,
        vec![Message::Thought("Step 1. Step 2.".into())]
    );

    // Plan appears once, then updates in place even after a tool arrives.
    session.apply(
        Event::Plan(vec![
            acp::PlanEntry {
                content: "Inspect".into(),
                status: "in_progress".into(),
                priority: Some("high".into()),
            },
            acp::PlanEntry {
                content: "Patch".into(),
                status: "pending".into(),
                priority: None,
            },
        ]),
        &mut out,
    );
    session.apply(
        Event::Tool(acp::ToolUpdate {
            id: "call-1".into(),
            title: Some("Edit main".into()),
            kind: Some("edit".into()),
            status: Some("in_progress".into()),
            locations: Some(vec![acp::ToolLocation {
                path: "src/main.rs".into(),
                line: Some(10),
            }]),
            content: None,
            raw_input: Some("{\"path\":\"src/main.rs\"}".into()),
            raw_output: None,
            exit_code: None,
        }),
        &mut out,
    );
    // Partial patch omits title, kind, locations, raw_input -> all preserved.
    session.apply(
        Event::Tool(acp::ToolUpdate {
            id: "call-1".into(),
            title: None,
            kind: None,
            status: Some("completed".into()),
            locations: None,
            content: Some(vec![acp::ToolContent::Diff {
                path: "src/main.rs".into(),
                old_text: Some("a\n".into()),
                new_text: "b\n".into(),
            }]),
            raw_input: None,
            raw_output: Some("ok".into()),
            exit_code: Some(0),
        }),
        &mut out,
    );
    // Second plan update replaces entries in place without duplicating row.
    session.apply(
        Event::Plan(vec![acp::PlanEntry {
            content: "Patch".into(),
            status: "completed".into(),
            priority: None,
        }]),
        &mut out,
    );
    assert_eq!(session.history.messages.len(), 3);
    assert_eq!(
        session.history.messages[1],
        Message::Plan {
            entries: vec![PlanEntry {
                content: "Patch".into(),
                status: "completed".into(),
                priority: None,
            }],
        }
    );
    assert_eq!(
        session.history.messages[2],
        Message::Tool {
            id: "call-1".into(),
            title: "Edit main".into(),
            kind: Some("edit".into()),
            status: "completed".into(),
            detail: String::new(),
            locations: vec![ToolLocation {
                path: "src/main.rs".into(),
                line: Some(10),
            }],
            content: vec![ToolContent::Diff {
                path: "src/main.rs".into(),
                old_text: Some("a\n".into()),
                new_text: "b\n".into(),
            }],
            raw_input: Some("{\"path\":\"src/main.rs\"}".into()),
            raw_output: Some("ok".into()),
            exit_code: Some(0),
        }
    );

    // Empty plan update clears the plan in place.
    session.apply(Event::Plan(vec![]), &mut out);
    assert_eq!(
        session.history.messages[1],
        Message::Plan { entries: vec![] }
    );

    // Turn finishes with TurnEnd metadata.
    session.apply(Event::Finished("end_turn".into()), &mut out);
    assert!(matches!(
        session.history.messages.last(),
        Some(Message::TurnEnd {
            stop_reason,
            duration_ms: Some(_),
        }) if stop_reason == "end_turn"
    ));

    // Next turn creates its own separate plan without overwriting the earlier turn.
    session.phase = Phase::Running;
    session.history.messages.push(Message::User("Next".into()));
    session.apply(
        Event::Plan(vec![acp::PlanEntry {
            content: "Turn 2 step".into(),
            status: "pending".into(),
            priority: None,
        }]),
        &mut out,
    );
    assert_eq!(
        session.history.messages[1],
        Message::Plan { entries: vec![] }
    );
    assert_eq!(
        session.history.messages.last(),
        Some(&Message::Plan {
            entries: vec![PlanEntry {
                content: "Turn 2 step".into(),
                status: "pending".into(),
                priority: None,
            }],
        })
    );

    // Dropping persists dirty state even without an explicit checkpoint.
    let expected = session.history.messages.clone();
    drop(session);
    let restored = store.histories().unwrap().pop().unwrap().1.unwrap();
    assert_eq!(restored.messages, expected);
}

#[test]
fn explicit_disconnect_clears_permissions_reaps_child_and_preserves_history() {
    use std::path::Path;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    // Script emits its own PID as remote sessionId, streams a partial answer and permission request,
    // then waits until reaped.
    let script = concat!(
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}\n';"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"%s"}}\n' "$$";"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"In-flight reply"}}}}\n' "$$";"#,
        r#"printf '{"jsonrpc":"2.0","id":"perm-1","method":"session/request_permission","params":{"sessionId":"%s","toolCall":{"toolCallId":"cmd-1","title":"Run build","kind":"execute","rawInput":{"command":"cargo build"}},"options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]}}\n' "$$";"#,
        "sleep 30",
    );
    let agent = Agent {
        name: "Scripted".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
    };
    let mut session =
        Session::create(&store, &agent, dir.path().into(), "Disconnect".into()).unwrap();
    session.connect(&agent, || {});

    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready {
        session.poll();
        assert!(Instant::now() < deadline, "timed out waiting for Ready");
        std::thread::sleep(Duration::from_millis(5));
    }
    let pid = session.history.remote.clone().expect("remote pid");
    let proc_path = Path::new("/proc").join(&pid);
    assert!(proc_path.exists(), "child process should be running");

    session.prompt("Start work").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.requests.is_empty() {
        session.poll();
        assert!(
            Instant::now() < deadline,
            "timed out waiting for permission"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.requests.len(), 1);
    assert_eq!(session.requests[0].kind.as_deref(), Some("execute"));

    // Explicit disconnect clears pending permissions, reaps subprocess, preserves history,
    // and transitions back to Saved.
    session.stop();
    assert_eq!(session.phase, Phase::Saved);
    assert!(session.requests.is_empty());
    assert!(!proc_path.exists(), "child process must be reaped on stop");
    assert_eq!(session.history.remote.as_deref(), Some(pid.as_str()));
    assert!(
        session
            .history
            .messages
            .contains(&Message::Assistant("In-flight reply".into()))
    );

    // Persisted file has history and never persists pending permissions.
    let restored = store.histories().unwrap().pop().unwrap().1.unwrap();
    assert_eq!(restored.messages, session.history.messages);
    assert_eq!(restored.remote.as_deref(), Some(pid.as_str()));
}

#[test]
fn permission_enriches_missing_context_from_turn_and_drop_reaps_and_saves() {
    use std::path::Path;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let script = concat!(
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}\n';"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"%s"}}\n' "$$";"#,
        "read _;",
        r#"printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"tool_call","toolCallId":"t-1","title":"Run cargo test","kind":"execute","locations":[{"path":"Cargo.toml","line":1}],"rawInput":{"command":"cargo test"}}}}\n' "$$";"#,
        r#"printf '{"jsonrpc":"2.0","id":"p-1","method":"session/request_permission","params":{"sessionId":"%s","toolCall":{"toolCallId":"t-1"},"options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]}}\n' "$$";"#,
        r#"printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Checkpointed before drop"}}}}\n' "$$";"#,
        "sleep 30",
    );
    let agent = Agent {
        name: "Scripted".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
    };
    let mut session =
        Session::create(&store, &agent, dir.path().into(), "Shutdown".into()).unwrap();
    session.connect(&agent, || {});

    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let pid = session.history.remote.clone().expect("remote pid");
    let proc_path = Path::new("/proc").join(&pid);
    assert!(proc_path.exists());

    session.prompt("Check").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.requests.is_empty() {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }

    // Minimal permission request inherited rich title, kind, location, and raw_input from tool_call.
    let req = session.requests.front().unwrap();
    assert_eq!(req.title, "Run cargo test");
    assert_eq!(req.kind.as_deref(), Some("execute"));
    assert_eq!(req.locations.len(), 1);
    assert_eq!(req.locations[0].path, "Cargo.toml");
    assert!(req.raw_input.as_deref().unwrap().contains("cargo test"));

    // Give the last chunk a brief moment to arrive in the channel, then drop without calling poll().
    std::thread::sleep(Duration::from_millis(50));
    drop(session);

    assert!(!proc_path.exists(), "child process must be reaped on drop");
    let restored = store.histories().unwrap().pop().unwrap().1.unwrap();
    assert!(
        restored
            .messages
            .contains(&Message::Assistant("Checkpointed before drop".into()))
    );
}
