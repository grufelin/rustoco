use super::*;

impl App {
    pub(super) fn sidebar(&self, k: &Kit, style: &ResolvedAppearance<'_>) -> El {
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

    pub(super) fn session_row(
        &self,
        c: &Conversation,
        k: &Kit,
        style: &ResolvedAppearance<'_>,
    ) -> El {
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

    pub(super) fn project_menu_popover(&self, k: &Kit) -> Popup {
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

    pub(super) fn session_menu_popover(&self, k: &Kit) -> Popup {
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
