use super::*;

impl App {
    pub(super) fn approval_card(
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
}
