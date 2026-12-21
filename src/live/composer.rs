//! Composer input, suggestions and submission.
use super::*;

impl App {
    pub(super) fn open_composer_agent_menu(&mut self, conv_id: usize, tx: &mut Tx) {
        let Some(conv) = self.find_session(conv_id) else {
            return;
        };
        if conv.session.phase != Phase::Draft || self.agent_entries.is_empty() {
            return;
        }
        self.menu_target = Some(MenuTarget::ComposerAgent(conv_id));
        self.shell
            .overlays
            .open_popover_at("composer-agent-menu", "composer-agent", tx);
    }

    pub(super) fn open_composer_config_menu(
        &mut self,
        conv_id: usize,
        config_id: String,
        tx: &mut Tx,
    ) {
        let Some(conv) = self.find_session(conv_id) else {
            return;
        };
        if conv.session.phase != Phase::Ready || conv.session.is_switching_config() {
            return;
        }
        let anchor = format!("composer-config-{config_id}");
        self.menu_target = Some(MenuTarget::ComposerConfig { conv_id, config_id });
        self.shell
            .overlays
            .open_popover_at("composer-config-menu", anchor, tx);
    }

    pub(super) fn open_attach_menu(&mut self, conv_id: usize, tx: &mut Tx) {
        let Some(conv) = self.find_session(conv_id) else {
            return;
        };
        if matches!(conv.session.phase, Phase::Running | Phase::Stopping) {
            return;
        }
        self.suggest = None;
        self.attach_path_input = TextEdit::default();
        self.attach_error = None;
        self.menu_target = Some(MenuTarget::ComposerAttach(conv_id));
        self.shell
            .overlays
            .open_popover_at("composer-attach-menu", "composer-attach", tx);
        tx.focus("attach-path-input", false);
    }

    pub(super) fn browse_attach_files(&mut self, conv_id: usize) {
        if self.file_picker.is_some() {
            return;
        }
        let initial = self.find_session(conv_id).map(|c| c.normalized_cwd.clone());
        let (sender, receiver) = mpsc::channel();
        let wake = self.waker.clone();
        self.file_picker = Some((conv_id, receiver));
        self.attach_error = None;
        thread::spawn(move || {
            let result = platform::pick_files(initial.as_deref());
            let _ = sender.send(result);
            if let Some(w) = wake {
                w();
            }
        });
    }

    pub(super) fn confirm_attach_path(&mut self, conv_id: usize, tx: &mut Tx) {
        let raw = self.attach_path_input.text.trim().to_owned();
        if raw.is_empty() {
            self.attach_error = Some("Enter a file path".into());
            return;
        }
        let Some(cwd) = self.find_session(conv_id).map(|c| c.normalized_cwd.clone()) else {
            return;
        };
        let expanded = expand_user_path(&raw);
        let resolved = if expanded.is_absolute() {
            expanded
        } else {
            cwd.join(expanded)
        };
        match self.attach_file_path(conv_id, resolved) {
            Ok(()) => {
                self.attach_path_input = TextEdit::default();
                self.attach_error = None;
                self.menu_target = None;
                self.shell.overlays.dismiss(tx);
                tx.focus("draft", false);
            }
            Err(err) => {
                self.attach_error = Some(err);
            }
        }
    }

