use std::collections::{HashMap, HashSet};

use super::model::{
    ConversationItem, ExecutionStatus, ItemKind, ResponseRecord, TaskStep, ThreadSnapshot,
    lexical_command_executable,
};

/// Visibility policies defined in `06-grouping-and-visibility.md` and `08-presentation-defaults.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VisibilityMode {
    #[default]
    AllActivity,
    RunningAndFailedTools,
    NoTools,
    AnswersOnly,
}

impl VisibilityMode {
    pub const ALL: [Self; 4] = [
        Self::AllActivity,
        Self::RunningAndFailedTools,
        Self::NoTools,
        Self::AnswersOnly,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AllActivity => "All activity",
            Self::RunningAndFailedTools => "Running and failed tools",
            Self::NoTools => "No tools",
            Self::AnswersOnly => "Answers only",
        }
    }
}

/// Presentation policy choices owned by the host shell (`08-presentation-defaults.md`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentationOptions {
    pub visibility: VisibilityMode,
    pub group_work: bool,
    pub group_tasks: bool,
    pub expand_tools_initially: bool,
    pub fold_completed_responses: bool,
}

impl Default for PresentationOptions {
    fn default() -> Self {
        Self {
            visibility: VisibilityMode::AllActivity,
            group_work: true,
            group_tasks: true,
            expand_tools_initially: false,
            fold_completed_responses: false,
        }
    }
}

/// Semantic icon role for `ActivityHeader` and disclosure rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivityIconKind {
    Command,
    Edit,
    Tool,
    Reasoning,
    Tasks,
    WorkGroup,
    ResponseFold,
    Attention,
}

/// One projected row in reading order. Disclosures expand into indented sibling rows.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectedRow {
    pub id: String,
    pub response_id: String,
    pub depth: u8,
    /// Enclosing disclosure IDs from innermost to outermost, used for anchor fallback.
    pub parent_disclosures: Vec<String>,
    pub kind: ProjectedRowKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProjectedRowKind {
    UserMessage {
        text: String,
    },
    AssistantMessage {
        text: String,
        is_final: bool,
    },
    Attention {
        title: String,
        text: String,
        status: ExecutionStatus,
    },
    ResponseFoldHeader {
        fold_id: String,
        title: String,
        live: bool,
        expanded: bool,
    },
    WorkGroupHeader {
        group_id: String,
        title: String,
        icon: ActivityIconKind,
        status: ExecutionStatus,
        expanded: bool,
    },
    ActivityHeader {
        item_id: String,
        kind: ItemKind,
        icon: ActivityIconKind,
        title: String,
        status: ExecutionStatus,
        expanded: bool,
    },
    ReasoningDetail {
        item_id: String,
        text: String,
    },
    TasksDetail {
        item_id: String,
        steps: Vec<TaskStep>,
    },
    ToolDetail {
        item_id: String,
        kind: ItemKind,
        full_title: String,
    },
}

impl ProjectedRowKind {
    pub fn is_prose(&self) -> bool {
        matches!(
            self,
            Self::UserMessage { .. } | Self::AssistantMessage { .. }
        )
    }

    pub fn is_activity_or_disclosure(&self) -> bool {
        matches!(
            self,
            Self::ResponseFoldHeader { .. }
                | Self::WorkGroupHeader { .. }
                | Self::ActivityHeader { .. }
                | Self::ReasoningDetail { .. }
                | Self::TasksDetail { .. }
                | Self::ToolDetail { .. }
        )
    }

    pub fn is_detail(&self) -> bool {
        matches!(
            self,
            Self::ReasoningDetail { .. } | Self::TasksDetail { .. } | Self::ToolDetail { .. }
        )
    }
}

/// Projects retained conversation records into flat, keyed rows without mutating source state.
pub fn project_thread(
    snapshot: &ThreadSnapshot,
    options: &PresentationOptions,
    expanded_map: &HashMap<String, bool>,
) -> Vec<ProjectedRow> {
    let mut rows = Vec::new();
    for response in &snapshot.responses {
        project_response(response, options, expanded_map, &mut rows);
    }
    rows
}

