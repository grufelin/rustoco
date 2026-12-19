use super::{Agent, App, Page, TextEdit, Tx};
use crate::rendering::RenderMode;
use rune::{El, ScrollSpec, col, row, text};
use rune_kit_core::{Button, ButtonVariant, Kit, TextInput};
use runestone::transcript::plain_text;

pub(super) struct Form {
    pub agent: usize,
    pub title: TextEdit,
    pub cwd: TextEdit,
    name: TextEdit,
    program: TextEdit,
    args: TextEdit,
}

impl Form {
    pub fn new() -> Self {
        Self {
            agent: 0,
            title: TextEdit::default(),
            cwd: TextEdit::new(
                std::env::current_dir()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .as_ref(),
            ),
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
            agents.push(agent)
        } else {
            agents[index] = agent
        }
        // Never replace a malformed configuration with the form's contents.
        store
            .agents()
            .map_err(|e| format!("Check agents.json: {e}"))?;
        store.save_agents(&agents).map_err(|e| e.to_string())?;
        self.agents = agents;
        self.form.agent = index;
        self.show(Page::New);
        Ok(())
    }

    pub(super) fn form(&self, k: &Kit) -> El {
        let settings = self.page == Page::Settings;
        let mut body = col().w_full().max_w(620.).gap(12.).padding(24.).child(
            text(if settings { "Settings" } else { "New session" })
                .font(k.ty.ui_medium)
                .color(k.c.text_strong),
        );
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
        let mut agents = row().flex_wrap().gap(6.);
        for (index, agent) in self.agents.iter().enumerate() {
            agents = agents.child(
                Button::new(&agent.name)
                    .variant(if !settings && self.form.agent == index {
                        ButtonVariant::Submit
                    } else {
                        ButtonVariant::Neutral
                    })
                    .build(k)
                    .key(format!("agent-{index}"))
                    .on_press(move |s: &mut Self, _: &mut Tx| {
                        if settings {
                            let a = &s.agents[index];
                            s.form.name = TextEdit::new(&a.name);
                            s.form.program = TextEdit::new(&a.program);
                            s.form.args = TextEdit::new(&serde_json::to_string(&a.args).unwrap());
                        } else {
                            s.form.agent = index
                        }
                    }),
            );
        }
        if settings {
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
        } else {
            body = body.child(plain_text("Agent", k)).child(agents);
            if self.agents.is_empty() {
                body = body
                    .child(plain_text("No ACP agents found on PATH.", k))
                    .child(
                        Button::new("Set up an agent")
                            .build(k)
                            .key("add-agent")
                            .on_press(|s: &mut App, _: &mut Tx| s.show(Page::Settings)),
                    );
            }
            body = body
                .child(field("Working directory", "cwd", &self.form.cwd, |s| {
                    &mut s.form.cwd
                }))
                .child(field(
                    "Session name (optional)",
                    "session-title",
                    &self.form.title,
                    |s| &mut s.form.title,
                ))
                .child(
                    Button::new("Start session")
                        .variant(ButtonVariant::Submit)
                        .disabled(self.agents.is_empty())
                        .build(k)
                        .key("start-session")
                        .on_press(|s: &mut App, tx: &mut Tx| {
                            if let Err(error) = s.begin(tx) {
                                s.error = Some(error)
                            }
                        }),
                );
        }
        col()
            .key("form")
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .items_center()
            .child(body.shrink_by(0.))
    }
}
