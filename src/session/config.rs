//! Advertised settings, sequential startup defaults and confirmed user choices.
use super::{Phase, PollOutcome, Session};
use crate::{
    acp::{ConfigOption, ConfigOptionSource},
    storage::SavedConfig,
};
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub(super) struct SessionConfig {
    options: Vec<ConfigOption>,
    in_flight: Option<InFlightConfig>,
    defaults: BTreeMap<String, String>,
    queue: VecDeque<(String, String)>,
}

impl SessionConfig {
    pub(super) fn new(defaults: BTreeMap<String, String>) -> Self {
        Self {
            defaults,
            ..Self::default()
        }
    }

    pub(super) fn disconnect(&mut self) {
        self.options.clear();
        self.in_flight = None;
        self.queue.clear();
    }
}

struct InFlightConfig {
    config_id: String,
    from_user: bool,
}

impl Session {
    pub fn config_options(&self) -> &[ConfigOption] {
        &self.config.options
    }

    pub fn is_switching_config(&self) -> bool {
        self.config.in_flight.is_some()
    }

    pub fn switching_config_id(&self) -> Option<&str> {
        self.config.in_flight.as_ref().map(|c| c.config_id.as_str())
    }

    pub fn set_config_option(&mut self, config_id: &str, value: &str) -> Result<(), String> {
        if self.phase != Phase::Ready {
            return Err("Settings can only be changed while the session is ready".into());
        }
        if self.config.in_flight.is_some() {
            return Err("Wait for the current setting change to finish".into());
        }
        let option = self
            .config
            .options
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
        self.config.in_flight = Some(InFlightConfig {
            config_id: option.id.clone(),
            from_user,
        });
        Ok(())
    }

    pub(super) fn merge_config_options(&mut self, incoming: Vec<ConfigOption>) {
        if incoming
            .iter()
            .any(|o| o.source != ConfigOptionSource::ConfigOption)
        {
            self.config.options = incoming;
        } else {
            let has_model = incoming
                .iter()
                .any(|o| o.effective_category() == Some("model"));
            let has_mode = incoming
                .iter()
                .any(|o| o.effective_category() == Some("mode"));
            let mut merged = incoming;
            for old in &self.config.options {
                match old.source {
                    ConfigOptionSource::LegacyModel if !has_model => merged.push(old.clone()),
                    ConfigOptionSource::LegacyMode if !has_mode => merged.push(old.clone()),
                    _ => {}
                }
            }
            self.config.options = merged;
        }
        self.sync_history_config();
    }

    fn sync_history_config(&mut self) {
        let saved: Vec<SavedConfig> = self
            .config
            .options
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

    pub(super) fn queue_desired_defaults(&mut self) {
        let defaults = std::mem::take(&mut self.config.defaults);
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
        self.config.queue.extend(entries);
    }

    fn default_option(&self, key: &str) -> Option<&ConfigOption> {
        self.config
            .options
            .iter()
            .find(|opt| opt.id == key)
            .or_else(|| {
                self.config
                    .options
                    .iter()
                    .find(|opt| opt.effective_category() == Some(key))
            })
    }

    pub(super) fn advance_desired_defaults(&mut self, outcome: &mut PollOutcome) {
        while self.config.in_flight.is_none() {
            let Some((saved_key, saved_value)) = self.config.queue.pop_front() else {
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

    pub(super) fn confirm_config(
        &mut self,
        config_id: String,
        value: String,
        options: Option<Vec<ConfigOption>>,
        outcome: &mut PollOutcome,
    ) {
        let in_flight = self
            .config
            .in_flight
            .take_if(|pending| pending.config_id == config_id);
        if let Some(new_opts) = options {
            self.merge_config_options(new_opts);
        } else {
            if let Some(opt) = self
                .config
                .options
                .iter_mut()
                .find(|opt| opt.id == config_id)
            {
                opt.current_value = value.clone();
            }
            self.sync_history_config();
        }
        if in_flight.is_some_and(|pending| pending.from_user) {
            let confirmed_value = self
                .config
                .options
                .iter()
                .find(|opt| opt.id == config_id)
                .map(|opt| opt.current_value.clone())
                .unwrap_or(value);
            outcome
                .confirmed_user_configs
                .push((config_id, confirmed_value));
        }
    }

    pub(super) fn update_mode(&mut self, mode_id: String) {
        if let Some(opt) = self.config.options.iter_mut().find(|opt| {
            opt.source == ConfigOptionSource::LegacyMode || opt.effective_category() == Some("mode")
        }) {
            opt.current_value = mode_id;
            self.sync_history_config();
        }
    }

    pub(super) fn reject_config(&mut self, config_id: &str) {
        self.config
            .in_flight
            .take_if(|pending| pending.config_id == config_id);
    }
}

#[test]
fn startup_orders_provider_ids_by_advertised_category() {
    let mut session = Session::draft("/tmp".into(), "Test".into());
    for (id, category, saved) in [
        ("a_effort", "thought_level", "a_effort"),
        ("b_mode", "mode", "mode"),
        ("provider_model", "model", "provider_model"),
    ] {
        session.config.options.push(ConfigOption {
            id: id.into(),
            name: id.into(),
            description: None,
            category: Some(category.into()),
            current_value: "old".into(),
            choices: vec![],
            source: ConfigOptionSource::ConfigOption,
        });
        session.config.defaults.insert(saved.into(), "new".into());
    }
    session.queue_desired_defaults();
    assert_eq!(
        session
            .config
            .queue
            .iter()
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>(),
        ["provider_model", "mode", "a_effort"]
    );
}