fn project_response(
    response: &ResponseRecord,
    options: &PresentationOptions,
    expanded_map: &HashMap<String, bool>,
    out: &mut Vec<ProjectedRow>,
) {
    // Metadata records remain retained in `response.items` but never project as visible cards.
    let retained: Vec<&ConversationItem> = response
        .items
        .iter()
        .filter(|item| item.kind != ItemKind::Metadata)
        .collect();

    let settled = response.is_settled();
    let confirmed_final = response.final_id.as_deref().filter(|final_id| {
        retained
            .iter()
            .any(|item| item.id == *final_id && item.kind == ItemKind::Assistant)
    });

    let answers_only = options.visibility == VisibilityMode::AnswersOnly;
    let should_fold_settled =
        (options.fold_completed_responses || answers_only) && settled && confirmed_final.is_some();
    let should_fold_live = answers_only && !settled;

    if should_fold_live {
        project_live_answers_only(response, &retained, options, expanded_map, out);
        return;
    }

    if should_fold_settled {
        let final_id = confirmed_final.expect("checked above");
        project_settled_fold(response, &retained, final_id, options, expanded_map, out);
        return;
    }

    // Standard projection (including settled responses without a confirmed final answer,
    // which must remain visible even when folding or Answers only is selected).
    project_sequence_slice(
        response,
        &retained,
        0,
        &[],
        settled,
        options,
        expanded_map,
        out,
    );
}

fn project_live_answers_only(
    response: &ResponseRecord,
    retained: &[&ConversationItem],
    options: &PresentationOptions,
    expanded_map: &HashMap<String, bool>,
    out: &mut Vec<ProjectedRow>,
) {
    let fold_id = format!("fold:{}", response.id);
    let mut leading_users = Vec::new();
    let mut inside = Vec::new();
    let mut protected = Vec::new();

    for &item in retained {
        if item.kind == ItemKind::User && inside.is_empty() && protected.is_empty() {
            leading_users.push(item);
        } else if is_protected_from_fold(item, options) {
            protected.push(item);
        } else {
            inside.push(item);
        }
    }

    for user in leading_users {
        push_item(response, user, 0, &[], options, expanded_map, out);
    }

    let has_tools_or_tasks = retained
        .iter()
        .any(|item| item.kind.is_tool() || item.kind == ItemKind::Tasks);
    let label = if has_tools_or_tasks {
        "Working…"
    } else {
        "Thinking…"
    };

    let any_child_opened = inside
        .iter()
        .any(|item| is_item_expanded(item, options, expanded_map));
    let expanded = expanded_map
        .get(&fold_id)
        .copied()
        .unwrap_or(any_child_opened);

    out.push(ProjectedRow {
        id: fold_id.clone(),
        response_id: response.id.clone(),
        depth: 0,
        parent_disclosures: Vec::new(),
        kind: ProjectedRowKind::ResponseFoldHeader {
            fold_id: fold_id.clone(),
            title: label.to_owned(),
            live: true,
            expanded,
        },
    });

    if expanded && !inside.is_empty() {
        let parents = vec![fold_id];
        project_sequence_slice(
            response,
            &inside,
            1,
            &parents,
            false,
            options,
            expanded_map,
            out,
        );
    }

    if !protected.is_empty() {
        project_sequence_slice(
            response,
            &protected,
            0,
            &[],
            false,
            options,
            expanded_map,
            out,
        );
    }
}

