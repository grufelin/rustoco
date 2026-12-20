use super::{Agent, App, Phase, TextEdit, Tx};
use crate::{
    acp::{AgentProbe, ProbeError, ProbeInfo},
    appearance::{DEFAULT_TEXT_SIZE, MAX_TEXT_SIZE, MIN_TEXT_SIZE, ThemePreference},
    rendering::RenderMode,
    storage::AgentSource,
};
use rune::{El, ScrollSpec, col, row, text};
use rune_kit_core::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, Divider, Kit, KitEnv, Switch,
    TextInput, scroll_bar,
};
use runestone::{shell::scroll_edges, theme::WindowTheme};
use std::{collections::HashMap, time::Duration};

const AGENT_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PROBE_STDERR_LINES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ProbeTarget {
    Agent(String),
    Form,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ProbeStatus {
    Running,
    Connected(ProbeInfo),
    Failed(ProbeError),
}

struct TestedCommand {
    program: String,
    args: Vec<String>,
    status: ProbeStatus,
}

pub(super) struct Form {
    name: TextEdit,
    program: TextEdit,
    args: TextEdit,
    /// Original name when editing an existing configured agent in `agents.json`.
    editing: Option<String>,
    /// Name of a discovered `PATH` agent currently loaded into the form to override.
    overriding: Option<String>,
    form_error: Option<String>,
    active_probe: Option<(ProbeTarget, AgentProbe)>,
    probe_results: HashMap<ProbeTarget, TestedCommand>,
}

impl Form {
    pub fn new() -> Self {
        Self {
            name: TextEdit::default(),
            program: TextEdit::default(),
            args: TextEdit::default(),
            editing: None,
            overriding: None,
            form_error: None,
            active_probe: None,
            probe_results: HashMap::new(),
        }
    }

    fn has_input(&self) -> bool {
        self.editing.is_some()
            || self.overriding.is_some()
            || !self.name.text.is_empty()
            || !self.program.text.is_empty()
            || !self.args.text.is_empty()
    }

    fn clear(&mut self) {
        self.name.clear();
        self.program.clear();
        self.args.clear();
        self.editing = None;
        self.overriding = None;
        self.form_error = None;
        self.invalidate(&ProbeTarget::Form);
    }

    #[cfg(test)]
    fn set_inputs(&mut self, name: &str, program: &str, args: &str) {
        self.name = TextEdit::new(name);
        self.program = TextEdit::new(program);
        self.args = TextEdit::new(args);
    }

    fn invalidate(&mut self, target: &ProbeTarget) {
        if self
            .active_probe
            .as_ref()
            .is_some_and(|(active, _)| active == target)
        {
            self.active_probe = None;
        }
        self.probe_results.remove(target);
    }

    fn probe_status(
        &self,
        target: &ProbeTarget,
        program: &str,
        args: &[String],
    ) -> Option<&ProbeStatus> {
        let tested = self.probe_results.get(target)?;
        (tested.program == program && tested.args == args).then_some(&tested.status)
    }

    fn form_status(&self) -> Option<&ProbeStatus> {
        self.probe_results.get(&ProbeTarget::Form)?;
        self.probe_status(
            &ProbeTarget::Form,
            self.program.text.trim(),
            &parse_args_input(&self.args.text).ok()?,
        )
    }
}

fn parse_args_input(raw: &str) -> Result<Vec<String>, String> {
    match raw.trim() {
        "" => Ok(Vec::new()),
        trimmed => serde_json::from_str::<Vec<String>>(trimmed)
            .map_err(|e| format!("Arguments need a JSON array of strings: {e}")),
    }
}

fn format_command(agent: &Agent) -> String {
    if agent.args.is_empty() {
        agent.program.clone()
    } else {
        format!("{} {}", agent.program, agent.args.join(" "))
    }
}

fn tail_stderr(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() <= MAX_PROBE_STDERR_LINES {
        lines.join("\n")
    } else {
        let skipped = lines.len() - MAX_PROBE_STDERR_LINES;
        format!(
            "… ({skipped} earlier lines omitted)\n{}",
            lines[skipped..].join("\n")
        )
    }
}

impl App {
    #[cfg(test)]
    pub(super) fn form_set_for_test(&mut self, name: &str, program: &str, args: &str) {
        self.form.set_inputs(name, program, args);
    }

    pub(super) fn poll_agent_probe(&mut self) -> bool {
        let Some(outcome) = self
            .form
            .active_probe
            .as_ref()
            .and_then(|(_, probe)| probe.try_recv())
        else {
            return false;
        };
        let Some((target, _)) = self.form.active_probe.take() else {
            return false;
        };
        let status = match outcome {
            Ok(info) => ProbeStatus::Connected(info),
            Err(err) => ProbeStatus::Failed(err),
        };
        if let Some(tested) = self.form.probe_results.get_mut(&target) {
            tested.status = status;
        }
        true
    }

    fn start_probe(&mut self, target: ProbeTarget, program: String, args: Vec<String>) {
        if let Some((previous, _)) = self.form.active_probe.take() {
            self.form.probe_results.remove(&previous);
        }
        self.form.probe_results.insert(
            target.clone(),
            TestedCommand {
                program: program.clone(),
                args: args.clone(),
                status: ProbeStatus::Running,
            },
        );
        let wake = self.waker.clone();
        let probe = AgentProbe::start(program, args, AGENT_PROBE_TIMEOUT, move || {
            if let Some(w) = &wake {
                w();
            }
        });
        self.form.active_probe = Some((target, probe));
    }

    fn test_listed_agent(&mut self, index: usize) {
        let Some(entry) = self.agent_entries.get(index) else {
            return;
        };
        let name = entry.agent.name.clone();
        let program = entry.agent.program.clone();
        let args = entry.agent.args.clone();
        self.start_probe(ProbeTarget::Agent(name), program, args);
    }

    fn test_form_agent(&mut self) {
        let program = self.form.program.text.trim().to_owned();
        if program.is_empty() {
            self.form.form_error = Some("Enter an executable to test the connection.".into());
            return;
        }
        let args = match parse_args_input(&self.form.args.text) {
            Ok(args) => args,
            Err(err) => {
                self.form.form_error = Some(err);
                return;
            }
        };
        self.form.form_error = None;
        self.start_probe(ProbeTarget::Form, program, args);
    }

    fn edit_agent(&mut self, index: usize) {
        let Some(entry) = self.agent_entries.get(index).cloned() else {
            return;
        };
        self.form.name = TextEdit::new(&entry.agent.name);
        self.form.program = TextEdit::new(&entry.agent.program);
        self.form.args = TextEdit::new(&serde_json::to_string(&entry.agent.args).unwrap());
        self.form.editing = (entry.source == AgentSource::Configured).then_some(entry.agent.name);
        self.form.overriding =
            (entry.source == AgentSource::Discovered).then_some(self.form.name.text.clone());
        self.form.form_error = None;
        self.form.invalidate(&ProbeTarget::Form);
        self.form
            .invalidate(&ProbeTarget::Agent(self.form.name.text.clone()));
    }

    fn save_agent(&mut self) -> Result<(), String> {
        let store = self.store.as_ref().ok_or("No writable config directory")?;
        let name = self.form.name.text.trim();
        let program = self.form.program.text.trim();
        let args = parse_args_input(&self.form.args.text)?;
        let agent = Agent {
            name: name.into(),
            program: program.into(),
            args,
        };
        agent.validate().map_err(|e| e.to_string())?;
        let previous_name = self.form.editing.clone();
        let entries = store
            .upsert_agent(previous_name.as_deref(), agent)
            .map_err(|e| format!("Check agents.json: {e}"))?;
        let saved_name = name.to_owned();
        self.set_agent_entries(entries);
        self.agents_load_failed = false;
        self.agents_error = None;
        self.form
            .invalidate(&ProbeTarget::Agent(saved_name.clone()));
        if let Some(old) = &previous_name {
            self.form.invalidate(&ProbeTarget::Agent(old.clone()));
        }
        for i in 0..self.sessions.len() {
            let session = &self.sessions[i].session;
            if session.phase == Phase::Draft
                && (session.history.agent.is_empty()
                    || previous_name.as_ref() == Some(&session.history.agent))
            {
                self.reassign_draft(i, saved_name.clone());
            }
        }
        self.form.clear();
        self.shell.overlays.toast = Some(format!("Saved agent {saved_name}"));
        Ok(())
    }

    fn reassign_draft(&mut self, index: usize, name: String) {
        let defaults = self
            .project_for_cwd(&self.sessions[index].normalized_cwd)
            .map(|project| self.agent_defaults_for(project, &name))
            .unwrap_or_default();
        let session = &mut self.sessions[index].session;
        session.history.agent = name;
        session.set_desired_defaults(defaults);
    }

    fn remove_agent(&mut self, index: usize) -> Result<(), String> {
        let Some(entry) = self.agent_entries.get(index).cloned() else {
            return Ok(());
        };
        if entry.source != AgentSource::Configured {
            return Err(format!(
                "{} is auto-discovered on PATH and is not stored in agents.json.",
                entry.agent.name
            ));
        }
        let store = self.store.as_ref().ok_or("No writable config directory")?;
        let name = entry.agent.name;
        let entries = store
            .remove_agent(&name)
            .map_err(|e| format!("Check agents.json: {e}"))?;
        self.set_agent_entries(entries);
        self.agents_load_failed = false;
        self.agents_error = None;
        self.form.invalidate(&ProbeTarget::Agent(name.clone()));
        if self.form.editing.as_deref() == Some(name.as_str()) {
            self.form.clear();
        }
        if !self.has_agent(&name) {
            let fallback_default = self
                .agents
                .first()
                .map(|a| a.name.clone())
                .unwrap_or_default();
            for i in 0..self.sessions.len() {
                if self.sessions[i].session.phase == Phase::Draft
                    && self.sessions[i].session.history.agent == name
                {
                    let cwd = self.sessions[i].normalized_cwd.clone();
                    let next_agent = self
                        .project_for_cwd(&cwd)
                        .map(|project| self.default_agent_for(project))
                        .filter(|candidate| !candidate.is_empty())
                        .unwrap_or_else(|| fallback_default.clone());
                    self.reassign_draft(i, next_agent);
                }
            }
        }
        self.shell.overlays.toast = Some(if self.has_agent(&name) {
            format!("Removed custom override for {name}")
        } else {
            format!("Removed agent {name}")
        });
        Ok(())
    }

    pub(super) fn settings_view(
        &self,
        k: &Kit,
        style: &WindowTheme,
        env: &KitEnv,
        reduced_motion: bool,
    ) -> El {
        let card_kit = style.card.kit(env);
        let recessed = style.recessed.kit(env);
        let section_heading = |title: &str| {
            text(title)
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .px(2.)
        };
        let card_box = || {
            col()
                .w_full()
                .padding(12.)
                .gap(10.)
                .fill(card_kit.c.page)
                .border(1., k.c.border_muted)
                .radius(k.radius.lg)
        };

        let back_label = if self.last_session.is_some() || !self.sessions.is_empty() {
            "Back to session"
        } else {
            "Done"
        };
        let header = row()
            .w_full()
            .center_y()
            .gap(10.)
            .flex_wrap()
            .child(
                text("Settings")
                    .font(k.ty.ui_medium)
                    .color(k.c.text_strong)
                    .grow(1.)
                    .min_w(120.),
            )
            .child(
                Button::new(back_label)
                    .control_size(ControlSize::Small)
                    .variant(ButtonVariant::Neutral)
                    .build(k)
                    .key("settings-back")
                    .on_press(|s: &mut App, tx: &mut Tx| s.leave_settings(tx)),
            );

        // Section 1: Appearance
        let appearance = self.live_appearance();
        let active_scheme = appearance.theme;
        let mut theme_buttons = row().gap(6.).flex_wrap();
        for pref in ThemePreference::ALL {
            theme_buttons = theme_buttons.child(
                Button::new(pref.label())
                    .control_size(ControlSize::Small)
                    .variant(if active_scheme == pref {
                        ButtonVariant::Submit
                    } else {
                        ButtonVariant::Neutral
                    })
                    .build(&card_kit)
                    .key(pref.key())
                    .on_press(move |s: &mut App, tx: &mut Tx| s.set_theme(pref, tx)),
            );
        }
        let theme_row = row()
            .w_full()
            .center_y()
            .gap(10.)
            .flex_wrap()
            .child(
                text("Theme")
                    .font(card_kit.ty.ui)
                    .color(card_kit.c.text_strong)
                    .grow(1.)
                    .min_w(120.),
            )
            .child(theme_buttons);

        let text_size = appearance.text_size;
        let mut size_controls = row()
            .center_y()
            .gap(6.)
            .flex_wrap()
            .child(
                Button::new("-")
                    .help("Decrease text size")
                    .control_size(ControlSize::Small)
                    .variant(ButtonVariant::Neutral)
                    .disabled(text_size <= MIN_TEXT_SIZE)
                    .build(&card_kit)
                    .label("Decrease text size")
                    .key("text-size-dec")
                    .on_press(move |s: &mut App, _: &mut Tx| {
                        s.set_text_size(text_size.saturating_sub(1));
                    }),
            )
            .child(
                text(format!("{text_size} px"))
                    .key("text-size-value")
                    .font(card_kit.ty.ui_medium)
                    .color(card_kit.c.text_strong)
                    .px(6.),
            )
            .child(
                Button::new("+")
                    .help("Increase text size")
                    .control_size(ControlSize::Small)
                    .variant(ButtonVariant::Neutral)
                    .disabled(text_size >= MAX_TEXT_SIZE)
                    .build(&card_kit)
                    .label("Increase text size")
                    .key("text-size-inc")
                    .on_press(move |s: &mut App, _: &mut Tx| {
                        s.set_text_size(text_size.saturating_add(1));
                    }),
            );
        if text_size != DEFAULT_TEXT_SIZE {
            size_controls = size_controls.child(
                Button::new("Reset")
                    .control_size(ControlSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .build(&card_kit)
                    .key("text-size-reset")
                    .on_press(|s: &mut App, _: &mut Tx| s.set_text_size(DEFAULT_TEXT_SIZE)),
            );
        }
        let size_row = row()
            .w_full()
            .center_y()
            .gap(10.)
            .flex_wrap()
            .child(
                text("Text size")
                    .font(card_kit.ty.ui)
                    .color(card_kit.c.text_strong)
                    .grow(1.)
                    .min_w(120.),
            )
            .child(size_controls);

        let motion_row = row()
            .w_full()
            .center_y()
            .gap(10.)
            .child(
                col()
                    .grow(1.)
                    .min_w(0.)
                    .gap(2.)
                    .child(
                        text("Reduced motion")
                            .font(card_kit.ty.ui)
                            .color(card_kit.c.text_strong)
                            .wrap(),
                    )
                    .child(
                        text("Skip transitions, scroll fades, and spinner motion")
                            .font(card_kit.ty.small)
                            .color(card_kit.c.text_muted)
                            .wrap(),
                    ),
            )
            .child(
                Switch::new(reduced_motion)
                    .label("Reduced motion")
                    .hide_label()
                    .on_toggle_tx(move |s: &mut App, tx: &mut Tx| {
                        s.set_reduced_motion(!reduced_motion, tx);
                    })
                    .build(&card_kit)
                    .key("reduced-motion"),
            );

        let mut appearance_card = card_box()
            .child(theme_row.key("row-theme"))
            .child(Divider::horizontal().build(&card_kit).key("div-theme"))
            .child(size_row.key("row-text-size"))
            .child(Divider::horizontal().build(&card_kit).key("div-text-size"))
            .child(motion_row.key("row-motion"));
        if let Some(error) = self.appearance.error() {
            appearance_card = appearance_card.child(
                text(error)
                    .key("appearance-error")
                    .font(card_kit.ty.small)
                    .color(card_kit.c.danger.fg)
                    .wrap(),
            );
        }
        let appearance_section = col()
            .key("section-appearance")
            .w_full()
            .gap(6.)
            .child(section_heading("Appearance"))
            .child(appearance_card);

        // Section 2: Window rendering
        let mut modes = row().gap(6.).flex_wrap();
        for mode in RenderMode::ALL {
            modes = modes.child(
                Button::new(mode.label())
                    .control_size(ControlSize::Small)
                    .variant(if self.rendering.saved() == mode {
                        ButtonVariant::Submit
                    } else {
                        ButtonVariant::Neutral
                    })
                    .build(&card_kit)
                    .key(format!("render-{mode:?}"))
                    .on_press(move |s: &mut Self, _: &mut Tx| {
                        s.rendering.save(mode);
                    }),
            );
        }
        let mut rendering_card = card_box().child(
            row()
                .key("row-renderer")
                .w_full()
                .center_y()
                .gap(10.)
                .flex_wrap()
                .child(
                    text("Renderer *")
                        .font(card_kit.ty.ui)
                        .color(card_kit.c.text_strong)
                        .grow(1.)
                        .min_w(120.),
                )
                .child(modes),
        );
        if let Some(error) = self.rendering.error() {
            rendering_card = rendering_card.child(
                text(error)
                    .key("rendering-error")
                    .font(card_kit.ty.small)
                    .color(card_kit.c.danger.fg)
                    .wrap(),
            );
        }
        rendering_card = rendering_card.child(
            text("* Restart to apply changes.")
                .key("settings-restart-note")
                .font(card_kit.ty.small)
                .color(card_kit.c.text_muted)
                .wrap(),
        );
        let rendering_section = col()
            .key("section-rendering")
            .w_full()
            .gap(6.)
            .child(section_heading("Window rendering"))
            .child(rendering_card);

        // Section 3: Agents
        let mut agents_card = card_box();
        if let Some(err) = &self.agents_error {
            agents_card = agents_card.child(
                col()
                    .key("agents-error")
                    .w_full()
                    .padding(10.)
                    .gap(4.)
                    .fill(card_kit.c.danger.bg)
                    .border(1., card_kit.c.danger.border)
                    .radius(card_kit.radius.md)
                    .child(
                        text(err)
                            .font(card_kit.ty.small)
                            .color(card_kit.c.danger.fg)
                            .wrap(),
                    ),
            );
        }

        if self.agent_entries.is_empty() {
            agents_card = agents_card.child(
                text("No agents configured or found on PATH yet.")
                    .key("agents-empty")
                    .font(card_kit.ty.small)
                    .color(card_kit.c.text_muted)
                    .wrap(),
            );
        } else {
            let mut list = col().key("agents-list").w_full().gap(10.);
            for (index, entry) in self.agent_entries.iter().enumerate() {
                if index > 0 {
                    list = list.child(
                        Divider::horizontal()
                            .build(&card_kit)
                            .key(format!("agent-div-{index}")),
                    );
                }
                let probe_status = self.form.probe_status(
                    &ProbeTarget::Agent(entry.agent.name.clone()),
                    &entry.agent.program,
                    &entry.agent.args,
                );
                let is_testing = matches!(probe_status, Some(ProbeStatus::Running));
                let badge = match entry.source {
                    AgentSource::Configured => Badge::new("Custom")
                        .variant(BadgeVariant::Accent)
                        .build(&card_kit)
                        .key(format!("agent-source-{index}")),
                    AgentSource::Discovered => Badge::new("PATH")
                        .variant(BadgeVariant::Subtle)
                        .build(&card_kit)
                        .key(format!("agent-source-{index}")),
                };
                let mut actions = row()
                    .gap(4.)
                    .shrink_by(0.)
                    .child(
                        Button::new(if is_testing { "Testing…" } else { "Test" })
                            .control_size(ControlSize::Small)
                            .variant(ButtonVariant::Neutral)
                            .disabled(is_testing)
                            .build(&card_kit)
                            .key(format!("agent-test-{index}"))
                            .on_press(move |s: &mut App, _: &mut Tx| s.test_listed_agent(index)),
                    )
                    .child(
                        Button::new("Edit")
                            .control_size(ControlSize::Small)
                            .variant(ButtonVariant::Neutral)
                            .build(&card_kit)
                            .key(format!("agent-{index}"))
                            .on_press(move |s: &mut App, _: &mut Tx| s.edit_agent(index)),
                    );
                if entry.source == AgentSource::Configured {
                    actions = actions.child(
                        Button::new("Remove")
                            .control_size(ControlSize::Small)
                            .variant(ButtonVariant::Ghost)
                            .build(&card_kit)
                            .key(format!("agent-remove-{index}"))
                            .on_press(move |s: &mut App, _: &mut Tx| {
                                s.form.form_error = s.remove_agent(index).err();
                            }),
                    );
                }

                let mut entry_block = col()
                    .key(format!("agent-entry-{}", entry.agent.name))
                    .w_full()
                    .gap(6.)
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .gap(8.)
                            .flex_wrap()
                            .child(
                                col()
                                    .grow(1.)
                                    .min_w(160.)
                                    .gap(3.)
                                    .child(
                                        row()
                                            .center_y()
                                            .gap(6.)
                                            .flex_wrap()
                                            .child(
                                                text(&entry.agent.name)
                                                    .font(card_kit.ty.ui_medium)
                                                    .color(card_kit.c.text_strong),
                                            )
                                            .child(badge),
                                    )
                                    .child(
                                        text(format_command(&entry.agent))
                                            .font(card_kit.ty.mono)
                                            .color(card_kit.c.text_muted)
                                            .truncate(),
                                    ),
                            )
                            .child(actions),
                    );
                if let Some(status) = probe_status {
                    entry_block = entry_block.child(render_probe_status(
                        status,
                        &format!("agent-probe-{index}"),
                        &card_kit,
                        &recessed,
                    ));
                }
                list = list.child(entry_block);
            }
            agents_card = agents_card.child(list);
        }

        let form_title = if let Some(name) = &self.form.editing {
            format!("Edit {name}")
        } else if let Some(name) = &self.form.overriding {
            format!("Override {name} in agents.json")
        } else {
            "Add custom agent".into()
        };
        let field =
            |name: &str, key: &str, value: &TextEdit, edit: fn(&mut App) -> &mut TextEdit| {
                col()
                    .key(format!("field-{key}"))
                    .gap(5.)
                    .w_full()
                    .child(
                        text(name)
                            .font(card_kit.ty.small)
                            .color(card_kit.c.text_muted),
                    )
                    .child(
                        TextInput::new(value)
                            .label(name)
                            .width(None)
                            .on_edit(edit)
                            .build(&card_kit)
                            .key(key),
                    )
            };
        let form_status = self.form.form_status();
        let form_testing = matches!(form_status, Some(ProbeStatus::Running));
        let mut form_actions = row()
            .key("agent-form-actions")
            .gap(8.)
            .flex_wrap()
            .child(
                Button::new("Save agent")
                    .variant(ButtonVariant::Submit)
                    .build(&card_kit)
                    .key("save-agent")
                    .on_press(|s: &mut App, _: &mut Tx| {
                        s.form.form_error = s.save_agent().err();
                    }),
            )
            .child(
                Button::new(if form_testing {
                    "Testing…"
                } else {
                    "Test connection"
                })
                .variant(ButtonVariant::Neutral)
                .disabled(form_testing)
                .build(&card_kit)
                .key("test-form-agent")
                .on_press(|s: &mut App, _: &mut Tx| s.test_form_agent()),
            );
        if self.form.has_input() {
            form_actions = form_actions.child(
                Button::new("Clear")
                    .variant(ButtonVariant::Ghost)
                    .build(&card_kit)
                    .key("cancel-edit-agent")
                    .on_press(|s: &mut App, _: &mut Tx| s.form.clear()),
            );
        }

        agents_card = agents_card
            .child(
                Divider::horizontal()
                    .build(&card_kit)
                    .key("agents-form-div"),
            )
            .child(
                text(form_title)
                    .key("agent-form-title")
                    .font(card_kit.ty.ui_medium)
                    .color(card_kit.c.text_strong),
            )
            .child(field("Name", "agent-name", &self.form.name, |s| {
                &mut s.form.name
            }))
            .child(field("Executable", "program", &self.form.program, |s| {
                &mut s.form.program
            }))
            .child(field(
                "Arguments · JSON array, e.g. [\"acp\"]",
                "arguments",
                &self.form.args,
                |s| &mut s.form.args,
            ));
        if let Some(err) = &self.form.form_error {
            agents_card = agents_card.child(
                text(err)
                    .key("agent-form-error")
                    .font(card_kit.ty.small)
                    .color(card_kit.c.danger.fg)
                    .wrap(),
            );
        }
        agents_card = agents_card.child(form_actions);
        if let Some(status) = form_status {
            agents_card = agents_card.child(render_probe_status(
                status,
                "form-probe-status",
                &card_kit,
                &recessed,
            ));
        }

        let agents_section = col()
            .key("section-agents")
            .w_full()
            .gap(6.)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.)
                    .child(section_heading("Agents").grow(1.))
                    .child(text("agents.json").font(k.ty.mono).color(k.c.text_faint)),
            )
            .child(agents_card);

        let body = col()
            .key("settings-body")
            .w_full()
            .max_w(640.)
            .gap(14.)
            .padding(16.)
            .child(header.key("settings-header"))
            .child(appearance_section)
            .child(rendering_section)
            .child(agents_section);

        let scroller = col()
            .key("form")
            .w_full()
            .h_full()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .items_center()
            .child(body.shrink_by(0.));

        scroll_bar(
            k,
            "settings-scroll",
            "form",
            scroll_edges(style, scroller, 10.),
        )
    }
}

