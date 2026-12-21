mod composer;
mod dialogs;
mod permissions;
mod sidebar;

use super::{
    Action, App, MenuTarget, Page, Phase, ProjectAttention, Shell, SuggestList, Tx, icons,
    transcript::{Conversation, SessionStatus, permission_kind_label},
};
use crate::{
    acp::ConfigOption, composer_suggest::TriggerKind, session::PermissionOptionKind,
    storage::SavedConfig,
};
use rune::{Cx, El, Key, KeyEvent, Mods, ScrollSpec, col, el, icon, row, text};
use rune_adwaita::icons as adw_icons;
use rune_kit_core::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, KitCx, KitEnv, Loader,
    Markdown, MarkdownStyle, Placement, TextInput, scroll_bar,
};
use runestone::{
    composer::Composer,
    shell::{Desktop, Panes, Popup, scroll_edges},
    theme::WindowTheme,
    transcript::plain_text,
};

impl Desktop for App {
    fn shell(&self) -> &Shell {
        &self.shell
    }
    fn shell_mut(&mut self) -> &mut Shell {
        &mut self.shell
    }
    fn actions(&self) -> &[Action<Self>] {
        &self.actions
    }
    fn content(&self, cx: &mut Cx<Self>, style: &WindowTheme) -> Panes {
        let k = cx.kit();
        let panel = style.panel.kit(&KitEnv::of(cx));
        let mut main = col();
        if let Some(error) = &self.error {
            main = main.child(plain_text(error, &k).key("error").padding(14.));
        }
        let body = match self.page {
            Page::Session(id) => self.conversation(id, &k, style, &KitEnv::of(cx)),
            Page::Settings => {
                self.settings_view(&k, style, &KitEnv::of(cx), cx.is_reduced_motion())
            }
            Page::Empty => self.empty_state(&k),
        };
        Panes {
            sidebar: self.sidebar(&panel, style),
            main: main.child(body.grow(1.).min_h(0.)),
            header: None,
            tabs: None,
            secondary: None,
        }
    }

    fn popover(&self, id: &str, cx: &mut Cx<Self>) -> Popup {
        let k = cx.kit();
        match id {
            "project-menu" => self.project_menu_popover(&k),
            "session-menu" => self.session_menu_popover(&k),
            "composer-agent-menu" => self.composer_agent_popover(&k),
            "composer-config-menu" => self.composer_config_popover(&k),
            "composer-attach-menu" => self.composer_attach_popover(&k),
            "composer-suggest" => self.composer_suggest_popover(&k),
            _ => el().into(),
        }
    }

    fn dialog(&self, id: &str, cx: &mut Cx<Self>) -> El {
        let k = cx.kit();
        match id {
            "add-project" => self.add_project_dialog(&k),
            "rename-session" => self.rename_session_dialog(&k),
            "delete-session" => self.delete_session_dialog(&k),
            "remove-project" => self.remove_project_dialog(&k),
            _ => el(),
        }
    }
}

impl App {
    fn empty_state(&self, k: &Kit) -> El {
        let mut content = col()
            .key("empty-state")
            .max_w(440.)
            .gap(12.)
            .padding(28.)
            .child(
                text(if self.projects.is_empty() {
                    "Add a project to get started"
                } else {
                    "Select a session or start a new one"
                })
                .font(k.ty.ui_medium)
                .color(k.c.text_strong),
            )
            .child(plain_text(
                if self.projects.is_empty() {
                    "Register a local project folder in the sidebar to start coding agent sessions."
                } else {
                    "Choose a session from the sidebar, or click + next to a project to open a draft."
                },
                k,
            ))
            .child(
                row().gap(8.).flex_wrap().child(
                    Button::new("+ Add project")
                        .variant(ButtonVariant::Submit)
                        .build(k)
                        .key("empty-add-project")
                        .on_press(|s: &mut App, tx: &mut Tx| s.open_add_project_dialog(tx)),
                ),
            );
        if self.agent_entries.is_empty() {
            content = content
                .child(
                    text("No ACP agents found on PATH.")
                        .font(k.ty.small)
                        .color(k.c.text_muted),
                )
                .child(
                    Button::new("Configure agents in Settings")
                        .variant(ButtonVariant::Neutral)
                        .build(k)
                        .key("empty-settings")
                        .on_press(|s: &mut App, _: &mut Tx| s.show(Page::Settings)),
                );
        }
        col().w_full().h_full().center().child(content)
    }