    pub(super) fn attach_file_path(&mut self, conv_id: usize, path: PathBuf) -> Result<(), String> {
        if !path.exists() {
            return Err(format!("File does not exist: {}", path.display()));
        }
        let meta =
            fs::metadata(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("Path is not a file: {}", path.display()));
        }
        let canonical = path.canonicalize().unwrap_or(path);
        let is_image = is_image_path(&canonical);
        if is_image && meta.len() > MAX_IMAGE_ATTACHMENT_BYTES as u64 {
            return Err(format!(
                "Image {} ({}) exceeds the {} limit.",
                canonical
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| canonical.display().to_string()),
                format_byte_size(meta.len()),
                format_byte_size(MAX_IMAGE_ATTACHMENT_BYTES as u64),
            ));
        }
        let mime_type = infer_mime_type(&canonical).map(str::to_owned);
        let Some(conv) = self.find_session_mut(conv_id) else {
            return Err("Session not found".into());
        };
        if conv
            .attachments
            .iter()
            .any(|att| att.canonical_path() == Some(&canonical))
        {
            return Ok(());
        }
        let cwd = conv.normalized_cwd.clone();
        let name = canonical
            .strip_prefix(&cwd)
            .ok()
            .map(|rel| rel.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                canonical
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| canonical.display().to_string());
        conv.attachments.push(ComposerAttachment::File {
            path: canonical,
            name,
            is_image,
            mime_type,
            bytes: Some(meta.len()),
        });
        self.error = None;
        Ok(())
    }

    pub(super) fn attach_clipboard_image(
        &mut self,
        conv_id: usize,
        image: &ClipboardImage,
    ) -> Result<(), String> {
        let png = image.png();
        if png.len() > MAX_IMAGE_ATTACHMENT_BYTES {
            return Err(format!(
                "Pasted image ({}) exceeds the {} limit.",
                format_byte_size(png.len() as u64),
                format_byte_size(MAX_IMAGE_ATTACHMENT_BYTES as u64),
            ));
        }
        self.next_clipboard_image_id += 1;
        let id = self.next_clipboard_image_id;
        let Some(conv) = self.find_session_mut(conv_id) else {
            return Err("Session not found".into());
        };
        conv.attachments.push(ComposerAttachment::ClipboardImage {
            id,
            name: format!("clipboard-{id}.png"),
            mime_type: "image/png".into(),
            png_bytes: png.to_vec(),
            size: image.size(),
        });
        self.error = None;
        Ok(())
    }

    pub(super) fn remove_attachment(&mut self, conv_id: usize, index: usize) {
        if let Some(conv) = self.find_session_mut(conv_id)
            && index < conv.attachments.len()
        {
            conv.attachments.remove(index);
        }
    }

    pub(super) fn handle_composer_paste(
        &mut self,
        content: &ClipboardContent,
        _tx: &mut Tx,
    ) -> bool {
        let Some(conv_id) = self.active_session_id() else {
            return false;
        };
        if !content.files().is_empty() {
            let mut last_err = None;
            for path in content.files() {
                if let Err(err) = self.attach_file_path(conv_id, path.clone()) {
                    last_err = Some(err);
                }
            }
            if let Some(err) = last_err {
                self.error = Some(err);
            }
            return true;
        }
        if let Some(image) = content.image() {
            if let Err(err) = self.attach_clipboard_image(conv_id, image) {
                self.error = Some(err);
            }
            return true;
        }
        false
    }

    pub(super) fn is_suggest_popover_open(&self) -> bool {
        matches!(
            self.shell.overlays.active(),
            Some(Overlay::Popover {
                id: "composer-suggest",
                ..
            })
        )
    }

    pub(super) fn ensure_project_index(&mut self, cwd: &Path) {
        let root = cwd.to_path_buf();
        let fresh = self
            .project_index_cache
            .get(&root)
            .is_some_and(|c| c.indexed_at.elapsed() < PROJECT_INDEX_TTL);
        if fresh || self.project_index_pending.contains_key(&root) {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let wake = self.waker.clone();
        let scan_root = root.clone();
        self.project_index_pending.insert(root, receiver);
        thread::spawn(move || {
            let entries = collect_project_entries(&scan_root, DEFAULT_MAX_ENTRIES);
            let _ = sender.send(entries);
            if let Some(w) = wake {
                w();
            }
        });
    }

    pub(super) fn ensure_local_skills(&mut self, cwd: &Path) {
        let root = cwd.to_path_buf();
        let fresh = self
            .skills_cache
            .get(&root)
            .is_some_and(|(at, _)| at.elapsed() < SKILLS_CACHE_TTL);
        if fresh {
            return;
        }
        let skills = discover_local_skills(&root);
        self.skills_cache.insert(root, (Instant::now(), skills));
    }

    pub(super) fn suggest_items(&self, state: &ComposerSuggestState) -> SuggestList {
        let Some(conv) = self.find_session(state.conv_id) else {
            return SuggestList::Commands(Vec::new());
        };
        let root = conv.normalized_cwd.clone();
        match state.trigger.kind {
            TriggerKind::Mention => {
                let loading = self.project_index_pending.contains_key(&root);
                let items = self
                    .project_index_cache
                    .get(&root)
                    .map(|cache| {
                        filter_project_entries(&cache.entries, &state.trigger.query, SUGGEST_LIMIT)
                            .into_iter()
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                SuggestList::Mentions { items, loading }
            }
            TriggerKind::Command => {
                let local = self
                    .skills_cache
                    .get(&root)
                    .map(|(_, skills)| skills.as_slice())
                    .unwrap_or(&[]);
                let items = merge_and_filter_commands(
                    conv.session.available_commands(),
                    local,
                    &state.trigger.query,
                    SUGGEST_LIMIT,
                );
                SuggestList::Commands(items)
            }
        }
    }

    pub(super) fn sync_composer_suggest(&mut self, tx: &mut Tx) {
        let Some(conv_id) = self.active_session_id() else {
            self.dismiss_composer_suggest(tx, false);
            return;
        };
        let Some((trigger, cwd)) = self
            .find_session(conv_id)
            .map(|conv| (detect_trigger(&conv.draft), conv.normalized_cwd.clone()))
        else {
            self.dismiss_composer_suggest(tx, false);
            return;
        };

        let Some(trigger) = trigger else {
            self.suggest_dismissed = None;
            self.dismiss_composer_suggest(tx, false);
            return;
        };

        if self.suggest_dismissed == Some((conv_id, trigger.range.start)) {
            self.dismiss_composer_suggest(tx, false);
            return;
        }
        self.suggest_dismissed = None;

        // Avoid stomping a modal dialog or another menu popover.
        if self.shell.overlays.active().is_some() && !self.is_suggest_popover_open() {
            return;
        }

        let selected = match &self.suggest {
            Some(prev)
                if prev.conv_id == conv_id
                    && prev.trigger.kind == trigger.kind
                    && prev.trigger.query == trigger.query =>
            {
                prev.selected
            }
            _ => 0,
        };
        match trigger.kind {
            TriggerKind::Mention => self.ensure_project_index(&cwd),
            TriggerKind::Command => self.ensure_local_skills(&cwd),
        }
        self.suggest = Some(ComposerSuggestState {
            conv_id,
            trigger,
            selected,
        });
        if let Some(state) = self.suggest.clone() {
            let count = self.suggest_items(&state).len();
            if let Some(cur) = self.suggest.as_mut() {
                cur.selected = if count == 0 {
                    0
                } else {
                    cur.selected.min(count - 1)
                };
            }
        }
        self.shell
            .overlays
            .open_passive_popover("composer-suggest", "draft");
    }

    pub(super) fn dismiss_composer_suggest(&mut self, tx: &mut Tx, remember_suppression: bool) {
        if remember_suppression && let Some(state) = &self.suggest {
            self.suggest_dismissed = Some((state.conv_id, state.trigger.range.start));
        }
        self.suggest = None;
        if self.is_suggest_popover_open() {
            self.shell.overlays.dismiss(tx);
        }
    }

    pub(super) fn accept_composer_suggestion(&mut self, index: usize, tx: &mut Tx) -> bool {
        let Some(state) = self.suggest.clone() else {
            return false;
        };
        let list = self.suggest_items(&state);
        let inserted = match list {
            SuggestList::Mentions { items, .. } => {
                let Some(entry) = items.get(index) else {
                    return false;
                };
                if entry.path.contains(char::is_whitespace) {
                    format!("@\"{}\"", entry.path)
                } else {
                    format!("@{}", entry.path)
                }
            }
            SuggestList::Commands(items) => {
                let Some(cmd) = items.get(index) else {
                    return false;
                };
                format!("/{}", cmd.name)
            }
        };
        let Some(conv) = self.find_session_mut(state.conv_id) else {
            return false;
        };
        // Recovery can replace the draft without an editor change event.
        if detect_trigger(&conv.draft).as_ref() != Some(&state.trigger) {
            self.dismiss_composer_suggest(tx, false);
            return true;
        }
        apply_trigger_replacement(&mut conv.draft, state.trigger.range, &inserted);
        self.suggest_dismissed = None;
        self.dismiss_composer_suggest(tx, false);
        tx.focus("draft", false);
        true
    }

    pub(super) fn handle_composer_key_preview(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.is_suggest_popover_open() || ev.mods != Mods::default() {
            return false;
        }
        let Some(state) = self.suggest.clone() else {
            return false;
        };
        let count = self.suggest_items(&state).len();
        match ev.key {
            Key::Escape => {
                self.dismiss_composer_suggest(tx, true);
                true
            }
            Key::Down | Key::Up if count > 0 => {
                if let Some(cur) = self.suggest.as_mut() {
                    cur.selected = if ev.key == Key::Down {
                        (cur.selected + 1) % count
                    } else {
                        (cur.selected + count - 1) % count
                    };
                    tx.scroll_into_view_in("popup-body", &format!("suggest-item-{}", cur.selected));
                }
                true
            }
            Key::Tab => {
                if count > 0 {
                    let idx = state.selected.min(count - 1);
                    self.accept_composer_suggestion(idx, tx)
                } else {
                    false
                }
            }
            Key::Enter => {
                if count > 0 {
                    let idx = state.selected.min(count - 1);
                    self.accept_composer_suggestion(idx, tx)
                } else {
                    self.dismiss_composer_suggest(tx, true);
                    false
                }
            }
            _ => false,
        }
    }

    pub(super) fn set_draft_agent(&mut self, conv_id: usize, agent_name: String) {
        let Some(conv) = self.sessions.iter_mut().find(|c| c.id == conv_id) else {
            return;
        };
        let project = self
            .projects
            .iter_mut()
            .find(|p| p.path == conv.normalized_cwd);
        self.error = None;
        match workspace::select_agent(&mut conv.session, project, agent_name) {
            Ok(true) => self.save_projects(),
            Ok(false) => {}
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn select_config_option(
        &mut self,
        conv_id: usize,
        config_id: String,
        value: String,
    ) {
        let Some(conv) = self.find_session_mut(conv_id) else {
            return;
        };
        self.error = conv.session.set_config_option(&config_id, &value).err();
    }

    pub(super) fn submit(&mut self, tx: &mut Tx) {
        self.dismiss_composer_suggest(tx, false);
        let Some(id) = self.active_session_id() else {
            return;
        };
        let Some(index) = self.sessions.iter().position(|c| c.id == id) else {
            return;
        };
        let conv = &self.sessions[index];
        let first = conv.session.phase == Phase::Draft;
        if !first && !conv.session.can_prompt() {
            return;
        }
        if conv.draft.text.trim().is_empty() && conv.attachments.is_empty() {
            return;
        }
        let submission = match PromptSubmission::prepare(
            &conv.draft.text,
            &conv.attachments,
            &conv.session.history.cwd,
        ) {
            Ok(prompt) => prompt,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };

        let result = if first {
            self.start_draft(index, submission)
        } else {
            self.error = None;
            self.sessions[index].session.prompt_submission(submission)
        };
        if let Err(error) = result {
            self.error = Some(error);
            return;
        }
        let conv = &mut self.sessions[index];
        conv.draft.clear();
        if first {
            conv.pending_attachments_backup = Some(std::mem::take(&mut conv.attachments));
            conv.restore_failed_submission();
        } else {
            conv.attachments.clear();
        }
        conv.project();
        conv.transcript.latest(tx);
    }

    fn start_draft(&mut self, index: usize, submission: PromptSubmission) -> Result<(), String> {
        let conv = &self.sessions[index];
        let agent = workspace::agent(&self.agent_entries, &conv.session.history.agent)
            .cloned()
            .ok_or("Add an agent in Settings to start a session.")?;
        self.set_draft_agent(conv.id, agent.name.clone());
        let store = self.store.as_ref().ok_or("No writable config directory")?;
        let wake = self.waker.clone();
        let conv = &mut self.sessions[index];
        conv.session
            .start_with_submission(store, &agent, submission, move || {
                if let Some(wake) = &wake {
                    wake()
                }
            })?;
        if conv.session.history.cwd != conv.normalized_cwd {
            conv.normalized_cwd = crate::storage::normalize_path(&conv.session.history.cwd);
        }
        Ok(())
    }
}
