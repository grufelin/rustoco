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
    fn sidebar(&self, k: &Kit, style: &WindowTheme) -> El {
        let orphans = self.orphan_sessions();
        let mut list = col().key("sessions").gap(6.).scroll(ScrollSpec {
            stick_bottom: false,
        });

        if self.projects.is_empty() && orphans.is_empty() {
            list = list.child(
                col()
                    .key("sidebar-empty")
                    .padding(10.)
                    .gap(8.)
                    .child(
                        text("No projects yet")
                            .font(k.ty.ui_medium)
                            .color(k.c.text_strong),
                    )
                    .child(
                        text("Add a project folder to start a session.")
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .wrap(),
                    ),
            );
        }

        for project in &self.projects {
            let project_id = project.id.clone();
            let toggle_id = project_id.clone();
            let add_id = project_id.clone();
            let menu_id = project_id.clone();
            let children = self.sessions_for_project(project);
            let attention = Self::attention_for(&children);
            let name = project.name.clone();
            let expanded = project.expanded;
            let path_help = project.path.display().to_string();
            let reduced = style.reduced_motion();
            let attention_key = format!("project-attention-{}", project.id);

            let chevron = if expanded {
                &adw_icons::CHEVRON_DOWN
            } else {
                &adw_icons::RIGHT
            };
            let icon_muted = k.c.icon_muted;
            let title_font = k.ty.ui_medium;
            let title_color = k.c.text_strong;
            let collapsed_badge = if !expanded {
                attention.map(|att| attention_dot(att, k, reduced, &attention_key))
            } else {
                None
            };

            let header_toggle = Button::new(&name)
                .help(&path_help)
                .variant(ButtonVariant::Ghost)
                .label_with(move |_, _| {
                    let mut r = row()
                        .w_full()
                        .center_y()
                        .gap(6.)
                        .child(icon(chevron, 13.).color(icon_muted).a11y_hidden())
                        .child(
                            text(name)
                                .font(title_font)
                                .color(title_color)
                                .grow(1.)
                                .min_w(0.)
                                .truncate(),
                        );
                    if let Some(badge) = collapsed_badge {
                        r = r.child(badge);
                    }
                    r
                })
                .build(k)
                .key(format!("project-{project_id}"))
                .expanded(expanded)
                .grow(1.)
                .min_w(0.)
                .h(30.)
                .on_press(move |s: &mut App, _: &mut Tx| s.toggle_project(&toggle_id));

            let add_btn = IconButton::new(&adw_icons::PLUS)
                .control_size(ControlSize::Small)
                .variant(IconButtonVariant::Ghost)
                .label(format!("New session in {}", project.name))
                .build(k)
                .key(format!("project-new-{project_id}"))
                .help(format!("New session in {}", project.name))
                .on_press(move |s: &mut App, tx: &mut Tx| s.new_draft_in_project(&add_id, tx));

            let menu_btn = IconButton::new(&adw_icons::DOTS)
                .control_size(ControlSize::Small)
                .variant(IconButtonVariant::Ghost)
                .label(format!("Project actions for {}", project.name))
                .build(k)
                .key(format!("project-menu-{project_id}"))
                .keeps_text_selection()
                .preserve_focus_on_press(true)
                .help("Project actions")
                .on_press(move |s: &mut App, tx: &mut Tx| s.open_project_menu(menu_id.clone(), tx));

            let mut group = col().gap(2.).shrink_by(0.).child(
                row()
                    .w_full()
                    .center_y()
                    .gap(2.)
                    .child(header_toggle)
                    .child(add_btn)
                    .child(menu_btn),
            );

            if expanded {
                let mut nested = col()
                    .ml(10.)
                    .pl(8.)
                    .gap(2.)
                    .border_sides([0., 0., 0., 1.], k.c.border_muted);
                if children.is_empty() {
                    nested = nested.child(
                        text("No sessions yet")
                            .font(k.ty.small)
                            .color(k.c.text_faint)
                            .px(8.)
                            .py(4.),
                    );
                } else {
                    for conv in children {
                        nested = nested.child(self.session_row(conv, k, style));
                    }
                }
                group = group.child(nested);
            }
            list = list.child(group);
        }

        if !orphans.is_empty() {
            let expanded = self.orphans_expanded;
            let attention = Self::attention_for(&orphans);
            let chevron = if expanded {
                &adw_icons::CHEVRON_DOWN
            } else {
                &adw_icons::RIGHT
            };
            let icon_muted = k.c.icon_muted;
            let title_font = k.ty.ui_medium;
            let title_color = k.c.text_muted;
            let collapsed_badge = if !expanded {
                attention
                    .map(|att| attention_dot(att, k, style.reduced_motion(), "orphans-attention"))
            } else {
                None
            };

            let header_toggle = Button::new("Other sessions")
                .help("Saved sessions whose folder is not in your project list")
                .variant(ButtonVariant::Ghost)
                .label_with(move |_, _| {
                    let mut r = row()
                        .w_full()
                        .center_y()
                        .gap(6.)
                        .child(icon(chevron, 13.).color(icon_muted).a11y_hidden())
                        .child(
                            text("Other sessions")
                                .font(title_font)
                                .color(title_color)
                                .grow(1.)
                                .min_w(0.)
                                .truncate(),
                        );
                    if let Some(badge) = collapsed_badge {
                        r = r.child(badge);
                    }
                    r
                })
                .build(k)
                .key("project-orphans")
                .expanded(expanded)
                .w_full()
                .h(30.)
                .on_press(|s: &mut App, _: &mut Tx| s.orphans_expanded = !s.orphans_expanded);

            let mut group = col().gap(2.).shrink_by(0.).child(header_toggle);
            if expanded {
                let mut nested = col()
                    .ml(10.)
                    .pl(8.)
                    .gap(2.)
                    .border_sides([0., 0., 0., 1.], k.c.border_muted);
                for conv in orphans {
                    nested = nested.child(self.session_row(conv, k, style));
                }
                group = group.child(nested);
            }
            list = list.child(group);
        }

        let header = row()
            .w_full()
            .center_y()
            .gap(6.)
            .px(4.)
            .child(
                text("Projects")
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted)
                    .grow(1.)
                    .min_w(0.)
                    .truncate(),
            )
            .child(
                Button::new("+ Add project")
                    .control_size(ControlSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .help("Add a project folder (Ctrl+O)")
                    .build(k)
                    .key("add-project")
                    .on_press(|s: &mut App, tx: &mut Tx| s.open_add_project_dialog(tx)),
            );

        let settings_selected = self.page == Page::Settings;
        let settings_font = k.ty.ui;
        let settings_btn = Button::new("Settings")
            .variant(if settings_selected {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Ghost
            })
            .label_with(move |_, ink| {
                row()
                    .w_full()
                    .center_y()
                    .gap(9.)
                    .child(icon(&icons::SETTINGS, 16.).color(ink))
                    .child(text("Settings").font(settings_font).color(ink).truncate())
            })
            .build(k)
            .w_full()
            .h((settings_font.size + 14.).max(32.))
            .key("settings")
            .on_press(|s: &mut App, tx: &mut Tx| s.toggle_settings(tx));

        col()
            .key("sidebar-scope")
            .role("navigation")
            .label("Projects")
            .focusable(true)
            .tab_index(-1)
            .landmark_entry()
            .no_focus_ring()
            .on_key(|s: &mut App, ev: &KeyEvent, tx: &mut Tx| {
                if s.shell.overlays.active().is_some() || ev.mods != Mods::default() {
                    return false;
                }
                match ev.key {
                    Key::Up => s.step_sidebar_session(-1, tx),
                    Key::Down => s.step_sidebar_session(1, tx),
                    _ => false,
                }
            })
            .fill(k.c.page)
            .padding(10.)
            .gap(8.)
            .child(header.shrink_by(0.))
            .child(
                scroll_bar(
                    k,
                    "session-scroll",
                    "sessions",
                    scroll_edges(style, list.h_full(), 10.),
                )
                .grow(1.)
                .min_h(0.),
            )
            .child(
                col()
                    .pt(8.)
                    .shrink_by(0.)
                    .border_sides([1., 0., 0., 0.], k.c.border_base)
                    .child(settings_btn),
            )
    }

    fn session_row(&self, c: &Conversation, k: &Kit, style: &WindowTheme) -> El {
        let conv_id = c.id;
        let selected = self.page == Page::Session(conv_id);
        let title = c.session.history.title.clone();
        let agent = if c.session.history.agent.is_empty() {
            "No agent".to_owned()
        } else {
            c.session.history.agent.clone()
        };
        let status_kind = c.status_kind();
        let status_label = c.sidebar_status();
        let subtitle = match status_kind {
            SessionStatus::Saved => agent.clone(),
            _ => format!("{agent} · {status_label}"),
        };
        let tooltip = format!("{title} · {agent} · {status_label}");

        let emphasized = selected
            || c.unread
            || matches!(
                status_kind,
                SessionStatus::NeedsPermission
                    | SessionStatus::Running
                    | SessionStatus::Disconnected
            );
        let title_font = if emphasized { k.ty.ui_medium } else { k.ty.ui };
        let small_font = k.ty.small;
        let strong = k.c.text_strong;
        let subtitle_color = match status_kind {
            SessionStatus::NeedsPermission => k.c.warning.fg,
            SessionStatus::Disconnected | SessionStatus::Error => k.c.danger.fg,
            SessionStatus::Running | SessionStatus::Unread => k.c.text_accent,
            _ => k.c.text_muted,
        };
        let indicator = session_indicator(status_kind, k, style.reduced_motion());
        let menu_label = format!("Actions for {title}");

        let select_btn = Button::new(&title)
            .help(&tooltip)
            .variant(if selected {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Ghost
            })
            .label_with(move |_, ink| {
                row()
                    .w_full()
                    .center_y()
                    .gap(8.)
                    .child(row().w(14.).h(14.).center().shrink_by(0.).child(indicator))
                    .child(
                        col()
                            .grow(1.)
                            .min_w(0.)
                            .gap(1.)
                            .child(
                                text(title)
                                    .font(title_font)
                                    .color(if emphasized { strong } else { ink })
                                    .w_full()
                                    .truncate(),
                            )
                            .child(
                                text(subtitle)
                                    .font(small_font)
                                    .color(subtitle_color)
                                    .w_full()
                                    .truncate(),
                            ),
                    )
            })
            .build(k)
            .key(format!("session-{conv_id}"))
            .grow(1.)
            .min_w(0.)
            .h(46.)
            .on_press(move |s: &mut App, tx: &mut Tx| s.select(conv_id, tx));

        let menu_btn = IconButton::new(&adw_icons::DOTS)
            .control_size(ControlSize::Small)
            .variant(IconButtonVariant::Ghost)
            .label(menu_label)
            .build(k)
            .key(format!("session-menu-{conv_id}"))
            .keeps_text_selection()
            .preserve_focus_on_press(true)
            .help("Session actions")
            .on_press(move |s: &mut App, tx: &mut Tx| s.open_session_menu(conv_id, tx));

        row()
            .w_full()
            .center_y()
            .gap(2.)
            .shrink_by(0.)
            .child(select_btn)
            .child(menu_btn)
    }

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
        if self.agents.is_empty() {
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
            if self.agents.is_empty() {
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
                for (i, agent) in self.agents.iter().enumerate() {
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

        let can_send = (session.phase == Phase::Ready && !session.is_switching_config())
            || (session.phase == Phase::Draft && self.has_agent(&h.agent));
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

    fn composer_attachments_bar(&self, conv_id: usize, c: &Conversation, k: &Kit) -> Option<El> {
        if c.attachments.is_empty() {
            return None;
        }
        let image_unsupported = c.session.is_live() && !c.session.prompt_capabilities().image;
        let mut bar = row().key("composer-attachments").gap(6.).flex_wrap();
        for (idx, att) in c.attachments.iter().enumerate() {
            let warn = att.is_image() && image_unsupported;
            let kind_icon = if att.is_image() {
                &icons::IMAGE
            } else {
                &icons::FILE
            };
            let help = if warn {
                format!(
                    "{} — current agent does not advertise image prompt support",
                    att.help_text()
                )
            } else {
                att.help_text()
            };
            let remove_label = format!("Remove {}", att.display_name());
            let mut chip = row()
                .key(format!("attachment-chip-{idx}"))
                .center_y()
                .gap(6.)
                .pl(8.)
                .pr(4.)
                .py(3.)
                .fill(if warn { k.c.warning.bg } else { k.c.bg_base })
                .border(
                    1.,
                    if warn {
                        k.c.warning.border
                    } else {
                        k.c.border_muted
                    },
                )
                .radius(8.)
                .help(&help)
                .child(
                    icon(kind_icon, 13.)
                        .color(if warn { k.c.warning.fg } else { k.c.icon_muted })
                        .shrink_by(0.)
                        .a11y_hidden(),
                )
                .child(
                    text(att.display_name())
                        .font(k.ty.small_medium)
                        .color(if warn {
                            k.c.warning.fg
                        } else {
                            k.c.text_strong
                        })
                        .max_w(180.)
                        .truncate(),
                );
            if let Some(detail) = att.detail_label() {
                chip = chip.child(
                    text(detail)
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .shrink_by(0.),
                );
            }
            chip = chip.child(
                IconButton::new(&adw_icons::CLOSE)
                    .control_size(ControlSize::Small)
                    .variant(IconButtonVariant::Ghost)
                    .label(remove_label)
                    .build(k)
                    .key(format!("attachment-remove-{idx}"))
                    .help("Remove attachment")
                    .on_press(move |s: &mut App, _: &mut Tx| s.remove_attachment(conv_id, idx)),
            );
            bar = bar.child(chip);
        }
        Some(bar)
    }

    fn composer_footer(&self, conv_id: usize, c: &Conversation, action: El, k: &Kit) -> El {
        let session = &c.session;
        let h = &session.history;
        let agent_label = if h.agent.is_empty() {
            "No agent"
        } else {
            &h.agent
        };

        let mut controls = row().center_y().gap(6.).flex_wrap();
        let attach_disabled = matches!(session.phase, Phase::Running | Phase::Stopping);
        let mut attach_btn = IconButton::new(&icons::PAPERCLIP)
            .control_size(ControlSize::Small)
            .variant(IconButtonVariant::Ghost)
            .disabled(attach_disabled)
            .label("Attach files")
            .build(k)
            .key("composer-attach")
            .keeps_text_selection()
            .preserve_focus_on_press(true)
            .help("Attach files or images");
        if !attach_disabled {
            attach_btn = attach_btn.on_press(move |s: &mut App, tx: &mut Tx| {
                s.open_attach_menu(conv_id, tx);
            });
        }
        controls = controls.child(attach_btn);
        if session.phase == Phase::Draft {
            let label = agent_label.to_owned();
            let font = k.ty.small_medium;
            let chevron_color = k.c.icon_muted;
            let disabled = self.agents.is_empty();
            let help = if disabled {
                "Add an agent in Settings"
            } else {
                "Select agent for this session"
            };
            let mut btn = Button::new(agent_label)
                .control_size(ControlSize::Small)
                .variant(ButtonVariant::Neutral)
                .disabled(disabled)
                .help(help)
                .label_with(move |_, ink| {
                    row()
                        .center_y()
                        .gap(5.)
                        .child(text(label).font(font).color(ink).max_w(150.).truncate())
                        .child(
                            icon(&adw_icons::CHEVRON_DOWN, 12.)
                                .color(chevron_color)
                                .a11y_hidden(),
                        )
                })
                .build(k)
                .key("composer-agent")
                .keeps_text_selection()
                .preserve_focus_on_press(true);
            if !disabled {
                btn = btn.on_press(move |s: &mut App, tx: &mut Tx| {
                    s.open_composer_agent_menu(conv_id, tx);
                });
            }
            controls = controls.child(btn);
        } else {
            controls = controls.child(
                text(agent_label)
                    .key("composer-agent-readonly")
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted)
                    .px(4.)
                    .max_w(130.)
                    .truncate(),
            );
        }

        if session.is_live() {
            let switching = session.is_switching_config();
            let switching_id = session.switching_config_id();
            let ready = session.phase == Phase::Ready;
            for opt in ordered_config_options(session.config_options()) {
                if opt.choices.is_empty() && opt.current_value.is_empty() {
                    continue;
                }
                let opt_id = opt.id.clone();
                let category = opt.effective_category();
                let is_switching_this = switching_id == Some(opt.id.as_str());
                let interactive = opt.choices.len() > 1;
                let disabled = !ready || switching || !interactive;
                let current_label = opt.current_label();
                let raw_text = match category {
                    Some("model" | "mode" | "thought_level") => current_label.to_owned(),
                    _ => format!("{}: {current_label}", opt.name),
                };
                let display_text = if is_switching_this {
                    format!("{raw_text}…")
                } else {
                    raw_text
                };
                let max_text_w = if category == Some("model") {
                    180.
                } else {
                    130.
                };
                let help = if is_switching_this {
                    format!("Updating {}…", opt.name)
                } else {
                    format!("{}: {current_label}", opt.name)
                };
                let lead_icon = match category {
                    Some("thought_level") => Some(&icons::REASONING),
                    _ => None,
                };
                let font = k.ty.small_medium;
                let chevron_color = k.c.icon_muted;
                let a11y_label = format!("{}: {current_label}", opt.name);
                let button_text = display_text.clone();
                let open_id = opt_id.clone();

                let mut btn = Button::new(&a11y_label)
                    .control_size(ControlSize::Small)
                    .variant(ButtonVariant::Neutral)
                    .disabled(disabled)
                    .help(&help)
                    .label_with(move |_, ink| {
                        let mut r = row().center_y().gap(5.);
                        if let Some(lead) = lead_icon {
                            r = r.child(icon(lead, 12.).color(ink).a11y_hidden());
                        }
                        r = r.child(
                            text(button_text)
                                .font(font)
                                .color(ink)
                                .max_w(max_text_w)
                                .truncate(),
                        );
                        if interactive {
                            r = r.child(
                                icon(&adw_icons::CHEVRON_DOWN, 12.)
                                    .color(chevron_color)
                                    .a11y_hidden(),
                            );
                        }
                        r
                    })
                    .build(k)
                    .key(format!("composer-config-{opt_id}"))
                    .keeps_text_selection()
                    .preserve_focus_on_press(true);
                if !disabled {
                    btn = btn.on_press(move |s: &mut App, tx: &mut Tx| {
                        s.open_composer_config_menu(conv_id, open_id.clone(), tx);
                    });
                }
                controls = controls.child(btn);
            }
        } else if session.phase != Phase::Draft {
            for cfg in ordered_saved_configs(&h.config) {
                let value = cfg.display_value();
                if value.is_empty() {
                    continue;
                }
                let category = cfg.effective_category();
                let chip_text = match category {
                    Some("model" | "mode" | "thought_level") => value.to_owned(),
                    _ => format!("{}: {value}", cfg.name),
                };
                let help = format!("{}: {value}", cfg.name);
                controls = controls.child(
                    text(chip_text)
                        .key(format!("composer-saved-config-{}", cfg.id))
                        .help(help)
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .px(8.)
                        .py(3.)
                        .fill(k.c.bg_base)
                        .border(1., k.c.border_muted)
                        .radius(6.)
                        .max_w(180.)
                        .truncate(),
                );
            }
        }

        row()
            .w_full()
            .center_y()
            .gap(8.)
            .child(controls.grow(1.).min_w(0.))
            .child(action.shrink_by(0.))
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

    fn approval_card(
        &self,
        conv_id: usize,
        c: &Conversation,
        request: &crate::session::Permission,
        style: &WindowTheme,
        env: &KitEnv,
    ) -> El {
        let card_kit = style.card.kit(env);
        let recessed = style.recessed.kit(env);
        let agent = &c.session.history.agent;
        let queue_len = c.session.requests.len();
        let preview_log = c.permission_log();
        let preview_open = c.is_permission_preview_open();

        let lead_icon = if request.kind.is_some() {
            icons::for_tool_kind(request.kind.as_deref())
        } else {
            &icons::ALERT
        };
        let eyebrow = match permission_kind_label(request.kind.as_deref()) {
            Some(kind_label) => format!("{agent} requests permission · {kind_label}"),
            None => format!("{agent} requests permission"),
        };

        let mut header_row = row()
            .w_full()
            .center_y()
            .gap(10.)
            .child(
                icon(lead_icon, 18.)
                    .color(card_kit.c.warning.fg)
                    .a11y_hidden(),
            )
            .child(
                col()
                    .grow(1.)
                    .min_w(0.)
                    .gap(2.)
                    .child(
                        text(eyebrow)
                            .key("permission-agent")
                            .font(card_kit.ty.small_medium)
                            .color(card_kit.c.warning.fg)
                            .truncate(),
                    )
                    .child(
                        text(&request.title)
                            .key("permission-title")
                            .font(card_kit.ty.ui_medium)
                            .color(card_kit.c.text_strong)
                            .wrap_anywhere()
                            .selectable(true),
                    ),
            );

        if queue_len > 1 {
            header_row = header_row.child(
                text(format!("1 of {queue_len} pending"))
                    .key("permission-queue")
                    .font(card_kit.ty.small_medium)
                    .color(card_kit.c.warning.fg)
                    .px(8.)
                    .py(3.)
                    .fill(card_kit.c.warning.bg)
                    .radius(6.)
                    .shrink_by(0.),
            );
        }

        if preview_log.is_some() {
            header_row = header_row.child(
                Button::new(if preview_open {
                    "Hide details"
                } else {
                    "Show details"
                })
                .control_size(ControlSize::Small)
                .variant(ButtonVariant::Ghost)
                .build(&card_kit)
                .key("permission-toggle-preview")
                .expanded(preview_open)
                .on_press(move |s: &mut App, _: &mut Tx| {
                    if let Some(conv) = s.find_session_mut(conv_id) {
                        conv.toggle_permission_preview();
                    }
                }),
            );
        }

        let has_allow_once = request
            .options
            .iter()
            .any(|opt| opt.kind == PermissionOptionKind::AllowOnce);
        let has_reject_always = request
            .options
            .iter()
            .any(|opt| opt.kind == PermissionOptionKind::RejectAlways);

        let mut buttons = row().gap(6.).flex_wrap().center_y();
        for (n, option) in request.options.iter().enumerate() {
            let id = request.id.clone();
            let option_id = option.id.clone();
            let label = option.name.clone();
            let variant = match option.kind {
                PermissionOptionKind::AllowOnce => ButtonVariant::Submit,
                PermissionOptionKind::AllowAlways => {
                    if has_allow_once {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::Submit
                    }
                }
                PermissionOptionKind::RejectOnce => {
                    if has_reject_always {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::Danger
                    }
                }
                PermissionOptionKind::RejectAlways => ButtonVariant::Danger,
                PermissionOptionKind::Other(_) => ButtonVariant::Neutral,
            };
            let shortcut = (n < 9).then(|| format!("{}", n + 1));
            let help_text = match &shortcut {
                Some(key) => format!("{} (shortcut: {key})", option.name),
                None => option.name.clone(),
            };
            let ui_font = card_kit.ty.ui_medium;
            let key_font = card_kit.ty.small.mono();
            buttons = buttons.child(
                Button::new(&option.name)
                    .variant(variant)
                    .help(&help_text)
                    .label_with(move |_, ink| {
                        let mut r = row()
                            .center_y()
                            .gap(6.)
                            .child(text(label).font(ui_font).color(ink));
                        if let Some(key) = shortcut {
                            r = r.child(text(key).font(key_font).color(ink.alpha(0.7)));
                        }
                        r
                    })
                    .build(&card_kit)
                    .key(format!("permission-{n}"))
                    .on_press(move |s: &mut Self, _: &mut Tx| {
                        s.answer_permission(conv_id, id.clone(), Some(&option_id));
                    }),
            );
        }

        let id = request.id.clone();
        let dismiss_font = card_kit.ty.ui;
        let esc_font = card_kit.ty.small.mono();
        buttons = buttons.child(
            Button::new("Dismiss")
                .variant(ButtonVariant::Ghost)
                .help("Dismiss permission request (shortcut: Esc)")
                .label_with(move |_, ink| {
                    row()
                        .center_y()
                        .gap(6.)
                        .child(text("Dismiss").font(dismiss_font).color(ink))
                        .child(text("Esc").font(esc_font).color(ink.alpha(0.65)))
                })
                .build(&card_kit)
                .key("dismiss")
                .on_press(move |s: &mut Self, _: &mut Tx| {
                    s.answer_permission(conv_id, id.clone(), None);
                }),
        );

        let mut card = col()
            .key("request")
            .role("region")
            .label("Permission request")
            .focusable(true)
            .tab_index(-1)
            .no_focus_ring()
            .w_full()
            .max_w(838.)
            .padding(14.)
            .gap(10.)
            .fill(card_kit.c.page)
            .border(1., card_kit.c.warning.border)
            .radius(12.)
            .child(header_row);

        if preview_open && let Some(log) = preview_log {
            let pane = log.pane_capped::<Self>(
                "permission-preview",
                recessed.ty.small.mono(),
                recessed.c.std_text,
                168.,
            );
            card = card.child(
                col()
                    .w_full()
                    .py(8.)
                    .fill(recessed.c.page)
                    .clip_rounded(8.)
                    .child(
                        scroll_bar(
                            &recessed,
                            "permission-preview-area",
                            "permission-preview",
                            pane,
                        )
                        .w_full(),
                    ),
            );
        }

        card = card.child(buttons);
        col()
            .w_full()
            .items_center()
            .shrink_by(0.)
            .px(14.)
            .pt(6.)
            .child(card)
    }

    fn project_menu_popover(&self, k: &Kit) -> Popup {
        let Some(MenuTarget::Project(project_id)) = &self.menu_target else {
            return el().into();
        };
        let Some(project) = self.projects.iter().find(|p| &p.id == project_id) else {
            return el().into();
        };
        let new_id = project.id.clone();
        let remove_id = project.id.clone();
        let body = col()
            .gap(4.)
            .child(
                text(project.path.display().to_string())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .px(8.)
                    .py(4.)
                    .wrap_anywhere(),
            )
            .child(
                Button::new("New session")
                    .variant(ButtonVariant::Ghost)
                    .build(k)
                    .w_full()
                    .key("menu-project-new-session")
                    .on_press(move |s: &mut App, tx: &mut Tx| {
                        s.shell.overlays.dismiss(tx);
                        s.new_draft_in_project(&new_id, tx);
                    }),
            )
            .child(
                Button::new("Remove project…")
                    .variant(ButtonVariant::Ghost)
                    .build(k)
                    .w_full()
                    .key("menu-project-remove")
                    .on_press(move |s: &mut App, tx: &mut Tx| {
                        s.open_remove_project_dialog(remove_id.clone(), tx);
                    }),
            );
        Popup {
            body,
            placement: Placement::BottomEnd,
            width: 240.,
            max_height: 220.,
            menus: vec![],
        }
    }

    fn session_menu_popover(&self, k: &Kit) -> Popup {
        let Some(MenuTarget::Session(conv_id)) = self.menu_target else {
            return el().into();
        };
        let Some(conv) = self.find_session(conv_id) else {
            return el().into();
        };
        let mut body = col().gap(4.);
        if conv.session.is_live() {
            body = body.child(
                Button::new("Disconnect")
                    .variant(ButtonVariant::Ghost)
                    .build(k)
                    .w_full()
                    .key("menu-session-disconnect")
                    .on_press(move |s: &mut App, tx: &mut Tx| {
                        s.shell.overlays.dismiss(tx);
                        s.disconnect(conv_id);
                    }),
            );
        }
        let body = body
            .child(
                Button::new("Rename…")
                    .variant(ButtonVariant::Ghost)
                    .build(k)
                    .w_full()
                    .key("menu-session-rename")
                    .on_press(move |s: &mut App, tx: &mut Tx| s.open_rename_dialog(conv_id, tx)),
            )
            .child(
                Button::new("Delete session…")
                    .variant(ButtonVariant::Ghost)
                    .build(k)
                    .w_full()
                    .key("menu-session-delete")
                    .on_press(move |s: &mut App, tx: &mut Tx| s.open_delete_dialog(conv_id, tx)),
            );
        Popup {
            body,
            placement: Placement::BottomEnd,
            width: 196.,
            max_height: 180.,
            menus: vec![],
        }
    }

    fn composer_agent_popover(&self, k: &Kit) -> Popup {
        let Some(MenuTarget::ComposerAgent(conv_id)) = self.menu_target else {
            return el().into();
        };
        let Some(conv) = self.find_session(conv_id) else {
            return el().into();
        };
        if conv.session.phase != Phase::Draft {
            return el().into();
        }
        let mut body = col().gap(2.).child(
            text("Agent")
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .px(8.)
                .py(4.),
        );
        for (i, agent) in self.agents.iter().enumerate() {
            let selected = conv.session.history.agent == agent.name;
            let name = agent.name.clone();
            let label = agent.name.clone();
            let font = if selected { k.ty.ui_medium } else { k.ty.ui };
            let strong = k.c.text_strong;
            let accent = k.c.text_accent;
            let check = k.glyph.check_small;
            body = body.child(
                Button::new(&agent.name)
                    .variant(ButtonVariant::Ghost)
                    .label_with(move |_, ink| {
                        let mut r = row().w_full().center_y().gap(8.).child(
                            text(label)
                                .font(font)
                                .color(if selected { strong } else { ink })
                                .grow(1.)
                                .min_w(0.)
                                .truncate(),
                        );
                        if selected {
                            r = r.child(icon(check, 14.).color(accent).shrink_by(0.).a11y_hidden());
                        }
                        r
                    })
                    .build(k)
                    .w_full()
                    .key(format!("composer-agent-option-{i}"))
                    .on_press(move |s: &mut App, tx: &mut Tx| {
                        s.shell.overlays.dismiss(tx);
                        s.set_draft_agent(conv_id, name.clone());
                    }),
            );
        }
        Popup {
            body,
            placement: Placement::TopStart,
            width: 224.,
            max_height: 280.,
            menus: vec![],
        }
    }

    fn composer_config_popover(&self, k: &Kit) -> Popup {
        let Some(MenuTarget::ComposerConfig { conv_id, config_id }) = &self.menu_target else {
            return el().into();
        };
        let conv_id = *conv_id;
        let Some(conv) = self.find_session(conv_id) else {
            return el().into();
        };
        let Some(opt) = conv
            .session
            .config_options()
            .iter()
            .find(|o| o.id == *config_id)
        else {
            return el().into();
        };

        let mut body = col().gap(2.).child(
            text(&opt.name)
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .px(8.)
                .pt(4.)
                .pb(2.),
        );
        if let Some(desc) = &opt.description {
            body = body.child(
                text(desc)
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .px(8.)
                    .pb(4.)
                    .wrap(),
            );
        }

        let mut last_group: Option<&str> = None;
        for (idx, choice) in opt.choices.iter().enumerate() {
            if choice.group.as_deref() != last_group {
                last_group = choice.group.as_deref();
                if let Some(group_name) = last_group {
                    body = body.child(
                        text(group_name)
                            .key(format!("composer-config-group-{idx}"))
                            .font(k.ty.small_medium)
                            .color(k.c.text_faint)
                            .px(8.)
                            .pt(6.)
                            .pb(2.)
                            .truncate(),
                    );
                }
            }
            let selected = choice.value == opt.current_value;
            let choice_name = choice.name.clone();
            let choice_desc = choice.description.clone();
            let has_desc = choice_desc.is_some();
            let help_text = match &choice.description {
                Some(desc) => format!("{} — {desc}", choice.name),
                None => choice.name.clone(),
            };
            let title_font = if selected { k.ty.ui_medium } else { k.ty.ui };
            let desc_font = k.ty.small;
            let strong = k.c.text_strong;
            let muted = k.c.text_muted;
            let accent = k.c.text_accent;
            let check = k.glyph.check_small;
            let option_config_id = opt.id.clone();
            let option_value = choice.value.clone();

            let mut item = Button::new(&choice.name)
                .help(&help_text)
                .variant(ButtonVariant::Ghost)
                .label_with(move |_, ink| {
                    let mut left = col().grow(1.).min_w(0.).gap(1.).child(
                        text(choice_name)
                            .font(title_font)
                            .color(if selected { strong } else { ink })
                            .w_full()
                            .truncate(),
                    );
                    if let Some(desc) = choice_desc {
                        left =
                            left.child(text(desc).font(desc_font).color(muted).w_full().truncate());
                    }
                    let mut r = row().w_full().center_y().gap(8.).child(left);
                    if selected {
                        r = r.child(icon(check, 14.).color(accent).shrink_by(0.).a11y_hidden());
                    }
                    r
                })
                .build(k)
                .w_full()
                .key(format!("composer-config-option-{idx}"))
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.shell.overlays.dismiss(tx);
                    if !selected {
                        s.select_config_option(
                            conv_id,
                            option_config_id.clone(),
                            option_value.clone(),
                        );
                    }
                });
            if has_desc {
                item = item.h(46.);
            }
            body = body.child(item);
        }

        Popup {
            body,
            placement: Placement::TopStart,
            width: 280.,
            max_height: 320.,
            menus: vec![],
        }
    }

    fn composer_attach_popover(&self, k: &Kit) -> Popup {
        let Some(MenuTarget::ComposerAttach(conv_id)) = self.menu_target else {
            return el().into();
        };
        let picking = self.file_picker.is_some();
        let mut body = col()
            .gap(8.)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(6.)
                    .child(
                        text("Attach file")
                            .font(k.ty.small_medium)
                            .color(k.c.text_strong)
                            .grow(1.)
                            .min_w(0.),
                    )
                    .child(
                        Button::new(if picking {
                            "Opening…"
                        } else {
                            "Browse files…"
                        })
                        .control_size(ControlSize::Small)
                        .variant(ButtonVariant::Neutral)
                        .disabled(picking)
                        .build(k)
                        .key("attach-browse")
                        .on_press(move |s: &mut App, _: &mut Tx| s.browse_attach_files(conv_id)),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(6.)
                    .child(
                        TextInput::new(&self.attach_path_input)
                            .label("File path")
                            .placeholder("Relative or absolute path…")
                            .width(None)
                            .on_edit(|s: &mut App| &mut s.attach_path_input)
                            .on_submit(move |s: &mut App, tx: &mut Tx| {
                                s.confirm_attach_path(conv_id, tx);
                            })
                            .build(k)
                            .key("attach-path-input")
                            .grow(1.)
                            .min_w(0.),
                    )
                    .child(
                        Button::new("Add")
                            .control_size(ControlSize::Small)
                            .variant(ButtonVariant::Submit)
                            .build(k)
                            .key("attach-path-confirm")
                            .on_press(move |s: &mut App, tx: &mut Tx| {
                                s.confirm_attach_path(conv_id, tx);
                            }),
                    ),
            );
        if let Some(err) = &self.attach_error {
            body = body.child(
                text(err)
                    .key("attach-error")
                    .font(k.ty.small)
                    .color(k.c.danger.fg)
                    .wrap(),
            );
        }
        body = body.child(
            text("Paste images or files directly into the composer, or type @ to mention project files.")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
        Popup {
            body,
            placement: Placement::TopStart,
            width: 340.,
            max_height: 220.,
            menus: vec![],
        }
    }

    fn composer_suggest_popover(&self, k: &Kit) -> Popup {
        let Some(state) = &self.suggest else {
            return el().into();
        };
        let list = self.suggest_items(state);
        let mut body = col().key("composer-suggest-list").gap(2.);

        match (state.trigger.kind, list) {
            (TriggerKind::Mention, SuggestList::Mentions { items, loading }) => {
                body = body.child(
                    text(if loading && items.is_empty() {
                        "Indexing project files…"
                    } else {
                        "Project files"
                    })
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted)
                    .px(8.)
                    .py(4.),
                );
                if items.is_empty() {
                    if !loading {
                        body = body.child(
                            text("No matching files")
                                .key("suggest-empty")
                                .font(k.ty.small)
                                .color(k.c.text_muted)
                                .px(8.)
                                .py(6.),
                        );
                    }
                } else {
                    let selected_idx = state.selected.min(items.len() - 1);
                    for (idx, entry) in items.into_iter().enumerate() {
                        let selected = idx == selected_idx;
                        let item_icon = if entry.is_dir {
                            &adw_icons::FOLDER
                        } else {
                            &icons::FILE
                        };
                        let label_path = entry.path.clone();
                        let display_path = entry.path.clone();
                        let font = if selected { k.ty.ui_medium } else { k.ty.ui };
                        let strong = k.c.text_strong;
                        let icon_color = k.c.icon_muted;
                        let mut btn = Button::new(&label_path)
                            .variant(if selected {
                                ButtonVariant::Neutral
                            } else {
                                ButtonVariant::Ghost
                            })
                            .label_with(move |_, ink| {
                                row()
                                    .w_full()
                                    .center_y()
                                    .gap(8.)
                                    .child(
                                        icon(item_icon, 14.)
                                            .color(icon_color)
                                            .shrink_by(0.)
                                            .a11y_hidden(),
                                    )
                                    .child(
                                        text(display_path)
                                            .font(font)
                                            .color(if selected { strong } else { ink })
                                            .grow(1.)
                                            .min_w(0.)
                                            .truncate(),
                                    )
                            })
                            .build(k)
                            .w_full()
                            .key(format!("suggest-item-{idx}"))
                            .preserve_focus_on_press(true)
                            .on_press(move |s: &mut App, tx: &mut Tx| {
                                s.accept_composer_suggestion(idx, tx);
                            });
                        if selected {
                            btn = btn.a11y_selected(true);
                        }
                        body = body.child(btn);
                    }
                }
            }
            (TriggerKind::Command, SuggestList::Commands(items)) => {
                body = body.child(
                    text("Commands & skills")
                        .font(k.ty.small_medium)
                        .color(k.c.text_muted)
                        .px(8.)
                        .py(4.),
                );
                if items.is_empty() {
                    body = body.child(
                        text(if state.trigger.query.is_empty() {
                            "No commands advertised by this agent"
                        } else {
                            "No matching commands"
                        })
                        .key("suggest-empty")
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .px(8.)
                        .py(6.),
                    );
                } else {
                    let selected_idx = state.selected.min(items.len() - 1);
                    for (idx, cmd) in items.into_iter().enumerate() {
                        let selected = idx == selected_idx;
                        let cmd_title = format!("/{}", cmd.name);
                        let hint = cmd.input_hint.clone();
                        let badge = cmd.source.badge();
                        let desc = (!cmd.description.is_empty()).then_some(cmd.description.clone());
                        let has_desc = desc.is_some();
                        let title_font = if selected { k.ty.ui_medium } else { k.ty.ui };
                        let small_font = k.ty.small;
                        let mono_font = k.ty.small.mono();
                        let strong = k.c.text_strong;
                        let muted = k.c.text_muted;
                        let faint = k.c.text_faint;
                        let badge_bg = k.c.bg_base;
                        let badge_border = k.c.border_muted;
                        let a11y = cmd_title.clone();

                        let mut btn = Button::new(&a11y)
                            .variant(if selected {
                                ButtonVariant::Neutral
                            } else {
                                ButtonVariant::Ghost
                            })
                            .label_with(move |_, ink| {
                                let mut top_row = row().w_full().center_y().gap(6.).child(
                                    text(cmd_title)
                                        .font(title_font)
                                        .color(if selected { strong } else { ink })
                                        .shrink_by(0.),
                                );
                                if let Some(hint_text) = hint {
                                    top_row = top_row.child(
                                        text(hint_text)
                                            .font(mono_font)
                                            .color(faint)
                                            .grow(1.)
                                            .min_w(0.)
                                            .truncate(),
                                    );
                                }
                                if let Some(badge_label) = badge {
                                    top_row = top_row.child(
                                        text(badge_label)
                                            .font(small_font)
                                            .color(muted)
                                            .px(6.)
                                            .py(1.)
                                            .fill(badge_bg)
                                            .border(1., badge_border)
                                            .radius(5.)
                                            .shrink_by(0.),
                                    );
                                }
                                let mut inner = col().w_full().gap(1.).child(top_row);
                                if let Some(desc_text) = desc {
                                    inner = inner.child(
                                        text(desc_text)
                                            .font(small_font)
                                            .color(muted)
                                            .w_full()
                                            .truncate(),
                                    );
                                }
                                inner
                            })
                            .build(k)
                            .w_full()
                            .key(format!("suggest-item-{idx}"))
                            .preserve_focus_on_press(true)
                            .on_press(move |s: &mut App, tx: &mut Tx| {
                                s.accept_composer_suggestion(idx, tx);
                            });
                        if has_desc {
                            btn = btn.h(46.);
                        }
                        if selected {
                            btn = btn.a11y_selected(true);
                        }
                        body = body.child(btn);
                    }
                }
            }
            _ => {}
        }

        Popup {
            body,
            placement: Placement::TopStart,
            width: 420.,
            max_height: 260.,
            menus: vec![],
        }
    }

    fn add_project_dialog(&self, k: &Kit) -> El {
        let mut body = col()
            .gap(12.)
            .child(
                col()
                    .gap(6.)
                    .child(text("Folder path").font(k.ty.small).color(k.c.text_muted))
                    .child(
                        row()
                            .gap(6.)
                            .center_y()
                            .child(
                                TextInput::new(&self.add_project_path)
                                    .label("Folder path")
                                    .placeholder("/path/to/project")
                                    .width(None)
                                    .on_edit(|s: &mut App| &mut s.add_project_path)
                                    .on_submit(|s: &mut App, tx: &mut Tx| s.confirm_add_project(tx))
                                    .build(k)
                                    .key("add-project-path")
                                    .grow(1.)
                                    .min_w(0.),
                            )
                            .child(
                                Button::new(if self.folder_picker.is_some() {
                                    "Opening…"
                                } else {
                                    "Browse…"
                                })
                                .variant(ButtonVariant::Neutral)
                                .disabled(self.folder_picker.is_some())
                                .build(k)
                                .key("browse-project-folder")
                                .on_press(|s: &mut App, _: &mut Tx| s.browse_project_folder()),
                            ),
                    ),
            )
            .child(
                col()
                    .gap(6.)
                    .child(
                        text("Display name (optional)")
                            .font(k.ty.small)
                            .color(k.c.text_muted),
                    )
                    .child(
                        TextInput::new(&self.add_project_name)
                            .label("Display name")
                            .placeholder("Defaults to folder name")
                            .width(None)
                            .on_edit(|s: &mut App| &mut s.add_project_name)
                            .on_submit(|s: &mut App, tx: &mut Tx| s.confirm_add_project(tx))
                            .build(k)
                            .key("add-project-name"),
                    ),
            );
        if let Some(err) = &self.dialog_error {
            body = body.child(
                text(err)
                    .key("dialog-error")
                    .font(k.ty.small)
                    .color(k.c.danger.fg)
                    .wrap(),
            );
        }
        body.child(
            row()
                .gap(8.)
                .child(el().grow(1.))
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .build(k)
                        .key("cancel-dialog")
                        .on_press(|s: &mut App, tx: &mut Tx| {
                            s.folder_picker = None;
                            s.shell.overlays.dismiss(tx);
                        }),
                )
                .child(
                    Button::new("Add project")
                        .variant(ButtonVariant::Submit)
                        .build(k)
                        .key("confirm-add-project")
                        .on_press(|s: &mut App, tx: &mut Tx| s.confirm_add_project(tx)),
                ),
        )
    }

    fn rename_session_dialog(&self, k: &Kit) -> El {
        let mut body = col().gap(12.).child(
            col()
                .gap(6.)
                .child(text("Session name").font(k.ty.small).color(k.c.text_muted))
                .child(
                    TextInput::new(&self.rename_input)
                        .label("Session name")
                        .width(None)
                        .on_edit(|s: &mut App| &mut s.rename_input)
                        .on_submit(|s: &mut App, tx: &mut Tx| s.confirm_rename(tx))
                        .build(k)
                        .key("rename-session-input"),
                ),
        );
        if let Some(err) = &self.dialog_error {
            body = body.child(
                text(err)
                    .key("dialog-error")
                    .font(k.ty.small)
                    .color(k.c.danger.fg)
                    .wrap(),
            );
        }
        body.child(
            row()
                .gap(8.)
                .child(el().grow(1.))
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .build(k)
                        .key("cancel-dialog")
                        .on_press(|s: &mut App, tx: &mut Tx| {
                            s.shell.overlays.dismiss(tx);
                        }),
                )
                .child(
                    Button::new("Save")
                        .variant(ButtonVariant::Submit)
                        .build(k)
                        .key("confirm-rename-session")
                        .on_press(|s: &mut App, tx: &mut Tx| s.confirm_rename(tx)),
                ),
        )
    }

    fn delete_session_dialog(&self, k: &Kit) -> El {
        let Some(conv_id) = self.delete_target else {
            return el();
        };
        let Some(conv) = self.find_session(conv_id) else {
            return el();
        };
        let title = &conv.session.history.title;
        let detail = if conv.session.is_live() {
            "Its running agent process will be stopped and the saved transcript will be removed."
        } else if conv.session.is_persisted() {
            "This removes the saved session transcript from Rustoco."
        } else {
            "This discards the unsent draft session."
        };
        let mut body = col()
            .gap(12.)
            .child(plain_text(&format!("Delete \"{title}\"?"), k))
            .child(text(detail).font(k.ty.small).color(k.c.text_muted).wrap());
        if let Some(err) = &self.dialog_error {
            body = body.child(
                text(err)
                    .key("dialog-error")
                    .font(k.ty.small)
                    .color(k.c.danger.fg)
                    .wrap(),
            );
        }
        body.child(
            row()
                .gap(8.)
                .child(el().grow(1.))
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .build(k)
                        .key("cancel-dialog")
                        .on_press(|s: &mut App, tx: &mut Tx| {
                            s.shell.overlays.dismiss(tx);
                        }),
                )
                .child(
                    Button::new("Delete")
                        .variant(ButtonVariant::Danger)
                        .build(k)
                        .key("confirm-delete-session")
                        .on_press(|s: &mut App, tx: &mut Tx| s.confirm_delete(tx)),
                ),
        )
    }

    fn remove_project_dialog(&self, k: &Kit) -> El {
        let Some(project_id) = &self.remove_project_target else {
            return el();
        };
        let Some(project) = self.projects.iter().find(|p| &p.id == project_id) else {
            return el();
        };
        let saved_count = self
            .sessions
            .iter()
            .filter(|c| c.normalized_cwd == project.path && c.session.is_persisted())
            .count();
        let mut body = col()
            .gap(10.)
            .child(plain_text(
                &format!("Remove \"{}\" from Rustoco?", project.name),
                k,
            ))
            .child(
                text(format!(
                    "Files in {} are not modified or deleted.",
                    project.path.display()
                ))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap_anywhere(),
            );
        if saved_count > 0 {
            let noun = if saved_count == 1 {
                "session"
            } else {
                "sessions"
            };
            body = body.child(
                text(format!(
                    "Its {saved_count} saved {noun} will stay accessible under Other sessions. Any active agent processes will be stopped."
                ))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
            );
        }
        if self.sessions.iter().any(|c| {
            c.normalized_cwd == project.path && !c.session.is_persisted() && !c.is_blank_draft()
        }) {
            body = body.child(
                text("Unsent drafts stay under Other sessions until you close Rustoco.")
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap(),
            );
        }
        if let Some(err) = &self.dialog_error {
            body = body.child(
                text(err)
                    .key("dialog-error")
                    .font(k.ty.small)
                    .color(k.c.danger.fg)
                    .wrap(),
            );
        }
        body.child(
            row()
                .gap(8.)
                .child(el().grow(1.))
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .build(k)
                        .key("cancel-dialog")
                        .on_press(|s: &mut App, tx: &mut Tx| {
                            s.shell.overlays.dismiss(tx);
                        }),
                )
                .child(
                    Button::new("Remove project")
                        .variant(ButtonVariant::Danger)
                        .build(k)
                        .key("confirm-remove-project")
                        .on_press(|s: &mut App, tx: &mut Tx| s.confirm_remove_project(tx)),
                ),
        )
    }
}

