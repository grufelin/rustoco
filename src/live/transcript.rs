use super::{Phase, Session, TextEdit};
use crate::{
    acp::{self, MAX_IMAGE_ATTACHMENT_BYTES, PromptPart, format_byte_size, path_to_file_uri},
    icons,
    session::Permission,
    storage::{AttachmentKind, Message, PlanEntry, SavedAttachment, ToolContent, ToolLocation},
};
use rune::Icon;
use runestone::{
    log::Log,
    transcript::{Body, Disclosure, Row, Status, Task, Transcript},
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::PathBuf,
    rc::Rc,
};

const ROW_GROUP: u64 = 0;
const ROW_ITEM: u64 = 1;
const ROW_DETAIL: u64 = 2;

const MAX_LCS_CELLS: usize = 200_000;
const DIFF_CONTEXT_LINES: usize = 3;

fn row_id(index: usize, tag: u64) -> u64 {
    (index as u64) * 4 + tag
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionStatus {
    NeedsPermission,
    Running,
    Connecting,
    Ready,
    Unread,
    Error,
    Disconnected,
    Draft,
    Saved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ComposerAttachment {
    File {
        path: PathBuf,
        name: String,
        is_image: bool,
        mime_type: Option<String>,
        bytes: Option<u64>,
    },
    ClipboardImage {
        id: u64,
        name: String,
        mime_type: String,
        png_bytes: Vec<u8>,
        size: (u32, u32),
    },
}

impl ComposerAttachment {
    pub fn display_name(&self) -> &str {
        match self {
            Self::File { name, .. } | Self::ClipboardImage { name, .. } => name,
        }
    }

    pub fn is_image(&self) -> bool {
        match self {
            Self::File { is_image, .. } => *is_image,
            Self::ClipboardImage { .. } => true,
        }
    }

    pub fn detail_label(&self) -> Option<String> {
        match self {
            Self::File { bytes, .. } => bytes.map(format_byte_size),
            Self::ClipboardImage {
                size, png_bytes, ..
            } => Some(format!(
                "{}×{} · {}",
                size.0,
                size.1,
                format_byte_size(png_bytes.len() as u64)
            )),
        }
    }

    pub fn help_text(&self) -> String {
        match self {
            Self::File { path, .. } => path.display().to_string(),
            Self::ClipboardImage {
                name,
                size,
                png_bytes,
                ..
            } => format!(
                "{name} ({}×{}, {})",
                size.0,
                size.1,
                format_byte_size(png_bytes.len() as u64)
            ),
        }
    }

    pub fn canonical_path(&self) -> Option<&PathBuf> {
        match self {
            Self::File { path, .. } => Some(path),
            Self::ClipboardImage { .. } => None,
        }
    }

    pub fn to_prompt_part(&self) -> Result<PromptPart, String> {
        match self {
            Self::File {
                path,
                name,
                is_image: true,
                mime_type,
                ..
            } => {
                let meta = fs::metadata(path)
                    .map_err(|e| format!("Cannot read image attachment {name}: {e}"))?;
                if !meta.is_file() {
                    return Err(format!("Image attachment {name} is not a regular file."));
                }
                if meta.len() > MAX_IMAGE_ATTACHMENT_BYTES as u64 {
                    return Err(format!(
                        "Image attachment {name} ({}) exceeds the {} limit.",
                        format_byte_size(meta.len()),
                        format_byte_size(MAX_IMAGE_ATTACHMENT_BYTES as u64),
                    ));
                }
                let file = fs::File::open(path)
                    .map_err(|e| format!("Cannot read image attachment {name}: {e}"))?;
                let mut data = Vec::new();
                file.take((MAX_IMAGE_ATTACHMENT_BYTES + 1) as u64)
                    .read_to_end(&mut data)
                    .map_err(|e| format!("Cannot read image attachment {name}: {e}"))?;
                if data.len() > MAX_IMAGE_ATTACHMENT_BYTES {
                    return Err(format!(
                        "Image attachment {name} exceeds the {} limit.",
                        format_byte_size(MAX_IMAGE_ATTACHMENT_BYTES as u64),
                    ));
                }
                Ok(PromptPart::Image {
                    name: name.clone(),
                    mime_type: mime_type
                        .clone()
                        .unwrap_or_else(|| "application/octet-stream".into()),
                    data,
                    uri: Some(path_to_file_uri(path)),
                })
            }
            Self::File {
                path,
                name,
                is_image: false,
                mime_type,
                ..
            } => Ok(PromptPart::File {
                path: path.clone(),
                name: name.clone(),
                mime_type: mime_type.clone(),
            }),
            Self::ClipboardImage {
                name,
                mime_type,
                png_bytes,
                ..
            } => Ok(PromptPart::Image {
                name: name.clone(),
                mime_type: mime_type.clone(),
                data: png_bytes.clone(),
                uri: None,
            }),
        }
    }

    pub fn to_saved_attachment(&self) -> SavedAttachment {
        match self {
            Self::File {
                path,
                name,
                is_image,
                mime_type,
                bytes,
            } => SavedAttachment {
                name: name.clone(),
                kind: if *is_image {
                    AttachmentKind::Image
                } else {
                    AttachmentKind::File
                },
                path: Some(path.display().to_string()),
                mime_type: mime_type.clone(),
                bytes: *bytes,
            },
            Self::ClipboardImage {
                name,
                mime_type,
                png_bytes,
                ..
            } => SavedAttachment {
                name: name.clone(),
                kind: AttachmentKind::Image,
                path: None,
                mime_type: Some(mime_type.clone()),
                bytes: Some(png_bytes.len() as u64),
            },
        }
    }
}

pub(super) struct Conversation {
    pub id: usize,
    pub session: Session,
    pub normalized_cwd: PathBuf,
    pub last_error: Option<String>,
    pub draft: TextEdit,
    pub attachments: Vec<ComposerAttachment>,
    pub pending_attachments_backup: Option<Vec<ComposerAttachment>>,
    pub transcript: Rc<Transcript>,
    pub rows: Vec<Row>,
    pub unread: bool,
    pub stderr_expanded: bool,
    expanded: HashMap<u64, bool>,
    logs: HashMap<u64, (String, Rc<Log>)>,
    stderr_log: Option<(String, Rc<Log>)>,
    permission_log: Option<(String, Rc<Log>)>,
    permission_preview_collapsed: Option<Value>,
}

impl Conversation {
    pub fn new(id: usize, session: Session) -> Self {
        let mut result = Self {
            id,
            normalized_cwd: crate::storage::normalize_path(&session.history.cwd),
            last_error: None,
            session,
            draft: TextEdit::default(),
            attachments: Vec::new(),
            pending_attachments_backup: None,
            transcript: Transcript::new(id as u64 + 1),
            rows: vec![],
            unread: false,
            stderr_expanded: false,
            expanded: HashMap::new(),
            logs: HashMap::new(),
            stderr_log: None,
            permission_log: None,
            permission_preview_collapsed: None,
        };
        result.project();
        result
    }

    pub fn is_blank_draft(&self) -> bool {
        self.session.phase == Phase::Draft
            && !self.session.is_persisted()
            && self.session.history.auto_title
            && self.draft.text.trim().is_empty()
            && self.attachments.is_empty()
    }

    pub fn restore_failed_submission(&mut self) {
        let Some(failed) = self.session.take_failed_submission() else {
            return;
        };
        if !failed.text.is_empty() {
            let mut text = failed.text;
            if !self.draft.text.is_empty() {
                text.push_str("\n\n");
                text.push_str(&self.draft.text);
            }
            self.draft = TextEdit::new(&text);
        }
        if let Some(mut previous) = self.pending_attachments_backup.take() {
            self.attachments.retain(|a| {
                a.canonical_path().is_none_or(|path| {
                    !previous
                        .iter()
                        .any(|old| old.canonical_path() == Some(path))
                })
            });
            previous.append(&mut self.attachments);
            self.attachments = previous;
        }
    }

    pub fn status(&self) -> &'static str {
        if !self.session.requests.is_empty() {
            return "Needs permission";
        }
        match self.session.phase {
            Phase::Draft => "Draft",
            Phase::Saved => "Saved",
            Phase::Connecting => "Connecting…",
            Phase::Ready => "Ready",
            Phase::Running => "Running",
            Phase::Stopping => "Stopping…",
            Phase::Disconnected { .. } => "Disconnected",
        }
    }

    pub fn sidebar_status(&self) -> &'static str {
        match self.status_kind() {
            SessionStatus::NeedsPermission => "Needs permission",
            SessionStatus::Running => match self.session.phase {
                Phase::Stopping => "Stopping…",
                _ => "Running",
            },
            SessionStatus::Connecting => "Connecting…",
            SessionStatus::Error => "Error",
            SessionStatus::Unread => "Completed",
            SessionStatus::Ready => "Ready",
            SessionStatus::Disconnected => "Disconnected",
            SessionStatus::Draft => "Draft",
            SessionStatus::Saved => "Saved",
        }
    }

    pub fn status_kind(&self) -> SessionStatus {
        if !self.session.requests.is_empty() {
            return SessionStatus::NeedsPermission;
        }
        match self.session.phase {
            Phase::Draft => SessionStatus::Draft,
            Phase::Connecting => SessionStatus::Connecting,
            Phase::Running | Phase::Stopping => SessionStatus::Running,
            Phase::Disconnected { .. } => SessionStatus::Disconnected,
            Phase::Ready | Phase::Saved if self.last_error.is_some() => SessionStatus::Error,
            Phase::Ready | Phase::Saved if self.unread => SessionStatus::Unread,
            Phase::Ready => SessionStatus::Ready,
            Phase::Saved => SessionStatus::Saved,
        }
    }

    pub fn toggle(&mut self, id: u64, open: bool) {
        self.expanded.insert(id, open);
        self.project();
    }

    pub fn toggle_stderr(&mut self) {
        self.stderr_expanded = !self.stderr_expanded;
        self.sync_aux_logs();
    }

    pub fn stderr_log(&self) -> Option<&Rc<Log>> {
        self.stderr_log.as_ref().map(|(_, log)| log)
    }

    pub fn permission_log(&self) -> Option<&Rc<Log>> {
        self.permission_log.as_ref().map(|(_, log)| log)
    }

    pub fn is_permission_preview_open(&self) -> bool {
        self.session
            .requests
            .front()
            .is_some_and(|req| self.permission_preview_collapsed.as_ref() != Some(&req.id))
    }

    pub fn toggle_permission_preview(&mut self) {
        let Some(id) = self.session.requests.front().map(|req| req.id.clone()) else {
            self.permission_preview_collapsed = None;
            return;
        };
        if self.permission_preview_collapsed.as_ref() == Some(&id) {
            self.permission_preview_collapsed = None;
        } else {
            self.permission_preview_collapsed = Some(id);
        }
        self.sync_aux_logs();
    }

    pub fn sync_aux_logs(&mut self) {
        match &self.session.phase {
            Phase::Disconnected { stderr, .. } if !stderr.trim().is_empty() => {
                let needs_update = self
                    .stderr_log
                    .as_ref()
                    .is_none_or(|(cached, _)| cached != stderr);
                if needs_update {
                    self.stderr_log = Some((stderr.clone(), Rc::new(Log::new(stderr.clone()))));
                }
            }
            _ => {
                self.stderr_log = None;
                self.stderr_expanded = false;
            }
        }

        if let Some(req) = self.session.requests.front() {
            if self.permission_preview_collapsed.as_ref() != Some(&req.id) {
                self.permission_preview_collapsed = None;
            }
            match format_permission_preview(req) {
                Some(preview) => {
                    let needs_update = self
                        .permission_log
                        .as_ref()
                        .is_none_or(|(cached, _)| *cached != preview);
                    if needs_update {
                        self.permission_log = Some((preview.clone(), Rc::new(Log::new(preview))));
                    }
                }
                None => self.permission_log = None,
            }
        } else {
            self.permission_log = None;
            self.permission_preview_collapsed = None;
        }
    }

    fn is_open(&self, id: u64) -> bool {
        self.expanded.get(&id).copied().unwrap_or(false)
    }

    fn cached_log(&mut self, id: u64, text: String) -> Rc<Log> {
        if let Some((cached, log)) = self.logs.get(&id)
            && *cached == text
        {
            return log.clone();
        }
        let log = Rc::new(Log::new(text.clone()));
        self.logs.insert(id, (text, log.clone()));
        log
    }

    pub fn project(&mut self) {
        self.sync_aux_logs();
        let is_running = matches!(self.session.phase, Phase::Running | Phase::Stopping);
        let len = self.session.history.messages.len();
        let turn_start = if is_running {
            self.session
                .history
                .messages
                .iter()
                .rposition(|m| matches!(m, Message::User(_)))
                .unwrap_or(0)
        } else {
            len
        };
        self.rows.clear();

        let mut i = 0;
        while i < len {
            let is_work = matches!(
                self.session.history.messages[i],
                Message::Tool { .. } | Message::Thought(_)
            );
            if is_work {
                let start = i;
                while i < len {
                    match &self.session.history.messages[i] {
                        Message::Tool { .. } | Message::Thought(_) => {}
                        Message::Plan { entries } if entries.is_empty() => {}
                        _ => break,
                    }
                    i += 1;
                }
                let end = i;
                let closed = end < len || !is_running;
                self.project_work_stretch(start, end, closed, start >= turn_start);
                continue;
            }

            let id = row_id(i, ROW_ITEM);
            match &self.session.history.messages[i] {
                Message::User(msg) => {
                    if msg.attachments.is_empty() {
                        self.rows.push(Row::new(id, Body::User(msg.text.clone())));
                    } else {
                        let attachments = msg
                            .attachments
                            .iter()
                            .map(|att| match att.kind {
                                crate::storage::AttachmentKind::Mention => {
                                    format!("@{}", att.name)
                                }
                                crate::storage::AttachmentKind::Image => {
                                    format!("Image: {}", att.name)
                                }
                                crate::storage::AttachmentKind::File => att.name.clone(),
                            })
                            .collect();
                        self.rows.push(Row::new(
                            id,
                            Body::UserWithAttachments {
                                text: msg.text.clone(),
                                attachments,
                            },
                        ));
                    }
                }
                Message::Assistant(text) => {
                    self.rows.push(Row::new(id, Body::Assistant(text.clone())));
                }
                Message::Plan { entries } if entries.is_empty() => {}
                Message::Plan { entries } => {
                    let expanded = self.is_open(id);
                    let title = tasks_title(entries);
                    let status = plan_status(entries);
                    let tasks: Vec<Task> = if expanded {
                        entries
                            .iter()
                            .map(|entry| Task {
                                text: entry.content.clone(),
                                status: parse_status(&entry.status),
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    self.rows.push(Row::new(
                        id,
                        Body::Disclosure(Disclosure {
                            title,
                            icon: Some(&icons::TASKS),
                            status,
                            expanded,
                            log: None,
                        }),
                    ));
                    if expanded {
                        self.rows.push(Row {
                            id: row_id(i, ROW_DETAIL),
                            depth: 1,
                            body: Body::Tasks(tasks),
                        });
                    }
                }
                Message::Notice(text) => {
                    let status = if text == "cancelled" {
                        Status::Cancelled
                    } else {
                        Status::Paused
                    };
                    let title = if text == "cancelled" {
                        "Turn cancelled".into()
                    } else {
                        "Turn ended".into()
                    };
                    self.rows.push(Row::new(
                        id,
                        Body::Attention {
                            title,
                            text: text.clone(),
                            status,
                        },
                    ));
                }
                Message::TurnEnd {
                    stop_reason,
                    duration_ms,
                } => {
                    if stop_reason != "end_turn" {
                        let status = if stop_reason == "cancelled" {
                            Status::Cancelled
                        } else {
                            Status::Paused
                        };
                        let title = if stop_reason == "cancelled" {
                            "Turn cancelled".into()
                        } else {
                            "Turn ended".into()
                        };
                        let text = match duration_ms.and_then(format_duration_ms) {
                            Some(dur) => format!("{stop_reason} · {dur}"),
                            None => stop_reason.clone(),
                        };
                        self.rows.push(Row::new(
                            id,
                            Body::Attention {
                                title,
                                text,
                                status,
                            },
                        ));
                    }
                }
                Message::Tool { .. } | Message::Thought(_) => unreachable!(),
            }
            i += 1;
        }
    }

    fn project_work_stretch(&mut self, start: usize, end: usize, closed: bool, is_running: bool) {
        let grouped = (start + 1..end)
            .any(|idx| !matches!(self.session.history.messages[idx], Message::Plan { .. }));
        if grouped {
            let group_id = row_id(start, ROW_GROUP);
            let any_child_opened = (start..end).any(|idx| {
                !matches!(self.session.history.messages[idx], Message::Plan { .. })
                    && self.is_open(row_id(idx, ROW_ITEM))
            });
            let any_tool_failed =
                (start..end).any(|idx| is_failed_message(&self.session.history.messages[idx]));
            let expanded = self
                .expanded
                .get(&group_id)
                .copied()
                .unwrap_or(any_child_opened || any_tool_failed);
            let (title, icon) = self.work_group_summary(start, end, closed, is_running);
            let status = self.work_group_status(start, end, is_running);
            self.rows.push(Row::new(
                group_id,
                Body::Disclosure(Disclosure {
                    title,
                    icon: Some(icon),
                    status,
                    expanded,
                    log: None,
                }),
            ));
            if !expanded {
                return;
            }
        }

        let depth = u8::from(grouped);
        for idx in start..end {
            if !matches!(self.session.history.messages[idx], Message::Plan { .. }) {
                self.push_work_item(idx, depth, is_running);
            }
        }
    }

    fn push_work_item(&mut self, idx: usize, depth: u8, is_running: bool) {
        let id = row_id(idx, ROW_ITEM);
        let expanded = self.is_open(id);
        let total = self.session.history.messages.len();
        match &self.session.history.messages[idx] {
            Message::Thought(text) => {
                let active = is_running && idx + 1 == total;
                let title = reasoning_title(text, active);
                let status = if active {
                    Status::Running
                } else {
                    Status::Completed
                };
                let body_text = text.clone();
                self.rows.push(Row {
                    id,
                    depth,
                    body: Body::Disclosure(Disclosure {
                        title,
                        icon: Some(&icons::REASONING),
                        status,
                        expanded,
                        log: None,
                    }),
                });
                if expanded {
                    self.rows.push(Row {
                        id: row_id(idx, ROW_DETAIL),
                        depth: depth.saturating_add(1),
                        body: Body::Reasoning(if body_text.is_empty() {
                            "No reasoning text".into()
                        } else {
                            body_text
                        }),
                    });
                }
            }
            Message::Tool {
                title,
                kind,
                status,
                detail,
                locations,
                content,
                raw_input,
                raw_output,
                exit_code,
                ..
            } => {
                let status = display_tool_status(status, *exit_code, is_running);
                let icon = icons::for_tool_kind(kind.as_deref());
                let display_title =
                    tool_row_title(title, kind.as_deref(), locations, raw_input.as_deref());
                let detail_text = expanded.then(|| {
                    format_tool_detail(
                        status,
                        kind.as_deref(),
                        detail,
                        locations,
                        content,
                        raw_input.as_deref(),
                        raw_output.as_deref(),
                        *exit_code,
                    )
                });
                let log = detail_text.map(|text| self.cached_log(id, text));
                self.rows.push(Row {
                    id,
                    depth,
                    body: Body::Disclosure(Disclosure {
                        title: display_title,
                        icon: Some(icon),
                        status,
                        expanded,
                        log,
                    }),
                });
            }
            _ => unreachable!(),
        }
    }

    fn work_group_status(&self, start: usize, end: usize, is_running: bool) -> Status {
        let total = self.session.history.messages.len();
        let mut best = Status::Completed;
        let rank = |status: Status| match status {
            Status::Failed => 6,
            Status::Running => 5,
            Status::Pending => 4,
            Status::Paused => 3,
            Status::Cancelled => 2,
            Status::Unknown => 1,
            Status::Completed => 0,
        };
        for idx in start..end {
            let status = match &self.session.history.messages[idx] {
                Message::Tool {
                    status, exit_code, ..
                } => display_tool_status(status, *exit_code, is_running),
                Message::Thought(_) => {
                    if is_running && idx + 1 == total {
                        Status::Running
                    } else {
                        Status::Completed
                    }
                }
                _ => Status::Completed,
            };
            if rank(status) > rank(best) {
                best = status;
            }
        }
        best
    }

    fn work_group_summary(
        &self,
        start: usize,
        end: usize,
        closed: bool,
        is_running: bool,
    ) -> (String, &'static Icon) {
        let messages = &self.session.history.messages;
        let total = messages.len();

        if !closed {
            let is_active_idx = |idx: usize| match &messages[idx] {
                Message::Tool {
                    status, exit_code, ..
                } => matches!(
                    tool_status(status, *exit_code),
                    Status::Running | Status::Pending
                ),
                Message::Thought(_) => is_running && idx + 1 == total,
                _ => false,
            };
            let current_idx = (start..end)
                .filter(|&idx| is_active_idx(idx))
                .max_by_key(|&idx| (self.session.message_seq(idx), idx))
                .or_else(|| {
                    (start..end)
                        .filter(|&idx| !matches!(messages[idx], Message::Plan { .. }))
                        .max_by_key(|&idx| (self.session.message_seq(idx), idx))
                })
                .unwrap_or(end - 1);
            return live_member_summary(&messages[current_idx], is_active_idx(current_idx));
        }

        let mut commands = 0usize;
        let mut edit_paths: HashSet<&str> = HashSet::new();
        let mut unspecified_edits = 0usize;
        let mut read_paths: HashSet<&str> = HashSet::new();
        let mut unspecified_reads = 0usize;
        let mut searches = 0usize;
        let mut fetches = 0usize;
        let mut other_tools = 0usize;
        let mut thoughts = 0usize;

        for message in &messages[start..end] {
            match message {
                Message::Thought(_) => thoughts += 1,
                Message::Tool {
                    kind,
                    locations,
                    content,
                    ..
                } => match kind.as_deref() {
                    Some("execute") => commands += 1,
                    Some("edit" | "move" | "delete") => {
                        let mut found_path = false;
                        for loc in locations {
                            edit_paths.insert(loc.path.as_str());
                            found_path = true;
                        }
                        for item in content {
                            if let ToolContent::Diff { path, .. } = item {
                                edit_paths.insert(path.as_str());
                                found_path = true;
                            }
                        }
                        if !found_path {
                            unspecified_edits += 1;
                        }
                    }
                    Some("read") => {
                        if locations.is_empty() {
                            unspecified_reads += 1;
                        } else {
                            for loc in locations {
                                read_paths.insert(loc.path.as_str());
                            }
                        }
                    }
                    Some("search") => searches += 1,
                    Some("fetch") => fetches += 1,
                    _ => other_tools += 1,
                },
                _ => {}
            }
        }

        let edited_files = edit_paths.len() + unspecified_edits;
        let read_files = read_paths.len() + unspecified_reads;

        let mut parts = Vec::new();
        if commands > 0 {
            parts.push(format!(
                "Ran {commands} {}",
                if commands == 1 { "command" } else { "commands" }
            ));
        }
        if edited_files > 0 {
            let verb = if parts.is_empty() { "Edited" } else { "edited" };
            parts.push(format!(
                "{verb} {edited_files} {}",
                if edited_files == 1 { "file" } else { "files" }
            ));
        }
        if read_files > 0 {
            let verb = if parts.is_empty() { "Read" } else { "read" };
            parts.push(format!(
                "{verb} {read_files} {}",
                if read_files == 1 { "file" } else { "files" }
            ));
        }
        if searches > 0 {
            parts.push(format!(
                "{searches} {}",
                if searches == 1 { "search" } else { "searches" }
            ));
        }
        if fetches > 0 {
            let verb = if parts.is_empty() {
                "Fetched"
            } else {
                "fetched"
            };
            parts.push(format!(
                "{verb} {fetches} {}",
                if fetches == 1 {
                    "resource"
                } else {
                    "resources"
                }
            ));
        }
        if other_tools > 0 {
            parts.push(format!(
                "{other_tools} {}",
                if other_tools == 1 {
                    "tool call"
                } else {
                    "tool calls"
                }
            ));
        }

        let title = if !parts.is_empty() {
            join_clauses(&parts)
        } else if thoughts > 0 {
            format!(
                "{thoughts} {}",
                if thoughts == 1 {
                    "reasoning step"
                } else {
                    "reasoning steps"
                }
            )
        } else {
            "Work finished".into()
        };

        (title, &icons::LAYERS)
    }
}

fn join_clauses(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        [head @ .., last] => format!("{}, and {last}", head.join(", ")),
    }
}

fn live_member_summary(message: &Message, active: bool) -> (String, &'static Icon) {
    match message {
        Message::Thought(text) => (reasoning_title(text, active), &icons::REASONING),
        Message::Tool {
            title,
            kind,
            locations,
            content,
            raw_input,
            ..
        } => {
            let icon = icons::for_tool_kind(kind.as_deref());
            let summary = match kind.as_deref() {
                Some("execute") => {
                    let cmd = extract_command(raw_input.as_deref());
                    let cmd = cmd.as_deref().unwrap_or(title.as_str());
                    let exe = lexical_command_executable(cmd);
                    if active {
                        format!("Running {exe}")
                    } else {
                        format!("Ran {exe}")
                    }
                }
                Some("edit" | "move" | "delete") => {
                    let mut paths: HashSet<&str> =
                        locations.iter().map(|l| l.path.as_str()).collect();
                    for item in content {
                        if let ToolContent::Diff { path, .. } = item {
                            paths.insert(path.as_str());
                        }
                    }
                    let count = paths.len().max(1);
                    let verb = if active { "Editing" } else { "Edited" };
                    format!(
                        "{verb} {count} {}",
                        if count == 1 { "file" } else { "files" }
                    )
                }
                Some("read") => {
                    let target = locations
                        .first()
                        .map(|l| basename(&l.path))
                        .unwrap_or(title.as_str());
                    let target = single_line(target);
                    if active {
                        format!("Reading {target}")
                    } else {
                        format!("Read {target}")
                    }
                }
                Some("search") => {
                    let cleaned = single_line(title);
                    if !cleaned.is_empty() && cleaned != "Search" {
                        cleaned
                    } else if active {
                        "Searching…".into()
                    } else {
                        "Search finished".into()
                    }
                }
                Some("fetch") => {
                    let cleaned = single_line(title);
                    if !cleaned.is_empty() && cleaned != "Fetch" {
                        cleaned
                    } else if active {
                        "Fetching…".into()
                    } else {
                        "Fetch finished".into()
                    }
                }
                _ => {
                    let cleaned = single_line(title);
                    if !cleaned.is_empty() {
                        cleaned
                    } else if active {
                        "Working…".into()
                    } else {
                        "Work finished".into()
                    }
                }
            };
            (summary, icon)
        }
        _ => ("Working…".into(), &icons::LAYERS),
    }
}

fn is_failed_message(message: &Message) -> bool {
    match message {
        Message::Tool {
            status, exit_code, ..
        } => tool_status(status, *exit_code) == Status::Failed,
        _ => false,
    }
}

fn parse_status(raw: &str) -> Status {
    match raw {
        "completed" => Status::Completed,
        "failed" | "error" => Status::Failed,
        "in_progress" | "inProgress" | "running" => Status::Running,
        "pending" | "ready" => Status::Pending,
        "paused" => Status::Paused,
        "cancelled" | "canceled" | "interrupted" => Status::Cancelled,
        _ => Status::Unknown,
    }
}

fn display_tool_status(status: &str, exit_code: Option<i64>, is_running: bool) -> Status {
    match tool_status(status, exit_code) {
        Status::Running | Status::Pending if !is_running => Status::Cancelled,
        status => status,
    }
}

fn tool_status(status: &str, exit_code: Option<i64>) -> Status {
    let parsed = parse_status(status);
    if exit_code.is_some_and(|code| code != 0) && parsed == Status::Completed {
        Status::Failed
    } else {
        parsed
    }
}

fn plan_status(entries: &[PlanEntry]) -> Status {
    if entries
        .iter()
        .any(|e| parse_status(&e.status) == Status::Failed)
    {
        Status::Failed
    } else if entries
        .iter()
        .any(|e| parse_status(&e.status) == Status::Running)
    {
        Status::Running
    } else if entries
        .iter()
        .any(|e| parse_status(&e.status) == Status::Pending)
    {
        Status::Pending
    } else if entries.is_empty() {
        Status::Completed
    } else if entries
        .iter()
        .any(|e| parse_status(&e.status) == Status::Cancelled)
    {
        Status::Cancelled
    } else if entries
        .iter()
        .any(|e| parse_status(&e.status) == Status::Unknown)
    {
        Status::Unknown
    } else {
        Status::Completed
    }
}

fn tasks_title(entries: &[PlanEntry]) -> String {
    let done = entries
        .iter()
        .filter(|e| parse_status(&e.status) == Status::Completed)
        .count();
    let current = entries
        .iter()
        .find(|e| parse_status(&e.status) == Status::Running)
        .or_else(|| {
            entries
                .iter()
                .find(|e| parse_status(&e.status) == Status::Pending)
        })
        .map(|e| single_line(&e.content))
        .filter(|s| !s.is_empty());

    match current {
        Some(active) => format!("Tasks {done}/{} · {active}", entries.len()),
        None => format!("Tasks {done}/{}", entries.len()),
    }
}

fn reasoning_title(text: &str, active: bool) -> String {
    let trimmed = text.trim();
    let first_line = trimmed.split('\n').next().unwrap_or("").trim();
    if first_line.starts_with("**")
        && first_line.ends_with("**")
        && first_line.len() > 4
        && let Some(title) = short_reasoning_heading(first_line)
    {
        return title;
    }
    let hashes = first_line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &first_line[hashes..];
        if rest.starts_with(char::is_whitespace)
            && let Some(title) = short_reasoning_heading(rest)
        {
            return title;
        }
    }
    if active {
        "Thinking…".into()
    } else {
        "Reasoning".into()
    }
}

fn short_reasoning_heading(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if s.starts_with("**") && s.ends_with("**") && s.len() > 4 {
        s = s[2..s.len() - 2].trim();
    }
    if s.is_empty() || s.chars().count() > 110 || s.contains('\n') {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "reasoning" | "thought" | "thinking" | "thinking..." | "thinking…"
    ) {
        return None;
    }
    Some(s.to_owned())
}

fn tool_row_title(
    title: &str,
    kind: Option<&str>,
    locations: &[ToolLocation],
    raw_input: Option<&str>,
) -> String {
    let cleaned = single_line(title);
    if !cleaned.is_empty() && cleaned != "Tool" && cleaned != "Command" {
        return cleaned;
    }
    if kind == Some("execute")
        && let Some(cmd) = extract_command(raw_input)
    {
        let cmd = single_line(&cmd);
        if !cmd.is_empty() {
            return cmd;
        }
    }
    if !locations.is_empty() {
        let paths: Vec<String> = locations.iter().map(format_location).collect();
        return paths.join(", ");
    }
    if !cleaned.is_empty() {
        cleaned
    } else {
        "Tool".into()
    }
}

fn format_location(loc: &ToolLocation) -> String {
    match loc.line {
        Some(line) => format!("{}:{line}", loc.path),
        None => loc.path.clone(),
    }
}

pub(super) fn permission_kind_label(kind: Option<&str>) -> Option<&str> {
    match kind {
        Some("execute") => Some("Command"),
        Some("edit") => Some("Edit"),
        Some("delete") => Some("Delete"),
        Some("move") => Some("Move"),
        Some("read") => Some("Read"),
        Some("search") => Some("Search"),
        Some("fetch") => Some("Fetch"),
        Some("think") => Some("Think"),
        Some(other) if !other.trim().is_empty() => Some(other),
        _ => None,
    }
}

pub(super) fn format_permission_preview(request: &Permission) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();

    if !request.locations.is_empty() {
        let lines: Vec<String> = request
            .locations
            .iter()
            .map(|loc| match loc.line {
                Some(line) => format!("{}:{line}", loc.path),
                None => loc.path.clone(),
            })
            .collect();
        sections.push(format!("LOCATIONS\n{}", lines.join("\n")));
    }

    if let Some(input) = request.raw_input.as_deref()
        && !input.trim().is_empty()
    {
        let is_exec = request.kind.as_deref() == Some("execute");
        let single_cmd = is_exec
            .then(|| extract_single_command_input(input))
            .flatten();
        let display_input = single_cmd.as_deref().unwrap_or(input);
        let heading = if is_exec { "COMMAND" } else { "INPUT" };
        sections.push(format!("{heading}\n{display_input}"));
    }

    let mut diff_blocks = Vec::new();
    let mut text_blocks = Vec::new();
    let mut terminal_blocks = Vec::new();
    for item in &request.content {
        match item {
            acp::ToolContent::Diff {
                path,
                old_text,
                new_text,
            } => {
                diff_blocks.push(format_unified_diff(path, old_text.as_deref(), new_text));
            }
            acp::ToolContent::Text(text) => {
                if !text.trim().is_empty() {
                    text_blocks.push(text.as_str());
                }
            }
            acp::ToolContent::Terminal(id) => {
                terminal_blocks.push(format!("Terminal: {id}"));
            }
        }
    }

    if !diff_blocks.is_empty() {
        sections.push(format!("DIFF\n{}", diff_blocks.join("\n\n")));
    }
    if !text_blocks.is_empty() {
        sections.push(format!("DETAILS\n{}", text_blocks.join("\n")));
    }
    if !terminal_blocks.is_empty() {
        sections.push(terminal_blocks.join("\n"));
    }

    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn format_tool_detail(
    status: Status,
    kind: Option<&str>,
    legacy_detail: &str,
    locations: &[ToolLocation],
    content: &[ToolContent],
    raw_input: Option<&str>,
    raw_output: Option<&str>,
    exit_code: Option<i64>,
) -> String {
    let mut sections: Vec<String> = Vec::new();

    if !locations.is_empty() {
        let lines: Vec<String> = locations.iter().map(format_location).collect();
        sections.push(format!("LOCATIONS\n{}", lines.join("\n")));
    }

    if let Some(input) = raw_input
        && !input.trim().is_empty()
    {
        let single_cmd = (kind == Some("execute"))
            .then(|| extract_single_command_input(input))
            .flatten();
        let display_input = single_cmd.as_deref().unwrap_or(input);
        sections.push(format!("INPUT\n{display_input}"));
    }

    let mut text_blocks = Vec::new();
    let mut diff_blocks = Vec::new();
    let mut terminal_blocks = Vec::new();
    for item in content {
        match item {
            ToolContent::Text { text } => {
                if !text.is_empty() {
                    text_blocks.push(text.as_str());
                }
            }
            ToolContent::Diff {
                path,
                old_text,
                new_text,
            } => {
                diff_blocks.push(format_unified_diff(path, old_text.as_deref(), new_text));
            }
            ToolContent::Terminal { id } => {
                terminal_blocks.push(format!("Terminal: {id}"));
            }
        }
    }

    if !diff_blocks.is_empty() {
        sections.push(format!("DIFF\n{}", diff_blocks.join("\n\n")));
    }

    if !text_blocks.is_empty() {
        sections.push(format!("OUTPUT\n{}", text_blocks.join("\n")));
    } else if let Some(output) = raw_output
        && !output.trim().is_empty()
    {
        sections.push(format!("OUTPUT\n{output}"));
    }

    if !terminal_blocks.is_empty() {
        sections.push(terminal_blocks.join("\n"));
    }

    if let Some(code) = exit_code
        && code != 0
    {
        sections.push(format!("EXIT CODE\n{code}"));
    }

    if sections.is_empty() {
        if !legacy_detail.is_empty() {
            return legacy_detail.to_owned();
        }
        return match status {
            Status::Running | Status::Pending => "Waiting for output…".into(),
            _ => "No output".into(),
        };
    }

    sections.join("\n\n")
}

pub(super) fn format_unified_diff(path: &str, old_text: Option<&str>, new_text: &str) -> String {
    let old_header = match old_text {
        Some(_) => format!("--- a/{path}"),
        None => "--- /dev/null".into(),
    };
    let new_header = format!("+++ b/{path}");
    let new_lines = split_lines(new_text);

    let Some(old_str) = old_text else {
        if new_lines.is_empty() {
            return format!("{old_header}\n{new_header}\n@@ -0,0 +0,0 @@");
        }
        let mut out = format!(
            "{old_header}\n{new_header}\n@@ -0,0 +1,{} @@",
            new_lines.len()
        );
        for line in new_lines {
            out.push_str("\n+");
            out.push_str(line);
        }
        return out;
    };

    let old_lines = split_lines(old_str);
    if old_lines == new_lines {
        return format!("{old_header}\n{new_header}\n(no changes)");
    }

    // Trim shared prefix and suffix so typical edits stay tiny before LCS.
    let prefix = old_lines
        .iter()
        .zip(&new_lines)
        .take_while(|(a, b)| a == b)
        .count();
    let max_suffix = (old_lines.len() - prefix).min(new_lines.len() - prefix);
    let suffix = old_lines[prefix..]
        .iter()
        .rev()
        .zip(new_lines[prefix..].iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();

    let mid_old = &old_lines[prefix..old_lines.len() - suffix];
    let mid_new = &new_lines[prefix..new_lines.len() - suffix];

    #[derive(Clone, Copy)]
    enum DiffOp<'a> {
        Equal(&'a str),
        Delete(&'a str),
        Insert(&'a str),
    }

    let mut ops = Vec::with_capacity(old_lines.len() + new_lines.len());
    for line in &old_lines[..prefix] {
        ops.push(DiffOp::Equal(line));
    }

    if mid_old.len().saturating_mul(mid_new.len()) <= MAX_LCS_CELLS {
        let rows = mid_old.len() + 1;
        let cols = mid_new.len() + 1;
        let mut dp = vec![0u32; rows * cols];
        for i in (0..mid_old.len()).rev() {
            for j in (0..mid_new.len()).rev() {
                dp[i * cols + j] = if mid_old[i] == mid_new[j] {
                    dp[(i + 1) * cols + (j + 1)] + 1
                } else {
                    dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < mid_old.len() && j < mid_new.len() {
            if mid_old[i] == mid_new[j] {
                ops.push(DiffOp::Equal(mid_old[i]));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(DiffOp::Delete(mid_old[i]));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(mid_new[j]));
                j += 1;
            }
        }
        while i < mid_old.len() {
            ops.push(DiffOp::Delete(mid_old[i]));
            i += 1;
        }
        while j < mid_new.len() {
            ops.push(DiffOp::Insert(mid_new[j]));
            j += 1;
        }
    } else {
        for line in mid_old {
            ops.push(DiffOp::Delete(line));
        }
        for line in mid_new {
            ops.push(DiffOp::Insert(line));
        }
    }

    for line in &old_lines[old_lines.len() - suffix..] {
        ops.push(DiffOp::Equal(line));
    }

    // Group changed ops into unified hunks with context lines.
    let change_indices: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(idx, op)| (!matches!(op, DiffOp::Equal(_))).then_some(idx))
        .collect();

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for idx in change_indices {
        let start = idx.saturating_sub(DIFF_CONTEXT_LINES);
        let end = (idx + DIFF_CONTEXT_LINES + 1).min(ops.len());
        if let Some(last) = ranges.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            ranges.push((start, end));
        }
    }

    let mut out = format!("{old_header}\n{new_header}");
    for (start, end) in ranges {
        let old_before = ops[..start]
            .iter()
            .filter(|op| matches!(op, DiffOp::Equal(_) | DiffOp::Delete(_)))
            .count();
        let new_before = ops[..start]
            .iter()
            .filter(|op| matches!(op, DiffOp::Equal(_) | DiffOp::Insert(_)))
            .count();
        let old_count = ops[start..end]
            .iter()
            .filter(|op| matches!(op, DiffOp::Equal(_) | DiffOp::Delete(_)))
            .count();
        let new_count = ops[start..end]
            .iter()
            .filter(|op| matches!(op, DiffOp::Equal(_) | DiffOp::Insert(_)))
            .count();
        let old_start = if old_count == 0 {
            old_before
        } else {
            old_before + 1
        };
        let new_start = if new_count == 0 {
            new_before
        } else {
            new_before + 1
        };
        out.push_str(&format!(
            "\n@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        ));
        for op in &ops[start..end] {
            match op {
                DiffOp::Equal(line) => {
                    out.push_str("\n ");
                    out.push_str(line);
                }
                DiffOp::Delete(line) => {
                    out.push_str("\n-");
                    out.push_str(line);
                }
                DiffOp::Insert(line) => {
                    out.push_str("\n+");
                    out.push_str(line);
                }
            }
        }
    }
    out
}

fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    text.lines().collect()
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format_duration_ms(ms: u64) -> Option<String> {
    let total = (ms + 500) / 1000;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        if minutes > 0 {
            Some(format!("{hours}h {minutes}m"))
        } else {
            Some(format!("{hours}h"))
        }
    } else if minutes > 0 {
        if secs > 0 {
            Some(format!("{minutes}m {secs}s"))
        } else {
            Some(format!("{minutes}m"))
        }
    } else {
        Some(format!("{secs}s"))
    }
}

fn command_from_value(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) if !items.is_empty() => {
            let mut parts = Vec::new();
            for item in items {
                let arg = item.as_str()?;
                if !arg.is_empty()
                    && arg
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c))
                {
                    parts.push(arg.to_owned());
                } else {
                    parts.push(format!("'{}'", arg.replace('\'', "'\\''")));
                }
            }
            Some(parts.join(" "))
        }
        _ => None,
    }
}

fn extract_command(raw_input: Option<&str>) -> Option<String> {
    let raw = raw_input?.trim();
    if raw.is_empty() {
        return None;
    }
    if !raw.starts_with('{') {
        return Some(raw.to_owned());
    }
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let obj = parsed.as_object()?;
    obj.get("command")
        .or_else(|| obj.get("cmd"))
        .and_then(command_from_value)
}

fn extract_single_command_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') {
        return Some(trimmed.to_owned());
    }
    let parsed: Value = serde_json::from_str(trimmed).ok()?;
    let obj = parsed.as_object()?;
    if obj.len() != 1 {
        return None;
    }
    obj.get("command")
        .or_else(|| obj.get("cmd"))
        .and_then(command_from_value)
}