    fn conversation(&self, conv_id: usize, k: &Kit, style: &WindowTheme, env: &KitEnv) -> El {
        let Some(c) = self.find_session(conv_id) else {
            return self.empty_state(k);
        };
        let session = &c.session;
        let h = &session.history;
        let agent_label = if h.agent.is_empty() {
            "No agent"
        } else {
            &h.agent
        };
        let header_subtitle = session_header_subtitle(session, agent_label);
        let mut header = row()
            .center_y()
            .gap(10.)
            .padding(14.)
            .child(
                col()
                    .grow(1.)
                    .min_w(0.)
                    .gap(3.)
                    .child(
                        text(&h.title)
                            .key("session-title-heading")
                            .font(k.ty.ui_medium)
                            .color(k.c.text_strong)
                            .truncate(),
                    )
                    .child(
                        text(header_subtitle)
                            .key("session-subtitle")
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .truncate(),
                    ),
            )
            .child(
                text(c.status())
                    .font(k.ty.small)
                    .color(k.c.std_text)
                    .key("phase"),
            );
        if matches!(session.phase, Phase::Saved | Phase::Disconnected { .. }) {
            header = header.child(
                Button::new(if h.remote.is_some() {
                    "Resume"
                } else {
                    "Connect"
                })
                .build(k)
                .key("resume")
                .on_press(move |s: &mut App, _: &mut Tx| s.connect(conv_id)),
            );
        } else if session.is_live() {
            header = header.child(
                Button::new("Disconnect")
                    .variant(ButtonVariant::Neutral)
                    .help("Stop the running agent process")
                    .build(k)
                    .key("disconnect")
                    .on_press(move |s: &mut App, _: &mut Tx| s.disconnect(conv_id)),
            );
        }
        header = header
            .child(
                IconButton::new(&icons::PENCIL)
                    .control_size(ControlSize::Small)
                    .variant(IconButtonVariant::Ghost)
                    .label("Rename session")
                    .build(k)
                    .key("rename-session")
                    .help("Rename session")
                    .on_press(move |s: &mut App, tx: &mut Tx| s.open_rename_dialog(conv_id, tx)),
            )
            .child(
                IconButton::new(&icons::TRASH)
                    .control_size(ControlSize::Small)
                    .variant(IconButtonVariant::Ghost)
                    .label("Delete session")
                    .build(k)
                    .key("delete-session")
                    .help("Delete session")
                    .on_press(move |s: &mut App, tx: &mut Tx| s.open_delete_dialog(conv_id, tx)),
            );

        let mut body = col().child(header.shrink_by(0.));
        if let Some(error) = &session.save_error {
            body = body.child(plain_text(error, k).padding(12.));
        }
        if let Phase::Disconnected { error, stderr } = &session.phase {
            body = body.child(self.diagnostic_card(conv_id, c, error, stderr, style, env));
        }

        if session.phase == Phase::Draft && c.rows.is_empty() {
            let project_name = self
                .project_for_cwd(&c.normalized_cwd)
                .map(|p| p.name.as_str())
                .unwrap_or("Project");
            let mut draft_panel = col()
                .key("draft-intro")
                .max_w(620.)
                .gap(12.)
                .padding(24.)
                .child(
                    text(project_name)
                        .font(k.ty.ui_medium)
                        .color(k.c.text_strong),
                )
                .child(
                    text(h.cwd.display().to_string())
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap_anywhere(),
                );
            if self.agent_entries.is_empty() {
                draft_panel = draft_panel
                    .child(plain_text(
                        "No ACP agents configured. Add an agent in Settings before sending a prompt.",
                        k,
                    ))
                    .child(
                        Button::new("Open Settings")
                            .variant(ButtonVariant::Submit)
                            .build(k)
                            .key("draft-open-settings")
                            .on_press(|s: &mut App, _: &mut Tx| s.show(Page::Settings)),
                    );
            } else {
                let mut agent_buttons = row().gap(6.).flex_wrap();
                for (i, agent) in self
                    .agent_entries
                    .iter()
                    .map(|entry| &entry.agent)
                    .enumerate()
                {
                    let selected_agent = h.agent == agent.name;
                    let name = agent.name.clone();
                    agent_buttons = agent_buttons.child(
                        Button::new(&agent.name)
                            .control_size(ControlSize::Small)
                            .variant(if selected_agent {
                                ButtonVariant::Submit
                            } else {
                                ButtonVariant::Neutral
                            })
                            .build(k)
                            .key(format!("draft-agent-{i}"))
                            .on_press(move |s: &mut App, _: &mut Tx| {
                                s.set_draft_agent(conv_id, name.clone())
                            }),
                    );
                }
                draft_panel = draft_panel
                    .child(
                        col()
                            .gap(6.)
                            .child(text("Agent").font(k.ty.small).color(k.c.text_muted))
                            .child(agent_buttons),
                    )
                    .child(
                        text("Send your first message below to start the session.")
                            .font(k.ty.small)
                            .color(k.c.text_muted),
                    );
            }
            body = body.child(
                col()
                    .key("reading")
                    .grow(1.)
                    .min_h(0.)
                    .center()
                    .child(draft_panel),
            );
        } else {
            let messages = c.transcript.view(
                self,
                |s| match s.page {
                    Page::Session(id) => s.find_session(id).map_or(&[], |c| c.rows.as_slice()),
                    _ => &[],
                },
                None,
                style,
                env,
                |source, k| {
                    Markdown::new(source)
                        .selectable(true)
                        .tasks_read_only()
                        .wrap_code(true)
                        .render(&MarkdownStyle::from_kit(k))
                        .key("prose")
                        .w_full()
                        .clip_soft(0.)
                },
                |s, id, open| {
                    if let Some(c) = s.current_mut() {
                        c.toggle(id, open);
                    }
                },
            );
            body = body.child(messages.key("reading"));
        }

        if let Some(request) = session.requests.front() {
            body = body.child(self.approval_card(conv_id, c, request, style, env));
        }

        let can_send =
            session.can_prompt() || (session.phase == Phase::Draft && self.has_agent(&h.agent));
        let action = match session.phase {
            Phase::Running => Button::new("Stop").build(k).key("cancel").on_press(
                move |s: &mut Self, _: &mut Tx| {
                    if let Some(conv) = s.find_session_mut(conv_id) {
                        s.error = conv.session.cancel().err();
                    }
                },
            ),
            _ => Button::new("Send")
                .variant(ButtonVariant::Submit)
                .disabled(!can_send)
                .build(k)
                .key("send")
                .on_press(Self::submit),
        };
        let footer = self.composer_footer(conv_id, c, action, k);
        let attachments_bar = self.composer_attachments_bar(conv_id, c, k);
        let composer = Composer {
            key: "draft",
            placeholder: if session.phase == Phase::Draft {
                "Ask the agent to work on this project… (@ files, / commands)"
            } else {
                "Message the agent… (@ files, / commands)"
            },
            draft: |s: &mut Self| &mut s.current_mut().expect("active conversation").draft,
            submit: Self::submit,
            top: attachments_bar,
            actions: Some(footer),
            suggest: None,
        }
        .build_with(&c.draft, k, |area| {
            area.on_change(|s: &mut Self, tx: &mut Tx| s.sync_composer_suggest(tx))
                .on_input_selection(|s: &mut Self, tx: &mut Tx| s.sync_composer_suggest(tx))
                .on_key_preview(|s: &mut Self, ev, tx| s.handle_composer_key_preview(ev, tx))
                .on_input_paste(|s: &mut Self, content, tx| s.handle_composer_paste(content, tx))
        });
        body.child(
            col()
                .key("composer")
                .items_center()
                .shrink_by(0.)
                .child(composer.w_full().max_w(838.).padding(14.)),
        )
    }