fn dot(size: f32, color: rune::Color, label: &'static str) -> El {
    el().w(size)
        .h(size)
        .radius(size / 2.)
        .fill(color)
        .label(label)
}

fn attention_dot(attention: ProjectAttention, k: &Kit, reduced: bool, key: &str) -> El {
    let elem = match attention {
        ProjectAttention::NeedsPermission => icon(&icons::ALERT, 13.)
            .color(k.c.warning.fg)
            .label("Needs permission"),
        ProjectAttention::Running if !reduced => Loader::new()
            .size(12.)
            .color(k.c.bg_accent)
            .build(k)
            .label("Running"),
        ProjectAttention::Running => dot(8., k.c.bg_accent, "Running"),
        ProjectAttention::Unread => dot(7., k.c.success.fg, "Completed"),
        ProjectAttention::Error => icon(k.glyph.circle_x, 13.)
            .color(k.c.danger.fg)
            .label("Error"),
        ProjectAttention::Disconnected => icon(k.glyph.circle_x, 13.)
            .color(k.c.danger.fg)
            .label("Disconnected"),
    };
    elem.key(key.to_owned())
}

fn session_indicator(status: SessionStatus, k: &Kit, reduced: bool) -> El {
    match status {
        SessionStatus::NeedsPermission => icon(&icons::ALERT, 13.)
            .color(k.c.warning.fg)
            .label("Needs permission"),
        SessionStatus::Running if !reduced => Loader::new()
            .size(12.)
            .color(k.c.bg_accent)
            .build(k)
            .label("Running"),
        SessionStatus::Running => dot(8., k.c.bg_accent, "Running"),
        SessionStatus::Connecting if !reduced => Loader::new()
            .size(12.)
            .color(k.c.text_muted)
            .build(k)
            .label("Connecting"),
        SessionStatus::Connecting => dot(7., k.c.text_muted, "Connecting"),
        SessionStatus::Ready => dot(7., k.c.success.fg, "Ready"),
        SessionStatus::Unread => dot(8., k.c.success.fg, "Completed"),
        SessionStatus::Error => icon(k.glyph.circle_x, 13.)
            .color(k.c.danger.fg)
            .label("Error"),
        SessionStatus::Disconnected => icon(k.glyph.circle_x, 13.)
            .color(k.c.danger.fg)
            .label("Disconnected"),
        SessionStatus::Draft => el()
            .w(7.)
            .h(7.)
            .radius(3.5)
            .border(1.5, k.c.border_strong)
            .label("Draft"),
        SessionStatus::Saved => dot(6., k.c.border_strong, "Saved"),
    }
}

fn config_category_rank(category: Option<&str>) -> u8 {
    match category {
        Some("model") => 0,
        Some("mode") => 1,
        Some("thought_level") => 2,
        _ => 3,
    }
}

fn ordered_config_options(options: &[ConfigOption]) -> Vec<&ConfigOption> {
    let mut indexed: Vec<(usize, &ConfigOption)> = options.iter().enumerate().collect();
    indexed.sort_by_key(|(idx, opt)| (config_category_rank(opt.effective_category()), *idx));
    indexed.into_iter().map(|(_, opt)| opt).collect()
}

fn ordered_saved_configs(configs: &[SavedConfig]) -> Vec<&SavedConfig> {
    let mut indexed: Vec<(usize, &SavedConfig)> = configs.iter().enumerate().collect();
    indexed.sort_by_key(|(idx, cfg)| (config_category_rank(cfg.effective_category()), *idx));
    indexed.into_iter().map(|(_, cfg)| cfg).collect()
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
