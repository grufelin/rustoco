//! Live state is scoped to one agent process. Restoring a file never starts it.
use crate::acp::{
    self, AvailableCommand, Client, ConfigOption, ConfigOptionSource, Event, PromptCapabilities,
    PromptPart,
};
pub use crate::acp::{PermissionOptionKind, PermissionRequest as Permission};
use crate::storage::{
    Agent, History, Message, PlanEntry, SavedAttachment, SavedConfig, Store, ToolContent,
    ToolLocation, UserMessage, derive_title, now_millis, write_json,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSubmission {
    pub text: String,
    pub parts: Vec<PromptPart>,
    pub saved_attachments: Vec<SavedAttachment>,
}

impl PromptSubmission {
    #[cfg(test)]
    pub fn text_only(text: impl Into<String>) -> Self {
        let text = text.into();
        let parts = if text.is_empty() {
            Vec::new()
        } else {
            vec![PromptPart::Text(text.clone())]
        };
        Self {
            text,
            parts,
            saved_attachments: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.saved_attachments.is_empty() && self.parts.is_empty()
    }

    pub fn title_source(&self) -> String {
        if !self.text.trim().is_empty() {
            self.text.clone()
        } else if let Some(first) = self.saved_attachments.first() {
            if self.saved_attachments.len() == 1 {
                format!("Attached {}", first.name)
            } else {
                format!("Attached {} files", self.saved_attachments.len())
            }
        } else {
            String::new()
        }
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct PollOutcome {
    pub changed: bool,
    pub completed_turn: bool,
    pub failed: bool,
    pub permission_requested: bool,
    pub config_error: Option<String>,
    pub prompt_error: Option<String>,
    pub confirmed_user_configs: Vec<(String, String)>,
}

struct InFlightConfig {
    config_id: String,
    from_user: bool,
}

pub struct Session {
    pub history: History,
    pub phase: Phase,
    pub requests: VecDeque<Permission>,
    pub save_error: Option<String>,
    prompt_capabilities: PromptCapabilities,
    available_commands: Vec<AvailableCommand>,
    config_options: Vec<ConfigOption>,
    in_flight_config: Option<InFlightConfig>,
    desired_defaults: BTreeMap<String, String>,
    startup_config_queue: VecDeque<(String, String)>,
    path: Option<PathBuf>,
    client: Option<Client>,
    pending_prompt: Option<PromptSubmission>,
    failed_prompt: Option<PromptSubmission>,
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
            config_options: Vec::new(),
            in_flight_config: None,
            desired_defaults,
            startup_config_queue: VecDeque::new(),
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
            prompt_capabilities: PromptCapabilities::default(),
            available_commands: Vec::new(),
            config_options: Vec::new(),
            in_flight_config: None,
            desired_defaults: BTreeMap::new(),
            startup_config_queue: VecDeque::new(),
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

    pub fn config_options(&self) -> &[ConfigOption] {
        &self.config_options
    }

    pub fn is_switching_config(&self) -> bool {
        self.in_flight_config.is_some()
    }

    pub fn switching_config_id(&self) -> Option<&str> {
        self.in_flight_config.as_ref().map(|c| c.config_id.as_str())
    }

    pub fn set_desired_defaults(&mut self, defaults: BTreeMap<String, String>) {
        self.desired_defaults = defaults;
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
        self.pending_prompt = Some(submission);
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

    #[cfg(test)]
    pub fn take_failed_prompt(&mut self) -> Option<String> {
        self.failed_prompt.take().map(|sub| sub.text)
    }

    pub fn take_failed_submission(&mut self) -> Option<PromptSubmission> {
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
        if let Some(prompt) = self.pending_prompt.take() {
            self.failed_prompt = Some(prompt);
        }
        self.shutdown();
    }

    pub fn shutdown(&mut self) {
        self.pending_prompt = None;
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
        self.config_options.clear();
        self.in_flight_config = None;
        self.startup_config_queue.clear();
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
        self.failed_prompt = None;
        self.dirty = false;
        Ok(())
    }

    fn settle_tools(&mut self, status: &str) {
        if !matches!(self.phase, Phase::Running | Phase::Stopping) {
            return;
        }
        for index in (0..self.history.messages.len()).rev() {
            match &mut self.history.messages[index] {
                Message::User(_) | Message::TurnEnd { .. } => break,
                Message::Tool { status: old, .. } if unfinished_tool(old) => {
                    *old = status.into();
                    self.touch_message(index);
                }
                _ => {}
            }
        }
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

    pub fn prompt_submission(&mut self, submission: PromptSubmission) -> Result<(), String> {
        if self.phase != Phase::Ready || submission.is_empty() {
            return Err("Wait for a ready session and enter a prompt".into());
        }
        if self.in_flight_config.is_some() {
            return Err("Wait for the current setting change to finish".into());
        }
        self.client()?.prompt_parts(&submission.parts)?;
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
        Ok(())
    }

    pub fn set_config_option(&mut self, config_id: &str, value: &str) -> Result<(), String> {
        if self.phase != Phase::Ready {
            return Err("Settings can only be changed while the session is ready".into());
        }
        if self.in_flight_config.is_some() {
            return Err("Wait for the current setting change to finish".into());
        }
        let option = self
            .config_options
            .iter()
            .find(|opt| opt.id == config_id)
            .cloned()
            .ok_or_else(|| format!("Unknown session setting {config_id:?}"))?;
        if !option.choices.is_empty() && !option.has_value(value) {
            return Err(format!("Unsupported value {value:?} for {}", option.name));
        }
        if option.current_value == value {
            return Ok(());
        }
        self.send_config_change(&option, value, true)
    }

    fn send_config_change(
        &mut self,
        option: &ConfigOption,
        value: &str,
        from_user: bool,
    ) -> Result<(), String> {
        match option.source {
            ConfigOptionSource::ConfigOption => {
                self.client()?.set_config_option(&option.id, value)?;
            }
            ConfigOptionSource::LegacyMode => {
                self.client()?.set_mode(value)?;
            }
            ConfigOptionSource::LegacyModel => {
                self.client()?.set_model(value)?;
            }
        }
        self.in_flight_config = Some(InFlightConfig {
            config_id: option.id.clone(),
            from_user,
        });
        Ok(())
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

    fn merge_config_options(&mut self, incoming: Vec<ConfigOption>) {
        if incoming
            .iter()
            .any(|o| o.source != ConfigOptionSource::ConfigOption)
        {
            self.config_options = incoming;
        } else {
            let has_model = incoming
                .iter()
                .any(|o| o.effective_category() == Some("model"));
            let has_mode = incoming
                .iter()
                .any(|o| o.effective_category() == Some("mode"));
            let mut merged = incoming;
            for old in &self.config_options {
                match old.source {
                    ConfigOptionSource::LegacyModel if !has_model => merged.push(old.clone()),
                    ConfigOptionSource::LegacyMode if !has_mode => merged.push(old.clone()),
                    _ => {}
                }
            }
            self.config_options = merged;
        }
        self.sync_history_config();
    }

    fn sync_history_config(&mut self) {
        let saved: Vec<SavedConfig> = self
            .config_options
            .iter()
            .filter(|opt| !opt.current_value.is_empty())
            .map(|opt| SavedConfig {
                id: opt.id.clone(),
                name: opt.name.clone(),
                category: opt.category.clone(),
                value: opt.current_value.clone(),
                value_name: opt.current_choice().map(|c| c.name.clone()),
            })
            .collect();
        if !saved.is_empty() && self.history.config != saved {
            self.history.config = saved;
            self.dirty = true;
        }
    }

    fn queue_desired_defaults(&mut self) {
        let defaults = std::mem::take(&mut self.desired_defaults);
        if defaults.is_empty() {
            return;
        }
        let mut entries: Vec<(String, String)> = defaults.into_iter().collect();
        entries.sort_by_key(|(key, _)| {
            match self
                .default_option(key)
                .and_then(ConfigOption::effective_category)
            {
                Some("model") => 0,
                Some("mode") => 1,
                Some("thought_level") => 2,
                _ => 3,
            }
        });
        self.startup_config_queue.extend(entries);
    }

    fn default_option(&self, key: &str) -> Option<&ConfigOption> {
        self.config_options
            .iter()
            .find(|opt| opt.id == key)
            .or_else(|| {
                self.config_options
                    .iter()
                    .find(|opt| opt.effective_category() == Some(key))
            })
    }

    fn advance_desired_defaults(&mut self, outcome: &mut PollOutcome) {
        while self.in_flight_config.is_none() {
            let Some((saved_key, saved_value)) = self.startup_config_queue.pop_front() else {
                break;
            };
            let matched = self.default_option(&saved_key).cloned();
            let Some(option) = matched else {
                continue;
            };
            if option.current_value == saved_value || !option.has_value(&saved_value) {
                continue;
            }
            if let Err(error) = self.send_config_change(&option, &saved_value, false) {
                outcome.config_error = Some(error);
                break;
            }
        }
    }

    fn dispatch_pending_prompt(&mut self, outcome: &mut PollOutcome) {
        if self.in_flight_config.is_some() || self.phase != Phase::Ready {
            return;
        }
        if let Some(prompt) = self.pending_prompt.take()
            && let Err(error) = self.prompt_submission(prompt.clone())
        {
            if self.client.is_some() && !error.contains("ACP writer is closed") {
                self.failed_prompt = Some(prompt);
                outcome.prompt_error = Some(error);
            } else {
                let stderr = self.client.as_ref().map(Client::stderr).unwrap_or_default();
                self.client = None;
                self.prompt_capabilities = PromptCapabilities::default();
                self.available_commands.clear();
                self.config_options.clear();
                self.in_flight_config = None;
                self.startup_config_queue.clear();
                self.failed_prompt = Some(prompt);
                self.phase = Phase::Disconnected { error, stderr };
                outcome.failed = true;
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
                if was_new && !self.desired_defaults.is_empty() {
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
                let in_flight = self
                    .in_flight_config
                    .take_if(|pending| pending.config_id == config_id);
                if let Some(new_opts) = options {
                    self.merge_config_options(new_opts);
                } else {
                    if let Some(opt) = self
                        .config_options
                        .iter_mut()
                        .find(|opt| opt.id == config_id)
                    {
                        opt.current_value = value.clone();
                    }
                    self.sync_history_config();
                }
                if in_flight.is_some_and(|pending| pending.from_user) {
                    let confirmed_value = self
                        .config_options
                        .iter()
                        .find(|opt| opt.id == config_id)
                        .map(|opt| opt.current_value.clone())
                        .unwrap_or(value);
                    outcome
                        .confirmed_user_configs
                        .push((config_id, confirmed_value));
                }
                self.advance_desired_defaults(outcome);
                self.dispatch_pending_prompt(outcome);
            }
            Event::CurrentMode(mode_id) => {
                if let Some(opt) = self.config_options.iter_mut().find(|opt| {
                    opt.source == ConfigOptionSource::LegacyMode
                        || opt.effective_category() == Some("mode")
                }) {
                    opt.current_value = mode_id;
                    self.sync_history_config();
                }
            }
            Event::ConfigError { config_id, message } => {
                self.in_flight_config
                    .take_if(|pending| pending.config_id == config_id);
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
                self.config_options.clear();
                self.in_flight_config = None;
                self.startup_config_queue.clear();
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
                        if let Some(new_status) = update.status
                            && !(matches!(status.as_str(), "completed" | "failed")
                                && unfinished_tool(&new_status))
                        {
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

fn unfinished_tool(status: &str) -> bool {
    matches!(status, "pending" | "in_progress" | "running")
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

#[test]
fn startup_defaults_apply_before_first_prompt_and_preserve_config_on_disconnect() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let log_file = dir.path().join("rpc-order.log");
    // Script records each incoming RPC method/params to rpc-order.log, advertises model+mode,
    // handles set_config_option for model, rejects a later invalid choice without exiting,
    // and answers the prompt.
    let script = format!(
        concat!(
            "read _; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}'; "#,
            "read _; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s-cfg","configOptions":[{{"id":"model","name":"Model","category":"model","type":"select","currentValue":"fast","options":[{{"value":"fast","name":"Fast"}},{{"value":"smart","name":"Smart"}}]}},{{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"code","options":[{{"value":"code","name":"Code"}},{{"value":"plan","name":"Plan"}}]}}]}}}}'; "#,
            "read r3; printf '%s\n' \"$r3\" >> '{log}'; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":3,"result":{{"configOptions":[{{"id":"model","name":"Model","category":"model","type":"select","currentValue":"smart","options":[{{"value":"fast","name":"Fast"}},{{"value":"smart","name":"Smart"}}]}},{{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"code","options":[{{"value":"code","name":"Code"}},{{"value":"plan","name":"Plan"}}]}}]}}}}'; "#,
            "read r4; printf '%s\n' \"$r4\" >> '{log}'; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s-cfg","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Applied smart"}}}}}}}}'; "#,
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":4,"result":{{"stopReason":"end_turn"}}}}'; "#,
            // Next user-initiated mode switch returns an error (must stay Ready!)
            "read r5; printf '%s\n' \"$r5\" >> '{log}'; ",
            r#"printf '%s\n' '{{"jsonrpc":"2.0","id":5,"error":{{"code":-32602,"message":"Mode locked"}}}}'; "#,
            "sleep 5",
        ),
        log = log_file.display()
    );
    let agent = Agent {
        name: "Scripted".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script],
    };
    let defaults = BTreeMap::from([
        ("model".into(), "smart".into()),
        ("mode".into(), "code".into()), // already current -> must NOT send redundant RPC
        ("unknown".into(), "bogus".into()), // unadvertised -> skipped silently
        ("thought_level".into(), "high".into()), // unadvertised -> skipped silently
    ]);
    let mut session = Session::draft_with_defaults(dir.path().into(), agent.name.clone(), defaults);
    session
        .start_with_prompt(&store, &agent, "First prompt", || {})
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready || session.history.messages.len() < 3 {
        session.poll();
        assert!(
            Instant::now() < deadline,
            "timed out; phase={:?}, msgs={:?}",
            session.phase,
            session.history.messages
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    // Verify set_config_option ran BEFORE session/prompt.
    let rpc_lines: Vec<Value> = std::fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rpc_lines.len(), 2);
    assert_eq!(rpc_lines[0]["method"], "session/set_config_option");
    assert_eq!(rpc_lines[0]["params"]["configId"], "model");
    assert_eq!(rpc_lines[0]["params"]["value"], "smart");
    assert_eq!(rpc_lines[1]["method"], "session/prompt");

    assert_eq!(session.history.config_display("model"), Some("Smart"));
    assert_eq!(session.history.config_display("mode"), Some("Code"));

    // User-initiated switch rejected by agent reports non-fatal config_error and keeps session Ready.
    session.set_config_option("mode", "plan").unwrap();
    assert!(session.is_switching_config());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got_error = None;
    while session.is_switching_config() {
        let out = session.poll();
        if out.config_error.is_some() {
            got_error = out.config_error;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        got_error
            .as_deref()
            .is_some_and(|e| e.contains("Mode locked"))
    );
    assert_eq!(session.phase, Phase::Ready);
    assert_eq!(session.history.config_display("mode"), Some("Code"));

    // Disconnecting clears live options but preserves History.config on disk.
    session.stop();
    assert_eq!(session.phase, Phase::Saved);
    assert!(session.config_options().is_empty());
    assert_eq!(session.history.config_display("model"), Some("Smart"));
    let restored = store.histories().unwrap().pop().unwrap().1.unwrap();
    assert_eq!(restored.config_display("model"), Some("Smart"));
    assert_eq!(restored.config_display("mode"), Some("Code"));
}

#[test]
fn legacy_models_and_modes_switch_via_session_api_and_handle_current_mode_update() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"leg-1","models":{"currentModelId":"gpt-4","availableModels":[{"modelId":"gpt-4","name":"GPT-4"},{"modelId":"gpt-5","name":"GPT-5"}]},"modes":{"currentModeId":"code","availableModes":[{"id":"code","name":"Code"},{"id":"plan","name":"Plan"}]}}}';"#,
        "read req_model;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{}}';"#,
        "read req_mode;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"currentModeId":"plan"}}';"#,
        r#"printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"leg-1","update":{"sessionUpdate":"current_mode_update","currentModeId":"code"}}}';"#,
        "sleep 5",
    );
    let agent = Agent {
        name: "Legacy".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
    };
    let mut session = Session::create(&store, &agent, dir.path().into(), "Legacy".into()).unwrap();
    session.connect(&agent, || {});

    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.config_options().len(), 2);
    assert_eq!(session.history.config_display("model"), Some("GPT-4"));
    assert_eq!(session.history.config_display("mode"), Some("Code"));

    session.set_config_option("model", "gpt-5").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut confirmed = Vec::new();
    while session.is_switching_config() {
        let out = session.poll();
        confirmed.extend(out.confirmed_user_configs);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(confirmed, vec![("model".into(), "gpt-5".into())]);
    assert_eq!(session.history.config_display("model"), Some("GPT-5"));

    session.set_config_option("mode", "plan").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.is_switching_config() || session.history.config_display("mode") != Some("Code") {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    // Live current_mode_update switched mode back to Code cleanly.
    assert_eq!(session.history.config_display("mode"), Some("Code"));
}

#[test]
fn session_tracks_capabilities_commands_and_preserves_submission_on_capability_error() {
    use crate::storage::AttachmentKind;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let script = concat!(
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":false,"embeddedContext":true}}}}';"#,
        "read _;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"cmd-1"}}';"#,
        r#"printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cmd-1","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"review","description":"Review changes","input":{"hint":"branch"}}]}}}' ;"#,
        "read prompt;",
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}';"#,
        "sleep 5",
    );
    let agent = Agent {
        name: "NoImages".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
    };
    let mut session = Session::draft(dir.path().into(), "NoImages".into());
    let submission = PromptSubmission {
        text: "Look at this".into(),
        parts: vec![
            PromptPart::Text("Look at this".into()),
            PromptPart::Image {
                name: "clip.png".into(),
                mime_type: "image/png".into(),
                data: vec![1, 2, 3],
                uri: None,
            },
        ],
        saved_attachments: vec![SavedAttachment {
            name: "clip.png".into(),
            kind: AttachmentKind::Image,
            path: None,
            mime_type: Some("image/png".into()),
            bytes: Some(3),
        }],
    };
    session
        .start_with_submission(&store, &agent, submission.clone(), || {})
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut prompt_error = None;
    while session.phase != Phase::Ready || session.available_commands().is_empty() {
        let out = session.poll();
        if out.prompt_error.is_some() {
            prompt_error = out.prompt_error;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    // Agent rejected image capability without disconnecting the session!
    assert_eq!(session.phase, Phase::Ready);
    assert!(
        prompt_error
            .as_deref()
            .is_some_and(|e| e.contains("does not advertise image")),
        "got {prompt_error:?}"
    );
    assert_eq!(session.take_failed_submission(), Some(submission));
    assert!(!session.prompt_capabilities().image);
    assert!(session.prompt_capabilities().embedded_context);
    assert_eq!(session.available_commands().len(), 1);
    assert_eq!(session.available_commands()[0].name, "review");

    // Text-only prompt still succeeds on the live session.
    session.prompt("Text fallback").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.phase != Phase::Ready {
        session.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(
        session.history.messages.first(),
        Some(Message::User(m)) if m.text == "Text fallback" && m.attachments.is_empty()
    ));
}

#[cfg(test)]
mod turn_tests {
    use super::*;
    use std::{fs, thread, time::Duration};

    fn scripted_turn(store: &Store, body: &str) -> Session {
        let script = format!(
            r#"
read _
echo '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}'
read _
echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s"}}}}'
read _
permission() {{
    printf '{{"jsonrpc":"2.0","id":"%s","method":"session/request_permission","params":{{"sessionId":"s","toolCall":{{"toolCallId":"t"}},"options":[{{"optionId":"allow","name":"Allow"}}]}}}}\n' "$1"
}}
update() {{
    printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s","update":%s}}}}\n' "$1"
}}
{body}
"#
        );
        let agent = Agent {
            name: "Scripted".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script],
        };
        let mut session = Session::draft(store.0.clone(), agent.name.clone());
        session
            .start_with_prompt(store, &agent, "first", || {})
            .unwrap();
        session
    }

    fn poll_until(
        session: &mut Session,
        done: impl Fn(&Session, &PollOutcome) -> bool,
    ) -> PollOutcome {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let outcome = session.poll();
            if done(session, &outcome) {
                return outcome;
            }
            assert!(
                Instant::now() < deadline,
                "phase: {:?}, requests: {:?}",
                session.phase,
                session.requests
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn withdrawn_permissions_leave_next_answerable() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(
            &store,
            r#"
permission first
permission second
permission third
echo '{"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":"third"}}'
echo '{"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":"first"}}'
read third
read first
read second
case "$third $first $second" in
    *third*cancelled*first*cancelled*second*selected*) echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}';;
esac
read _
"#,
        );
        poll_until(&mut session, |s, _| {
            s.requests.len() == 1 && s.requests[0].id == "second"
        });
        session.answer("second".into(), Some("allow")).unwrap();
        poll_until(&mut session, |_, out| out.completed_turn);
        assert!(session.requests.is_empty());
    }

    #[test]
    fn prompt_errors_allow_followup_and_preserve_terminal_tool_status() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(
            &store,
            r#"
update '{"sessionUpdate":"tool_call_update","toolCallId":"t","status":"failed"}'
update '{"sessionUpdate":"tool_call","toolCallId":"t","title":"late"}'
update '{"sessionUpdate":"tool_call","toolCallId":"t","title":"duplicate","status":"pending"}'
update '{"sessionUpdate":"tool_call","toolCallId":"u"}'
echo '{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"Try again"}}'
read _
echo '{"jsonrpc":"2.0","id":4,"result":{}}'
read _
update '{"sessionUpdate":"tool_call","toolCallId":"v","status":"running"}'
echo '{"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}'
read _
"#,
        );
        for (error, prompt) in [("Try again", "second"), ("stopReason", "third")] {
            let outcome = poll_until(&mut session, |_, out| out.prompt_error.is_some());
            assert!(outcome.prompt_error.unwrap().contains(error));
            assert_eq!(session.phase, Phase::Ready);
            assert!(session.turn_started.is_none());
            session.prompt(prompt).unwrap();
        }
        poll_until(&mut session, |_, out| out.completed_turn);
        let statuses: Vec<_> = session
            .history
            .messages
            .iter()
            .filter_map(|m| match m {
                Message::Tool { status, .. } => Some(status.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(statuses, ["failed", "cancelled", "completed"]);
    }

    #[test]
    fn agent_exit_with_inherited_pipes_clears_permission_and_settles_history() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(
            &store,
            r#"
sleep 30 &
echo $! > helper.pid
update '{"sessionUpdate":"tool_call","toolCallId":"t","status":"in_progress"}'
permission first
echo "lost agent" >&2
exit 9
"#,
        );
        poll_until(&mut session, |_, out| out.failed);
        assert!(
            matches!(&session.phase, Phase::Disconnected { error, stderr } if error.contains("exit status: 9") && stderr.contains("lost agent"))
        );
        assert!(session.requests.is_empty());
        let pid = fs::read_to_string(dir.path().join("helper.pid")).unwrap();
        crate::platform::assert_process_dead(pid.trim());
        let history = store.histories().unwrap().pop().unwrap().1.unwrap();
        assert!(
            matches!(&history.messages[1], Message::Tool { status, .. } if status == "cancelled")
        );
    }

    #[test]
    fn cancelled_turn_reloads_with_settled_tool() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(
            &store,
            r#"
update '{"sessionUpdate":"tool_call","toolCallId":"t"}'
permission first
read _
echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}'
read _
"#,
        );
        poll_until(&mut session, |s, _| !s.requests.is_empty());
        session.cancel().unwrap();
        poll_until(&mut session, |_, out| out.completed_turn);
        let history = store.histories().unwrap().pop().unwrap().1.unwrap();
        assert!(
            matches!(&history.messages[1], Message::Tool { status, .. } if status == "cancelled")
        );
    }

    #[test]
    fn stop_and_shutdown_checkpoint_queued_output_from_streaming_agent() {
        for stop in [Session::stop, Session::shutdown] {
            let dir = tempfile::tempdir().unwrap();
            let store = Store(dir.path().into());
            let mut session = scripted_turn(
                &store,
                r#"
while [ ! -f start ]; do sleep 0.01; done
update '{"sessionUpdate":"tool_call","toolCallId":"t","status":"running"}'
update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"buffered"}}'
touch streaming
while :; do update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"."}}'; done
"#,
            );
            poll_until(&mut session, |s, _| s.phase == Phase::Running);
            fs::write(dir.path().join("start"), "").unwrap();
            let start = Instant::now();
            while !dir.path().join("streaming").exists() {
                assert!(start.elapsed() < Duration::from_secs(3));
                thread::yield_now();
            }
            stop(&mut session);
            assert!(start.elapsed() < Duration::from_secs(3));
            let history = store.histories().unwrap().pop().unwrap().1.unwrap();
            assert!(
                matches!(&history.messages[1], Message::Tool { status, .. } if status == "cancelled")
            );
            assert!(
                matches!(&history.messages[2], Message::Assistant(text) if text.starts_with("buffered"))
            );
        }
    }

    #[test]
    fn failed_delete_keeps_saved_session_and_retry_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into());
        let mut session = scripted_turn(&store, "read _");
        poll_until(&mut session, |s, _| s.phase == Phase::Running);
        let path = session.path.clone().unwrap();
        let backup = path.with_extension("bak");
        fs::rename(&path, &backup).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(session.stop_and_delete(&store).is_err());
        assert_eq!(session.phase, Phase::Saved);
        assert_eq!(session.path.as_ref(), Some(&path));
        fs::remove_dir(&path).unwrap();
        fs::rename(backup, &path).unwrap();
        session.rename("Recovered").unwrap();
        assert_eq!(
            store.histories().unwrap().pop().unwrap().1.unwrap().title,
            "Recovered"
        );
        session.stop_and_delete(&store).unwrap();
        drop(session);
        assert!(store.histories().unwrap().is_empty());
    }

    #[test]
    fn startup_orders_provider_ids_by_advertised_category() {
        let mut session = Session::draft("/tmp".into(), "Test".into());
        for (id, category, saved) in [
            ("a_effort", "thought_level", "a_effort"),
            ("b_mode", "mode", "mode"),
            ("provider_model", "model", "provider_model"),
        ] {
            session.config_options.push(ConfigOption {
                id: id.into(),
                name: id.into(),
                description: None,
                category: Some(category.into()),
                current_value: "old".into(),
                choices: vec![],
                source: ConfigOptionSource::ConfigOption,
            });
            session.desired_defaults.insert(saved.into(), "new".into());
        }
        session.queue_desired_defaults();
        assert_eq!(
            session
                .startup_config_queue
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>(),
            ["provider_model", "mode", "a_effort"]
        );
    }
}
