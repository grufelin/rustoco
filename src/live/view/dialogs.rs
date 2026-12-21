use super::*;

impl App {
    pub(super) fn add_project_dialog(&self, k: &Kit) -> El {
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

    pub(super) fn rename_session_dialog(&self, k: &Kit) -> El {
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

    pub(super) fn delete_session_dialog(&self, k: &Kit) -> El {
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

    pub(super) fn remove_project_dialog(&self, k: &Kit) -> El {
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
