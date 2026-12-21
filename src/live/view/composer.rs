use super::*;

impl App {
    pub(super) fn composer_attachments_bar(
        &self,
        conv_id: usize,
        c: &Conversation,
        k: &Kit,
    ) -> Option<El> {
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

    pub(super) fn composer_footer(
        &self,
        conv_id: usize,
        c: &Conversation,
        action: El,
        k: &Kit,
    ) -> El {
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
            let disabled = self.agent_entries.is_empty();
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

    pub(super) fn composer_agent_popover(&self, k: &Kit) -> Popup {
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
        for (i, agent) in self
            .agent_entries
            .iter()
            .map(|entry| &entry.agent)
            .enumerate()
        {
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

    pub(super) fn composer_config_popover(&self, k: &Kit) -> Popup {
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

    pub(super) fn composer_attach_popover(&self, k: &Kit) -> Popup {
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

    pub(super) fn composer_suggest_popover(&self, k: &Kit) -> Popup {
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