fn render_probe_status(status: &ProbeStatus, key: &str, card_kit: &Kit, recessed: &Kit) -> El {
    match status {
        ProbeStatus::Running => text("Testing ACP connection…")
            .key(key)
            .font(card_kit.ty.small)
            .color(card_kit.c.text_muted)
            .wrap(),
        ProbeStatus::Connected(info) => text(info.summary())
            .key(key)
            .font(card_kit.ty.small_medium)
            .color(card_kit.c.success.fg)
            .wrap(),
        ProbeStatus::Failed(err) => {
            let mut block = col().key(key).w_full().gap(6.).child(
                text(&err.message)
                    .font(card_kit.ty.small)
                    .color(card_kit.c.danger.fg)
                    .wrap(),
            );
            let snippet = tail_stderr(&err.stderr);
            if !snippet.is_empty() {
                block = block.child(
                    col()
                        .key(format!("{key}-stderr"))
                        .w_full()
                        .padding(8.)
                        .fill(recessed.c.page)
                        .border(1., card_kit.c.border_muted)
                        .radius(card_kit.radius.sm)
                        .child(
                            text(snippet)
                                .font(recessed.ty.mono)
                                .color(recessed.c.text_muted)
                                .wrap(),
                        ),
                );
            }
            block
        }
    }
}