    fn diagnostic_card(
        &self,
        conv_id: usize,
        c: &Conversation,
        error: &str,
        stderr: &str,
        style: &WindowTheme,
        env: &KitEnv,
    ) -> El {
        let card_kit = style.card.kit(env);
        let recessed = style.recessed.kit(env);
        let retry_label = if c.session.history.remote.is_some() {
            "Reconnect"
        } else {
            "Retry"
        };

        let mut card = col()
            .key("disconnected")
            .w_full()
            .max_w(838.)
            .padding(14.)
            .gap(10.)
            .fill(card_kit.c.page)
            .border(1., card_kit.c.danger.border)
            .radius(12.)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.)
                    .child(
                        icon(card_kit.glyph.circle_x, 18.)
                            .color(card_kit.c.danger.fg)
                            .a11y_hidden(),
                    )
                    .child(
                        text("Agent disconnected")
                            .font(card_kit.ty.ui_medium)
                            .color(card_kit.c.danger.fg)
                            .grow(1.)
                            .min_w(0.)
                            .truncate(),
                    )
                    .child(
                        Button::new(retry_label)
                            .control_size(ControlSize::Small)
                            .variant(ButtonVariant::Submit)
                            .build(&card_kit)
                            .key("diagnostic-retry")
                            .on_press(move |s: &mut App, _: &mut Tx| s.connect(conv_id)),
                    ),
            )
            .child(plain_text(error, &card_kit).key("diagnostic-error"));

        if !stderr.trim().is_empty() {
            let line_count = stderr.lines().count();
            let noun = if line_count == 1 { "line" } else { "lines" };
            let toggle_title = format!("Agent stderr ({line_count} {noun})");
            let expanded = c.stderr_expanded;
            let chevron = if expanded {
                card_kit.glyph.chevron_down
            } else {
                card_kit.glyph.caret_right
            };
            let small_font = card_kit.ty.small_medium;
            let muted = card_kit.c.text_muted;
            let icon_muted = card_kit.c.icon_muted;
            let toggle_text = toggle_title.clone();

            card = card.child(
                Button::new(&toggle_title)
                    .control_size(ControlSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .label_with(move |_, _| {
                        row()
                            .center_y()
                            .gap(6.)
                            .child(icon(chevron, 14.).color(icon_muted).a11y_hidden())
                            .child(text(toggle_text).font(small_font).color(muted))
                    })
                    .build(&card_kit)
                    .key("stderr-toggle")
                    .expanded(expanded)
                    .on_press(move |s: &mut App, _: &mut Tx| {
                        if let Some(conv) = s.find_session_mut(conv_id) {
                            conv.toggle_stderr();
                        }
                    }),
            );

            if expanded && let Some(log) = c.stderr_log() {
                let pane = log.pane_capped::<Self>(
                    "stderr-log",
                    recessed.ty.small.mono(),
                    recessed.c.std_text,
                    180.,
                );
                card = card.child(
                    col()
                        .w_full()
                        .py(8.)
                        .fill(recessed.c.page)
                        .clip_rounded(8.)
                        .child(
                            scroll_bar(&recessed, "stderr-log-area", "stderr-log", pane).w_full(),
                        ),
                );
            }
        }

        col()
            .w_full()
            .items_center()
            .shrink_by(0.)
            .px(14.)
            .pb(6.)
            .child(card)
    }
}

fn session_header_subtitle(session: &crate::session::Session, agent_label: &str) -> String {
    let h = &session.history;
    let live_label = |category: &str| {
        session
            .config_options()
            .iter()
            .find(|opt| opt.effective_category() == Some(category))
            .map(ConfigOption::current_label)
            .filter(|s| !s.is_empty())
    };
    let model = live_label("model").or_else(|| h.config_display("model"));
    let mode = live_label("mode").or_else(|| h.config_display("mode"));

    let mut parts = vec![agent_label.to_owned()];
    if let Some(model) = model {
        parts.push(model.to_owned());
    }
    if let Some(mode) = mode {
        parts.push(mode.to_owned());
    }
    parts.push(h.cwd.display().to_string());
    parts.join(" · ")
}