fn project_settled_fold(
    response: &ResponseRecord,
    retained: &[&ConversationItem],
    final_id: &str,
    options: &PresentationOptions,
    expanded_map: &HashMap<String, bool>,
    out: &mut Vec<ProjectedRow>,
) {
    // Partition items while preserving semantic order:
    // leading user messages stay before the fold; earlier non-protected items enter the fold;
    // protected items (attention, eligible failed tools, later user messages) stay outside;
    // the confirmed final assistant message stays outside and below the fold.
    let mut before_fold = Vec::new();
    let mut folded_items = Vec::new();
    let mut outside_after_fold = Vec::new();
    let mut final_item: Option<&ConversationItem> = None;

    for &item in retained {
        if item.id == final_id {
            final_item = Some(item);
        } else if item.kind == ItemKind::User && folded_items.is_empty() {
            before_fold.push(item);
        } else if is_protected_from_fold(item, options) || item.kind == ItemKind::User {
            outside_after_fold.push(item);
        } else {
            folded_items.push(item);
        }
    }

    for user in before_fold {
        push_item(response, user, 0, &[], options, expanded_map, out);
    }

    // Check whether the fold actually contains eligible visible content.
    let mut fold_preview = Vec::new();
    let fold_id = format!("fold:{}", response.id);
    let fold_parents = vec![fold_id.clone()];
    project_sequence_slice(
        response,
        &folded_items,
        1,
        &fold_parents,
        true,
        options,
        expanded_map,
        &mut fold_preview,
    );

    if !fold_preview.is_empty() {
        let has_tools_or_tasks = folded_items
            .iter()
            .any(|item| item.kind.is_tool() || item.kind == ItemKind::Tasks);
        let title = response_fold_label(has_tools_or_tasks, response.duration_secs);
        let any_child_opened = folded_items.iter().any(|item| {
            item_eligible(item, options) && is_item_expanded(item, options, expanded_map)
        });
        let expanded = expanded_map
            .get(&fold_id)
            .copied()
            .unwrap_or(any_child_opened);

        out.push(ProjectedRow {
            id: fold_id.clone(),
            response_id: response.id.clone(),
            depth: 0,
            parent_disclosures: Vec::new(),
            kind: ProjectedRowKind::ResponseFoldHeader {
                fold_id,
                title,
                live: false,
                expanded,
            },
        });

        if expanded {
            out.extend(fold_preview);
        }
    }

    if !outside_after_fold.is_empty() {
        project_sequence_slice(
            response,
            &outside_after_fold,
            0,
            &[],
            true,
            options,
            expanded_map,
            out,
        );
    }

    if let Some(final_msg) = final_item {
        push_item(response, final_msg, 0, &[], options, expanded_map, out);
    }
}

fn is_protected_from_fold(item: &ConversationItem, options: &PresentationOptions) -> bool {
    if item.kind == ItemKind::Attention {
        return true;
    }
    item.kind.is_tool() && item.is_failed() && item_eligible(item, options)
}