#[test]
fn probes_follow_the_tested_command_and_cancel_on_edit_save_clear_and_remove() {
    use crate::{rendering::RenderPreference, storage::Store};
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    let agent = Agent {
        name: "Test".into(),
        program: "/bin/sleep".into(),
        args: vec!["30".into()],
    };
    store.save_agents(&[agent]).unwrap();
    let mut app = App::load(Ok(store), RenderPreference::default());
    app.test_listed_agent(0);
    let target = ProbeTarget::Agent("Test".into());
    assert!(
        app.form
            .probe_status(&target, "/bin/sleep", &["30".into()])
            .is_some()
    );
    assert!(
        app.form
            .probe_status(&target, "/bin/sleep", &["5".into()])
            .is_none()
    );
    app.edit_agent(0);
    assert!(app.form.active_probe.is_none());
    app.test_form_agent();
    assert!(app.form.form_status().is_some());
    app.form.program = TextEdit::new("/bin/true");
    assert!(app.form.form_status().is_none());
    app.form.clear();
    assert!(app.form.active_probe.is_none());
    app.edit_agent(0);
    app.test_listed_agent(0);
    app.save_agent().unwrap();
    assert!(app.form.active_probe.is_none());
    app.test_listed_agent(0);
    app.remove_agent(0).unwrap();
    assert!(app.form.active_probe.is_none());
    assert!(app.form.probe_results.is_empty());
}

