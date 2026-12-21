//! Live state is scoped to one agent process. Restoring a file never starts it.
mod config;
mod history;
#[cfg(test)]
mod tests;

use crate::acp::{self, AvailableCommand, Client, Event, PromptCapabilities};
pub use crate::acp::{PermissionOptionKind, PermissionRequest as Permission};
use crate::prompt::PromptSubmission;
use crate::storage::{
    Agent, History, Message, Store, UserMessage, derive_title, now_millis, write_json,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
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

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct PollOutcome {
    pub changed: bool,
    pub first_prompt_sent: bool,
    pub completed_turn: bool,
    pub failed: bool,
    pub permission_requested: bool,
    pub config_error: Option<String>,
    pub prompt_error: Option<String>,
    pub confirmed_user_configs: Vec<(String, String)>,
}

#[derive(Default)]
enum FirstPrompt {
    #[default]
    Idle,
    Pending(PromptSubmission),
    Recoverable(PromptSubmission),
}

impl FirstPrompt {
    fn recover(&mut self) {
        *self = match std::mem::take(self) {
            Self::Pending(prompt) => Self::Recoverable(prompt),
            other => other,
        };
    }
}

pub struct Session {
    pub history: History,
    pub phase: Phase,
    pub requests: VecDeque<Permission>,
    pub save_error: Option<String>,
    prompt_capabilities: PromptCapabilities,
    available_commands: Vec<AvailableCommand>,
    config: config::SessionConfig,
    path: Option<PathBuf>,
    client: Option<Client>,
    first_prompt: FirstPrompt,
    turn_started: Option<Instant>,
    dirty: bool,
    event_seq: u64,
    message_seq: HashMap<usize, u64>,
}

impl Session {
    #[cfg(test)]
    pub fn draft(cwd: PathBuf, agent: String) -> Self {
        Self::draft_with_defaults(cwd, agent, BTreeMap::new())
    }

    pub fn draft_with_defaults(
        cwd: PathBuf,
        agent: String,
        desired_defaults: BTreeMap<String, String>,
    ) -> Self {
        Self {
            history: History {
                title: "New session".into(),
                cwd,
                agent,
                remote: None,
                messages: vec![],
                auto_title: true,
                updated_at: now_millis(),
                config: vec![],
            },
            path: None,
            phase: Phase::Draft,
            requests: VecDeque::new(),
            prompt_capabilities: PromptCapabilities::default(),
            available_commands: Vec::new(),
            config: config::SessionConfig::new(desired_defaults),
            client: None,
            save_error: None,
            first_prompt: FirstPrompt::Idle,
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
            prompt_capabilities: PromptCapabilities::default(),
            available_commands: Vec::new(),
            config: config::SessionConfig::default(),
            client: None,
            save_error: None,
            first_prompt: FirstPrompt::Idle,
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
            config: vec![],
        };
        let path = store
            .create(&history)
            .map_err(|e| format!("Create session: {e}"))?;
        Ok(Self::restore(path, history))
    }

    pub fn prompt_capabilities(&self) -> PromptCapabilities {
        self.prompt_capabilities
    }

    pub fn available_commands(&self) -> &[AvailableCommand] {
        &self.available_commands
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

    pub fn set_agent(
        &mut self,
        agent_name: String,
        defaults: BTreeMap<String, String>,
    ) -> Result<(), String> {
        if self.phase != Phase::Draft || self.client.is_some() || !self.history.messages.is_empty()
        {
            return Err("Agent can only be changed before the first turn".into());
        }
        self.config = config::SessionConfig::new(defaults);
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

    #[cfg(test)]
    pub fn start_with_prompt(
        &mut self,
        store: &Store,
        agent: &Agent,
        text: &str,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<(), String> {
        self.start_with_submission(store, agent, PromptSubmission::text_only(text), wake)
    }

    pub fn start_with_submission(
        &mut self,
        store: &Store,
        agent: &Agent,
        submission: PromptSubmission,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<(), String> {
        if self.phase != Phase::Draft {
            return Err("Session has already started".into());
        }
        if submission.is_empty() {
            return Err("Enter a prompt".into());
        }
        if agent.name != self.history.agent {
            return Err("Agent configuration does not match this session".into());
        }
        if self.history.auto_title {
            self.history.title = derive_title(&submission.title_source());
            self.history.auto_title = false;
        }
        self.ensure_persisted(store)?;
        self.first_prompt = FirstPrompt::Pending(submission);
        self.connect(agent, wake);
        Ok(())
    }

    pub fn connect(&mut self, agent: &Agent, wake: impl Fn() + Send + Sync + 'static) {
        if self.client.is_some() {
            return;
        }
        if agent.name != self.history.agent {
            self.first_prompt.recover();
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
                self.first_prompt.recover();
                self.phase = Phase::disconnected(error);
            }
        }
    }

    #[cfg(test)]
    pub fn take_failed_prompt(&mut self) -> Option<String> {
        self.take_failed_submission().map(|sub| sub.text)
    }

    pub fn take_failed_submission(&mut self) -> Option<PromptSubmission> {
        match std::mem::take(&mut self.first_prompt) {
            FirstPrompt::Recoverable(prompt) => Some(prompt),
            other => {
                self.first_prompt = other;
                None
            }
        }
    }

    pub fn stop(&mut self) {
        self.first_prompt.recover();
        if let Some(mut client) = self.client.take() {
            if self.phase == Phase::Running {
                let _ = client.cancel();
            }
            let mut outcome = PollOutcome::default();
            for event in client.stop_and_drain() {
                if !matches!(event, Event::Failed(_) | Event::Permission(_)) {
                    self.apply(event, &mut outcome);
                }
            }
        }
        self.settle_tools("cancelled");
        self.requests.clear();
        self.prompt_capabilities = PromptCapabilities::default();
        self.available_commands.clear();
        self.config.disconnect();
        self.turn_started = None;
        if self.dirty || matches!(self.phase, Phase::Running | Phase::Stopping) {
            self.save();
        }
        self.phase = if self.path.is_some() {
            Phase::Saved
        } else {
            Phase::Draft
        };
    }

    pub fn stop_and_delete(&mut self, store: &Store) -> Result<(), String> {
        self.stop();
        if let Some(path) = self.path.as_deref() {
            store
                .delete_session(path)
                .map_err(|e| format!("Delete session: {e}"))?;
        }
        self.path = None;
        self.phase = Phase::Draft;
        self.first_prompt = FirstPrompt::Idle;
        self.dirty = false;
        Ok(())
    }

    fn client(&mut self) -> Result<&mut Client, String> {
        self.client
            .as_mut()
            .ok_or_else(|| "Agent disconnected".into())
    }

    #[cfg(test)]
    pub fn prompt(&mut self, text: &str) -> Result<(), String> {
        self.prompt_submission(PromptSubmission::text_only(text))
    }

    pub fn can_prompt(&self) -> bool {
        self.phase == Phase::Ready && !self.is_switching_config()
    }

    pub fn prompt_submission(&mut self, submission: PromptSubmission) -> Result<(), String> {
        if self.phase != Phase::Ready || submission.is_empty() {
            return Err("Wait for a ready session and enter a prompt".into());
        }
        if self.is_switching_config() {
            return Err("Wait for the current setting change to finish".into());
        }
        self.client()?
            .prompt_parts(&submission.parts)
            .map_err(|e| e.to_string())?;
        self.record_prompt(submission);
        Ok(())
    }

    fn record_prompt(&mut self, submission: PromptSubmission) {
        if self.history.auto_title && self.history.messages.is_empty() {
            self.history.title = derive_title(&submission.title_source());
            self.history.auto_title = false;
        }
        self.phase = Phase::Running;
        self.turn_started = Some(Instant::now());
        self.history.messages.push(Message::User(UserMessage::new(
            submission.text,
            submission.saved_attachments,
        )));
        let idx = self.history.messages.len() - 1;
        self.touch_message(idx);
        self.history.updated_at = now_millis();
        self.save();
    }

    pub fn cancel(&mut self) -> Result<(), String> {
        if self.phase != Phase::Running {
            return Err("No active prompt".into());
        }
        self.client()?.cancel()?;
        self.requests.clear();
        self.settle_tools("cancelled");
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
                Event::Ready(_)
                    | Event::ConfigOptions(_)
                    | Event::ConfigChanged { .. }
                    | Event::CurrentMode(_)
                    | Event::PromptFailed(_)
                    | Event::Finished(_)
                    | Event::Failed(_)
                    | Event::Permission(_)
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

    fn dispatch_pending_prompt(&mut self, outcome: &mut PollOutcome) {
        if self.is_switching_config() || self.phase != Phase::Ready {
            return;
        }
        let FirstPrompt::Pending(prompt) = &self.first_prompt else {
            return;
        };
        // A closed connection also queues Event::Failed with the exit details.
        // Leave disconnect handling to that event even if it arrives in this poll.
        let Some(client) = self.client.as_mut() else {
            self.first_prompt.recover();
            return;
        };
        let result = client.prompt_parts(&prompt.parts);
        match result {
            Ok(()) => {
                if let FirstPrompt::Pending(prompt) = std::mem::take(&mut self.first_prompt) {
                    self.record_prompt(prompt);
                    outcome.first_prompt_sent = true;
                }
            }
            Err(error) => {
                self.first_prompt.recover();
                if let acp::PromptError::Rejected(message) = error {
                    outcome.prompt_error = Some(message);
                }
            }
        }
    }

    pub(crate) fn apply(&mut self, event: Event, outcome: &mut PollOutcome) {
        match event {
            Event::PromptCapabilities(caps) => {
                self.prompt_capabilities = caps;
            }
            Event::AvailableCommands(commands) => {
                self.available_commands = commands;
            }
            Event::Ready(id) => {
                let was_new = self.history.remote.is_none();
                self.history.remote = Some(id);
                self.phase = Phase::Ready;
                self.history.updated_at = now_millis();
                self.dirty = true;
                if was_new {
                    self.queue_desired_defaults();
                    self.advance_desired_defaults(outcome);
                }
                self.dispatch_pending_prompt(outcome);
            }
            Event::ConfigOptions(options) => {
                self.merge_config_options(options);
            }
            Event::ConfigChanged {
                config_id,
                value,
                options,
            } => {
                self.confirm_config(config_id, value, options, outcome);
                self.advance_desired_defaults(outcome);
                self.dispatch_pending_prompt(outcome);
            }
            Event::CurrentMode(mode_id) => {
                self.update_mode(mode_id);
            }
            Event::ConfigError { config_id, message } => {
                self.reject_config(&config_id);
                outcome.config_error = Some(message);
                self.advance_desired_defaults(outcome);
                self.dispatch_pending_prompt(outcome);
            }
            Event::PermissionCancelled(id) => self.requests.retain(|p| p.id != id),
            Event::PromptFailed(error) => {
                self.settle_tools("cancelled");
                self.requests.clear();
                self.turn_started = None;
                self.phase = Phase::Ready;
                self.history.messages.push(Message::Notice(error.clone()));
                self.touch_message(self.history.messages.len() - 1);
                self.history.updated_at = now_millis();
                outcome.prompt_error = Some(error);
            }
            Event::Failed(error) => {
                self.settle_tools("cancelled");
                let stderr = self.client.as_ref().map(Client::stderr).unwrap_or_default();
                self.requests.clear();
                self.prompt_capabilities = PromptCapabilities::default();
                self.available_commands.clear();
                self.config.disconnect();
                self.client = None;
                self.turn_started = None;
                self.first_prompt.recover();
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
                self.settle_tools(if reason == "cancelled" || self.phase == Phase::Stopping {
                    "cancelled"
                } else {
                    "completed"
                });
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
            Event::Text(text) => self.append_text(text),
            Event::Thought(text) => self.append_thought(text),
            Event::Plan(entries) => self.replace_plan(entries),
            Event::Tool(update) => self.update_tool(update),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}