#[allow(clippy::too_many_arguments)]
fn project_sequence_slice(
    response: &ResponseRecord,
    items: &[&ConversationItem],
    depth: u8,
    parents: &[String],
    response_settled: bool,
    options: &PresentationOptions,
    expanded_map: &HashMap<String, bool>,
    out: &mut Vec<ProjectedRow>,
) {
    // Establish semantic work-sequence boundaries from retained items BEFORE visibility filtering.
    // Prose, attention items, and response boundaries always close a sequence.
    let mut seq: Vec<&ConversationItem> = Vec::new();

    for &item in items {
        if item.kind.is_work(options.group_tasks) {
            seq.push(item);
        } else {
            if !seq.is_empty() {
                project_work_sequence(
                    response,
                    &seq,
                    depth,
                    parents,
                    true,
                    options,
                    expanded_map,
                    out,
                );
                seq.clear();
            }
            if item_eligible(item, options) {
                push_item(response, item, depth, parents, options, expanded_map, out);
            }
        }
    }

    if !seq.is_empty() {
        project_work_sequence(
            response,
            &seq,
            depth,
            parents,
            response_settled,
            options,
            expanded_map,
            out,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn project_work_sequence(
    response: &ResponseRecord,
    retained_seq: &[&ConversationItem],
    depth: u8,
    parents: &[String],
    closed: bool,
    options: &PresentationOptions,
    expanded_map: &HashMap<String, bool>,
    out: &mut Vec<ProjectedRow>,
) {
    let visible: Vec<&ConversationItem> = retained_seq
        .iter()
        .copied()
        .filter(|item| item_eligible(item, options))
        .collect();
    if visible.is_empty() {
        return;
    }

    // Group identity derives from the first retained entry in the semantic sequence so it
    // stays stable as visibility changes or later items arrive.
    let group_id = format!("group:{}", retained_seq[0].id);

    // Trigger policy (`08-presentation-defaults.md` & `06-grouping-and-visibility.md`):
    // - A command introduces a work wrapper immediately (even as a single pending item).
    // - Other work sequences wrap once 2+ retained members exist and either the sequence is
    //   closed or an earlier member has settled.
    let has_command = retained_seq.iter().any(|i| i.kind == ItemKind::Command);
    let earlier_settled = retained_seq.len() > 1
        && retained_seq[..retained_seq.len() - 1]
            .iter()
            .any(|i| i.status.is_terminal());
    let should_wrap = options.group_work
        && (has_command || (retained_seq.len() > 1 && (closed || earlier_settled)));

    if !should_wrap {
        for item in visible {
            push_item(response, item, depth, parents, options, expanded_map, out);
        }
        return;
    }

    // If introducing a wrapper would hide an already-inspected child, default open unless the
    // reader explicitly chose to close this wrapper.
    let any_child_opened = visible
        .iter()
        .any(|item| is_item_expanded(item, options, expanded_map));
    let expanded = expanded_map
        .get(&group_id)
        .copied()
        .unwrap_or(any_child_opened);

    let (title, icon) = group_summary_and_icon(&visible, closed);
    let status = group_status(&visible);

    out.push(ProjectedRow {
        id: group_id.clone(),
        response_id: response.id.clone(),
        depth,
        parent_disclosures: parents.to_vec(),
        kind: ProjectedRowKind::WorkGroupHeader {
            group_id: group_id.clone(),
            title,
            icon,
            status,
            expanded,
        },
    });

    if expanded {
        let mut child_parents = Vec::with_capacity(parents.len() + 1);
        child_parents.push(group_id);
        child_parents.extend_from_slice(parents);
        for item in visible {
            push_item(
                response,
                item,
                depth.saturating_add(1),
                &child_parents,
                options,
                expanded_map,
                out,
            );
        }
    }
}

fn push_item(
    response: &ResponseRecord,
    item: &ConversationItem,
    depth: u8,
    parents: &[String],
    options: &PresentationOptions,
    expanded_map: &HashMap<String, bool>,
    out: &mut Vec<ProjectedRow>,
) {
    match item.kind {
        ItemKind::User => {
            out.push(ProjectedRow {
                id: item.id.clone(),
                response_id: response.id.clone(),
                depth,
                parent_disclosures: parents.to_vec(),
                kind: ProjectedRowKind::UserMessage {
                    text: item.text.clone(),
                },
            });
        }
        ItemKind::Assistant => {
            let is_final = response.final_id.as_deref() == Some(item.id.as_str());
            out.push(ProjectedRow {
                id: item.id.clone(),
                response_id: response.id.clone(),
                depth,
                parent_disclosures: parents.to_vec(),
                kind: ProjectedRowKind::AssistantMessage {
                    text: item.text.clone(),
                    is_final,
                },
            });
        }
        ItemKind::Attention => {
            out.push(ProjectedRow {
                id: item.id.clone(),
                response_id: response.id.clone(),
                depth,
                parent_disclosures: parents.to_vec(),
                kind: ProjectedRowKind::Attention {
                    title: item_title(item),
                    text: item.text.clone(),
                    status: item.effective_status(),
                },
            });
        }
        ItemKind::Reasoning
        | ItemKind::Tasks
        | ItemKind::Command
        | ItemKind::Edit
        | ItemKind::Tool => {
            let expanded = is_item_expanded(item, options, expanded_map);
            let full_title = item_title(item);
            let icon = item_icon(item.kind);

            out.push(ProjectedRow {
                id: item.id.clone(),
                response_id: response.id.clone(),
                depth,
                parent_disclosures: parents.to_vec(),
                kind: ProjectedRowKind::ActivityHeader {
                    item_id: item.id.clone(),
                    kind: item.kind,
                    icon,
                    title: full_title.clone(),
                    status: item.effective_status(),
                    expanded,
                },
            });

            if expanded {
                let mut detail_parents = Vec::with_capacity(parents.len() + 1);
                detail_parents.push(item.id.clone());
                detail_parents.extend_from_slice(parents);

                let detail_kind = match item.kind {
                    ItemKind::Reasoning => ProjectedRowKind::ReasoningDetail {
                        item_id: item.id.clone(),
                        text: if item.text.is_empty() {
                            "Reasoning body unavailable".to_owned()
                        } else {
                            item.text.clone()
                        },
                    },
                    ItemKind::Tasks => ProjectedRowKind::TasksDetail {
                        item_id: item.id.clone(),
                        steps: item.steps.clone(),
                    },
                    _ => ProjectedRowKind::ToolDetail {
                        item_id: item.id.clone(),
                        kind: item.kind,
                        full_title,
                    },
                };

                out.push(ProjectedRow {
                    id: format!("{}:detail", item.id),
                    response_id: response.id.clone(),
                    depth: depth.saturating_add(1),
                    parent_disclosures: detail_parents,
                    kind: detail_kind,
                });
            }
        }
        ItemKind::Metadata => {}
    }
}

pub fn item_eligible(item: &ConversationItem, options: &PresentationOptions) -> bool {
    if item.kind == ItemKind::Metadata {
        return false;
    }
    if !item.kind.is_tool() {
        return true;
    }
    match options.visibility {
        VisibilityMode::AllActivity | VisibilityMode::AnswersOnly => true,
        VisibilityMode::NoTools => false,
        VisibilityMode::RunningAndFailedTools => !item.is_successful(),
    }
}

pub fn is_item_expanded(
    item: &ConversationItem,
    options: &PresentationOptions,
    expanded_map: &HashMap<String, bool>,
) -> bool {
    let default = options.expand_tools_initially && item.kind.is_tool();
    expanded_map.get(&item.id).copied().unwrap_or(default)
}

pub fn item_icon(kind: ItemKind) -> ActivityIconKind {
    match kind {
        ItemKind::Command => ActivityIconKind::Command,
        ItemKind::Edit => ActivityIconKind::Edit,
        ItemKind::Tool => ActivityIconKind::Tool,
        ItemKind::Reasoning => ActivityIconKind::Reasoning,
        ItemKind::Tasks => ActivityIconKind::Tasks,
        ItemKind::Attention => ActivityIconKind::Attention,
        _ => ActivityIconKind::WorkGroup,
    }
}

pub fn item_title(item: &ConversationItem) -> String {
    match item.kind {
        ItemKind::Tasks => tasks_title(&item.steps),
        ItemKind::Command => {
            let cmd = item.display_command().trim();
            if !cmd.is_empty() {
                single_line(cmd)
            } else {
                "Command input unavailable".to_owned()
            }
        }
        ItemKind::Reasoning => reasoning_title(item),
        ItemKind::Edit => {
            if !item.title.trim().is_empty() {
                single_line(item.title.trim())
            } else if !item.paths.is_empty() {
                single_line(&item.paths.join(", "))
            } else {
                "File changes".to_owned()
            }
        }
        ItemKind::Tool => {
            if !item.title.trim().is_empty() {
                single_line(item.title.trim())
            } else if !item.source_type.is_empty() {
                item.source_type.replace('_', " ")
            } else {
                "Tool".to_owned()
            }
        }
        ItemKind::Attention => {
            if !item.title.trim().is_empty() {
                single_line(item.title.trim())
            } else {
                "Recorded notice".to_owned()
            }
        }
        _ => item.title.clone(),
    }
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tasks_title(steps: &[TaskStep]) -> String {
    let done = steps
        .iter()
        .filter(|s| s.status == ExecutionStatus::Completed)
        .count();
    let current = steps
        .iter()
        .find(|s| s.status == ExecutionStatus::Running)
        .or_else(|| steps.iter().find(|s| s.status == ExecutionStatus::Pending))
        .map(|s| single_line(&s.text))
        .filter(|s| !s.is_empty());

    match current {
        Some(active) => format!("Tasks {done}/{} · {active}", steps.len()),
        None => format!("Tasks {done}/{}", steps.len()),
    }
}

fn reasoning_title(item: &ConversationItem) -> String {
    if let Some(title) = short_reasoning_heading(&item.title) {
        return title;
    }
    let trimmed = item.text.trim();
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
    "Reasoning".to_owned()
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

fn group_status(members: &[&ConversationItem]) -> ExecutionStatus {
    if members.iter().any(|i| i.is_failed()) {
        ExecutionStatus::Failed
    } else if members.iter().any(|i| i.status == ExecutionStatus::Running) {
        ExecutionStatus::Running
    } else if members.iter().any(|i| i.status == ExecutionStatus::Pending) {
        ExecutionStatus::Pending
    } else if members.iter().any(|i| i.status == ExecutionStatus::Paused) {
        ExecutionStatus::Paused
    } else if members
        .iter()
        .any(|i| i.status == ExecutionStatus::Cancelled)
    {
        ExecutionStatus::Cancelled
    } else if members
        .iter()
        .any(|i| matches!(i.status, ExecutionStatus::Unknown(_)))
    {
        ExecutionStatus::Unknown("unknown".to_owned())
    } else {
        ExecutionStatus::Completed
    }
}

fn group_summary_and_icon(
    members: &[&ConversationItem],
    closed: bool,
) -> (String, ActivityIconKind) {
    if !closed {
        let active: Vec<&ConversationItem> = members
            .iter()
            .copied()
            .filter(|i| i.status.is_active())
            .collect();
        let pool = if active.is_empty() { members } else { &active };
        let current = pool
            .iter()
            .copied()
            .max_by_key(|i| i.updated)
            .unwrap_or(members[members.len() - 1]);
        let icon = item_icon(current.kind);
        let title = match current.kind {
            ItemKind::Command => {
                let exe = lexical_command_executable(current.display_command());
                if current.status.is_active() {
                    format!("Running {exe}")
                } else {
                    format!("Ran {exe}")
                }
            }
            ItemKind::Edit => {
                let count = current.paths.iter().collect::<HashSet<_>>().len().max(1);
                let verb = if current.status.is_active() {
                    "Editing"
                } else {
                    "Edited"
                };
                format!(
                    "{verb} {count} {}",
                    if count == 1 { "file" } else { "files" }
                )
            }
            ItemKind::Reasoning => {
                let heading = reasoning_title(current);
                if heading == "Reasoning" && current.status.is_active() {
                    "Thinking…".to_owned()
                } else {
                    heading
                }
            }
            ItemKind::Tasks => tasks_title(&current.steps),
            _ => {
                if current.status.is_active() {
                    "Working…".to_owned()
                } else {
                    "Work finished".to_owned()
                }
            }
        };
        return (title, icon);
    }

    let commands = members
        .iter()
        .filter(|i| i.kind == ItemKind::Command)
        .count();
    let mut distinct_paths: HashSet<&str> = HashSet::new();
    let mut unspecified_edits = 0usize;
    for item in members.iter().filter(|i| i.kind == ItemKind::Edit) {
        if item.paths.is_empty() {
            unspecified_edits += 1;
        } else {
            for p in &item.paths {
                distinct_paths.insert(p.as_str());
            }
        }
    }
    let edited_files = distinct_paths.len() + unspecified_edits;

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

    let title = if parts.is_empty() {
        "Work finished".to_owned()
    } else {
        parts.join(" and ")
    };
    (title, ActivityIconKind::WorkGroup)
}

pub fn response_fold_label(has_work: bool, duration_secs: Option<f64>) -> String {
    let verb = if has_work { "Worked" } else { "Thought" };
    match duration_secs.and_then(format_duration) {
        Some(dur) => format!("{verb} for {dur}"),
        None => verb.to_owned(),
    }
}

pub fn format_duration(seconds: f64) -> Option<String> {
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    let total = seconds.round() as u64;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_item(id: &str, kind: ItemKind, status: ExecutionStatus) -> ConversationItem {
        ConversationItem {
            id: id.into(),
            source_id: id.into(),
            source_type: format!("{kind:?}").to_lowercase(),
            kind,
            title: String::new(),
            text: String::new(),
            status,
            failure: false,
            exit_code: None,
            paths: Vec::new(),
            command_title: if kind == ItemKind::Command {
                format!("cmd-{id}")
            } else {
                String::new()
            },
            steps: Vec::new(),
            updated: 1,
            inline_input: None,
            inline_output: None,
        }
    }

    #[test]
    fn metadata_is_never_projected() {
        let snap = ThreadSnapshot {
            thread_id: Some("t1".into()),
            responses: vec![ResponseRecord {
                id: "r1".into(),
                status: ExecutionStatus::Completed,
                final_id: Some("a1".into()),
                duration_secs: Some(5.0),
                items: vec![
                    mk_item("u1", ItemKind::User, ExecutionStatus::Completed),
                    mk_item("m1", ItemKind::Metadata, ExecutionStatus::Completed),
                    mk_item("a1", ItemKind::Assistant, ExecutionStatus::Completed),
                ],
            }],
        };
        let rows = project_thread(&snap, &PresentationOptions::default(), &HashMap::new());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "u1");
        assert_eq!(rows[1].id, "a1");
    }

    #[test]
    fn hidden_prose_does_not_merge_separate_work_sequences() {
        let mut c1 = mk_item("c1", ItemKind::Command, ExecutionStatus::Completed);
        c1.exit_code = Some(1);
        let mut c2 = mk_item("c2", ItemKind::Command, ExecutionStatus::Completed);
        c2.exit_code = Some(1);
        let a1 = mk_item("a1", ItemKind::Assistant, ExecutionStatus::Completed);

        let snap = ThreadSnapshot {
            thread_id: Some("t1".into()),
            responses: vec![ResponseRecord {
                id: "r1".into(),
                status: ExecutionStatus::Completed,
                final_id: None,
                duration_secs: None,
                items: vec![c1, a1, c2],
            }],
        };

        let opts = PresentationOptions {
            visibility: VisibilityMode::RunningAndFailedTools,
            ..Default::default()
        };
        let rows = project_thread(&snap, &opts, &HashMap::new());
        let group_ids: Vec<&str> = rows
            .iter()
            .filter_map(|r| match &r.kind {
                ProjectedRowKind::WorkGroupHeader { group_id, .. } => Some(group_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(group_ids, vec!["group:c1", "group:c2"]);
    }

    #[test]
    fn closing_group_preserves_child_expansion_state() {
        let c1 = mk_item("c1", ItemKind::Command, ExecutionStatus::Completed);
        let snap = ThreadSnapshot {
            thread_id: Some("t1".into()),
            responses: vec![ResponseRecord {
                id: "r1".into(),
                status: ExecutionStatus::Completed,
                final_id: None,
                duration_secs: None,
                items: vec![c1],
            }],
        };
        let mut expanded = HashMap::new();
        expanded.insert("c1".into(), true);
        // Group has no explicit override -> opens automatically to preserve inspected child.
        let rows_auto = project_thread(&snap, &PresentationOptions::default(), &expanded);
        assert!(rows_auto.iter().any(|r| r.id == "c1:detail"));

        // Explicit close on the group hides children without erasing c1's expansion entry.
        expanded.insert("group:c1".into(), false);
        let rows_closed = project_thread(&snap, &PresentationOptions::default(), &expanded);
        assert!(!rows_closed.iter().any(|r| r.id == "c1"));

        // Reopening the group restores c1 already open.
        expanded.insert("group:c1".into(), true);
        let rows_reopened = project_thread(&snap, &PresentationOptions::default(), &expanded);
        assert!(rows_reopened.iter().any(|r| r.id == "c1:detail"));
    }

    #[test]
    fn response_fold_keeps_final_answer_attention_and_failed_tools_outside() {
        let mut ok_cmd = mk_item("c1", ItemKind::Command, ExecutionStatus::Completed);
        ok_cmd.exit_code = Some(0);
        let mut bad_cmd = mk_item("c2", ItemKind::Command, ExecutionStatus::Completed);
        bad_cmd.exit_code = Some(2);
        let attn = mk_item("n1", ItemKind::Attention, ExecutionStatus::Completed);
        let final_msg = mk_item("a2", ItemKind::Assistant, ExecutionStatus::Completed);

        let snap = ThreadSnapshot {
            thread_id: Some("t1".into()),
            responses: vec![ResponseRecord {
                id: "r1".into(),
                status: ExecutionStatus::Completed,
                final_id: Some("a2".into()),
                duration_secs: Some(125.0),
                items: vec![ok_cmd, bad_cmd, attn, final_msg],
            }],
        };
        let opts = PresentationOptions {
            fold_completed_responses: true,
            ..Default::default()
        };
        let rows = project_thread(&snap, &opts, &HashMap::new());
        assert!(matches!(
            &rows[0].kind,
            ProjectedRowKind::ResponseFoldHeader { title, expanded: false, .. } if title == "Worked for 2m 5s"
        ));
        // Failed tool, attention, and final assistant message stay outside at depth 0.
        assert!(rows.iter().any(|r| r.id == "group:c2" && r.depth == 0));
        assert!(rows.iter().any(|r| r.id == "n1" && r.depth == 0));
        assert!(rows.iter().any(|r| r.id == "a2" && r.depth == 0));
    }

    #[test]
    fn failed_command_stays_visible_in_running_and_failed_filter() {
        let mut bad = mk_item("c1", ItemKind::Command, ExecutionStatus::Completed);
        bad.failure = true;
        let ok = mk_item("c2", ItemKind::Command, ExecutionStatus::Completed);
        let snap = ThreadSnapshot {
            thread_id: Some("t1".into()),
            responses: vec![ResponseRecord {
                id: "r1".into(),
                status: ExecutionStatus::Completed,
                final_id: None,
                duration_secs: None,
                items: vec![bad, ok],
            }],
        };
        let mut expanded = HashMap::new();
        expanded.insert("group:c1".into(), true);
        let opts = PresentationOptions {
            visibility: VisibilityMode::RunningAndFailedTools,
            ..Default::default()
        };
        let rows = project_thread(&snap, &opts, &expanded);
        assert!(rows.iter().any(|r| r.id == "c1"));
        assert!(!rows.iter().any(|r| r.id == "c2"));
    }

    #[test]
    fn group_summary_counts_commands_and_distinct_edited_paths() {
        let c1 = mk_item("c1", ItemKind::Command, ExecutionStatus::Completed);
        let mut e1 = mk_item("e1", ItemKind::Edit, ExecutionStatus::Completed);
        e1.paths = vec!["src/a.rs".into(), "src/b.rs".into()];
        let mut e2 = mk_item("e2", ItemKind::Edit, ExecutionStatus::Completed);
        e2.paths = vec!["src/a.rs".into()];
        let r1 = mk_item("r1", ItemKind::Reasoning, ExecutionStatus::Completed);
        let members = [&c1, &e1, &e2, &r1];
        let (title, _) = group_summary_and_icon(&members, true);
        assert_eq!(title, "Ran 1 command and edited 2 files");
    }
}