#[test]
fn removing_an_agent_does_not_send_its_model_default_to_the_fallback() {
    use crate::{
        rendering::RenderPreference,
        storage::{Project, Store},
    };
    use std::{collections::BTreeMap, time::Instant};
    let dir = tempfile::tempdir().unwrap();
    let store = Store(dir.path().into());
    store
        .save_projects(&[Project {
            id: "p".into(),
            name: "Repo".into(),
            path: dir.path().into(),
            expanded: true,
            default_agent: Some("Old".into()),
            agent_defaults: BTreeMap::from([(
                "Old".into(),
                BTreeMap::from([("model".into(), "large".into())]),
            )]),
        }])
        .unwrap();
    let script = r#"
read _
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
read _
echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s","configOptions":[{"type":"select","id":"model","name":"Model","currentValue":"small","options":[{"name":"Small","value":"small"},{"name":"Large","value":"large"}]}]}}'
read -r line
printf '%s' "$line" > first-rpc
read _
"#;
    store
        .save_agents(&[
            Agent {
                name: "Old".into(),
                program: "/bin/false".into(),
                args: vec![],
            },
            Agent {
                name: "Fallback".into(),
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
            },
        ])
        .unwrap();
    let mut app = App::load(Ok(store), RenderPreference::default());
    app.remove_agent(0).unwrap();
    let session = &mut app.sessions[0].session;
    assert_eq!(session.history.agent, "Fallback");
    session
        .start_with_prompt(app.store.as_ref().unwrap(), &app.agents[0], "hello", || {})
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        session.poll();
        if let Ok(line) = std::fs::read_to_string(dir.path().join("first-rpc"))
            && !line.is_empty()
        {
            assert!(line.contains("session/prompt"), "{line}");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}