fn lexical_command_executable(command: &str) -> String {
    let mut current = command.to_owned();
    let mut fallback = "command".to_owned();

    for _ in 0..5 {
        let words = split_shell_words(&current);
        let mut idx = 0;
        while idx < words.len() && is_env_assignment(&words[idx]) {
            idx += 1;
        }
        if idx >= words.len() {
            return fallback;
        }
        let mut name = basename(&words[idx]);
        if name == "env" {
            idx += 1;
            while idx < words.len() && (words[idx] == "--" || is_env_assignment(&words[idx])) {
                idx += 1;
            }
            if idx >= words.len() {
                return fallback;
            }
            name = basename(&words[idx]);
        }
        if matches!(name, "bash" | "sh" | "zsh" | "dash" | "ksh" | "fish") {
            fallback = name.to_owned();
            let mut unwrapped = false;
            let mut j = idx + 1;
            while j + 1 < words.len() {
                let w = &words[j];
                if w == "--command"
                    || (w.starts_with('-') && !w.starts_with("--") && w.contains('c'))
                {
                    current = words[j + 1].clone();
                    unwrapped = true;
                    break;
                }
                j += 1;
            }
            if unwrapped {
                continue;
            }
        }
        if matches!(
            name,
            "for" | "if" | "while" | "until" | "case" | "function" | "{" | "("
        ) || name.is_empty()
        {
            return fallback;
        }
        return name.to_owned();
    }
    fallback
}

fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

fn is_env_assignment(word: &str) -> bool {
    let Some((key, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn split_shell_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
        } else if ch == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}
