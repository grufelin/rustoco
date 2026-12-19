use super::{Agent, App, Phase, TextEdit, Tx};
use crate::rendering::RenderMode;
use rune::{El, ScrollSpec, col, row, text};
use rune_kit_core::{Button, ButtonVariant, Kit, TextInput};
use runestone::transcript::plain_text;

pub(super) struct Form {
    name: TextEdit,
    program: TextEdit,
    args: TextEdit,
}

impl Form {
    pub fn new() -> Self {
        Self {
            name: TextEdit::default(),
            program: TextEdit::default(),
            args: TextEdit::default(),
        }
    }
}

impl App {
    fn save_agent(&mut self) -> Result<(), String> {
        let store = self.store.as_ref().ok_or("No writable config directory")?;
        let name = self.form.name.text.trim();
        let program = self.form.program.text.trim();
        let args = match self.form.args.text.trim() {
            "" => vec![],
            args => serde_json::from_str::<Vec<String>>(args)
                .map_err(|e| format!("Arguments need a JSON array of strings: {e}"))?,
        };
        let agent = Agent {
            name: name.into(),
            program: program.into(),
            args,
        };
        agent.validate().map_err(|e| e.to_string())?;
        let mut agents = self.agents.clone();
        let index = agents
            .iter()
            .position(|a| a.name == name)
            .unwrap_or(agents.len());
        if index == agents.len() {
            agents.push(agent);
        } else {
            agents[index] = agent;
        }
        // Never replace a malformed configuration with the form's contents.
        store
            .agents()
            .map_err(|e| format!("Check agents.json: {e}"))?;
        store.save_agents(&agents).map_err(|e| e.to_string())?;
        let saved_name = agents[index].name.clone();
        self.agents = agents;
        // Fill in empty agent selection on any existing draft sessions.
        for conv in &mut self.sessions {
            if conv.session.phase == Phase::Draft && conv.session.history.agent.is_empty() {
                conv.session.history.agent = saved_name.clone();
            }
        }
        self.shell.overlays.toast = Some(format!("Saved agent {saved_name}"));
        Ok(())
    }

    pub(super) fn settings_view(&self, k: &Kit) -> El {
        let mut body = col()
            .w_full()
            .max_w(620.)
            .gap(12.)
            .padding(24.)
            .child(text("Settings").font(k.ty.ui_medium).color(k.c.text_strong));
        let field =
            |name: &str, key: &str, value: &TextEdit, edit: fn(&mut App) -> &mut TextEdit| {
                col()
                    .gap(6.)
                    .w_full()
                    .child(text(name).font(k.ty.small).color(k.c.text_muted))
                    .child(
                        TextInput::new(value)
                            .label(name)
                            .width(None)
                            .on_edit(edit)
                            .build(k)
                            .key(key),
                    )
            };
        let mut modes = row().gap(6.).flex_wrap();
        for mode in RenderMode::ALL {
            modes = modes.child(
                Button::new(mode.label())
                    .variant(if self.rendering.saved() == mode {
                        ButtonVariant::Submit
                    } else {
                        ButtonVariant::Neutral
                    })
                    .build(k)
                    .key(format!("render-{mode:?}"))
                    .on_press(move |s: &mut Self, _: &mut Tx| {
                        s.rendering.save(mode);
                        s.error = s.rendering.error().map(str::to_owned);
                    }),
            );
        }
        let mut agents = row().flex_wrap().gap(6.);
        for (index, agent) in self.agents.iter().enumerate() {
            agents = agents.child(
                Button::new(&agent.name)
                    .variant(ButtonVariant::Neutral)
                    .build(k)
                    .key(format!("agent-{index}"))
                    .on_press(move |s: &mut Self, _: &mut Tx| {
                        let a = &s.agents[index];
                        s.form.name = TextEdit::new(&a.name);
                        s.form.program = TextEdit::new(&a.program);
                        s.form.args = TextEdit::new(&serde_json::to_string(&a.args).unwrap());
                    }),
            );
        }
        body = body
            .child(plain_text("Window rendering · applies on restart", k))
            .child(modes)
            .child(plain_text(
                "Add an agent or select one to edit its command.",
                k,
            ))
            .child(agents)
            .child(field("Agent name", "agent-name", &self.form.name, |s| {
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
            ))
            .child(
                Button::new("Save agent")
                    .variant(ButtonVariant::Submit)
                    .build(k)
                    .key("save-agent")
                    .on_press(|s: &mut App, _: &mut Tx| s.error = s.save_agent().err()),
            );
        col()
            .key("form")
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .items_center()
            .child(body.shrink_by(0.))
    }
}
