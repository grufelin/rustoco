//! Apply streaming updates to durable messages and track changed rows.
use super::{Message, Permission, Phase, Session};
use crate::{
    acp,
    storage::{PlanEntry, ToolContent, ToolLocation},
};

impl Session {
    pub fn message_seq(&self, index: usize) -> u64 {
        self.message_seq
            .get(&index)
            .copied()
            .unwrap_or(index as u64)
    }

    pub(super) fn touch_message(&mut self, index: usize) {
        self.event_seq += 1;
        self.message_seq.insert(index, self.event_seq);
        self.dirty = true;
    }

    pub(super) fn settle_tools(&mut self, status: &str) {
        if !matches!(self.phase, Phase::Running | Phase::Stopping) {
            return;
        }
        for index in (0..self.history.messages.len()).rev() {
            match &mut self.history.messages[index] {
                Message::User(_) | Message::TurnEnd { .. } => break,
                Message::Tool { status: old, .. } if unfinished_tool(old) => {
                    *old = status.into();
                    self.touch_message(index);
                }
                _ => {}
            }
        }
    }

    pub(super) fn append_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let messages = &mut self.history.messages;
        match messages.last_mut() {
            Some(Message::Assistant(s)) => s.push_str(&text),
            _ => messages.push(Message::Assistant(text)),
        }
        let idx = self.history.messages.len() - 1;
        self.touch_message(idx);
    }

    pub(super) fn append_thought(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let messages = &mut self.history.messages;
        match messages.last_mut() {
            Some(Message::Thought(s)) => s.push_str(&text),
            _ => messages.push(Message::Thought(text)),
        }
        let idx = self.history.messages.len() - 1;
        self.touch_message(idx);
    }

    pub(super) fn replace_plan(&mut self, entries: Vec<acp::PlanEntry>) {
        let entries: Vec<PlanEntry> = entries
            .into_iter()
            .map(|entry| PlanEntry {
                content: entry.content,
                status: entry.status,
                priority: entry.priority,
            })
            .collect();
        let existing = self
            .history
            .messages
            .iter()
            .enumerate()
            .rev()
            .take_while(|(_, m)| !matches!(m, Message::User(_) | Message::TurnEnd { .. }))
            .find_map(|(i, m)| matches!(m, Message::Plan { .. }).then_some(i));
        if let Some(idx) = existing {
            if let Message::Plan { entries: old } = &mut self.history.messages[idx] {
                *old = entries;
            }
            self.touch_message(idx);
        } else if !entries.is_empty() {
            self.history.messages.push(Message::Plan { entries });
            let idx = self.history.messages.len() - 1;
            self.touch_message(idx);
        }
    }

    pub(super) fn update_tool(&mut self, update: acp::ToolUpdate) {
        let locations = update.locations.map(|locs| {
            locs.into_iter()
                .map(|loc| ToolLocation {
                    path: loc.path,
                    line: loc.line,
                })
                .collect::<Vec<_>>()
        });
        let content = update.content.map(|items| {
            items
                .into_iter()
                .map(|item| match item {
                    acp::ToolContent::Text(text) => ToolContent::Text { text },
                    acp::ToolContent::Diff {
                        path,
                        old_text,
                        new_text,
                    } => ToolContent::Diff {
                        path,
                        old_text,
                        new_text,
                    },
                    acp::ToolContent::Terminal(id) => ToolContent::Terminal { id },
                })
                .collect::<Vec<_>>()
        });
        let existing = self
            .history
            .messages
            .iter()
            .enumerate()
            .rev()
            .take_while(|(_, m)| !matches!(m, Message::User(_) | Message::TurnEnd { .. }))
            .find_map(|(i, m)| {
                matches!(m, Message::Tool { id: old, .. } if *old == update.id).then_some(i)
            });
        if let Some(idx) = existing {
            if let Message::Tool {
                title,
                kind,
                status,
                locations: old_locations,
                content: old_content,
                raw_input,
                raw_output,
                exit_code,
                ..
            } = &mut self.history.messages[idx]
            {
                if let Some(new_title) = update.title
                    && !new_title.is_empty()
                {
                    *title = new_title;
                }
                if let Some(new_kind) = update.kind {
                    *kind = Some(new_kind);
                }
                if let Some(new_status) = update.status
                    && !(matches!(status.as_str(), "completed" | "failed")
                        && unfinished_tool(&new_status))
                {
                    *status = new_status;
                }
                if let Some(new_locations) = locations {
                    *old_locations = new_locations;
                }
                if let Some(new_content) = content {
                    *old_content = new_content;
                }
                if let Some(new_input) = update.raw_input {
                    *raw_input = Some(new_input);
                }
                if let Some(new_output) = update.raw_output {
                    *raw_output = Some(new_output);
                }
                if let Some(new_exit) = update.exit_code {
                    *exit_code = Some(new_exit);
                }
            }
            self.touch_message(idx);
        } else {
            let fallback_title = default_tool_title(update.kind.as_deref());
            let title = update
                .title
                .filter(|t| !t.is_empty())
                .unwrap_or(fallback_title);
            self.history.messages.push(Message::Tool {
                id: update.id,
                title,
                kind: update.kind,
                status: update.status.unwrap_or_else(|| "pending".into()),
                detail: String::new(),
                locations: locations.unwrap_or_default(),
                content: content.unwrap_or_default(),
                raw_input: update.raw_input,
                raw_output: update.raw_output,
                exit_code: update.exit_code,
            });
            let idx = self.history.messages.len() - 1;
            self.touch_message(idx);
        }
    }
}
fn unfinished_tool(status: &str) -> bool {
    matches!(status, "pending" | "in_progress" | "running")
}

fn default_tool_title(kind: Option<&str>) -> String {
    match kind {
        Some("execute") => "Command".into(),
        Some("edit") => "Edit file".into(),
        Some("read") => "Read file".into(),
        Some("search") => "Search".into(),
        Some("delete") => "Delete file".into(),
        Some("move") => "Move file".into(),
        Some("fetch") => "Fetch".into(),
        Some("think") => "Think".into(),
        _ => "Tool".into(),
    }
}

impl Session {
    pub(super) fn enrich_permission_from_turn(&self, request: &mut Permission) {
        let fallback_title = format!("Permission for {}", request.tool_call_id);
        let matching_tool = self
            .history
            .messages
            .iter()
            .rev()
            .take_while(|m| !matches!(m, Message::User(_) | Message::TurnEnd { .. }))
            .find(|m| matches!(m, Message::Tool { id, .. } if *id == request.tool_call_id));
        let Some(Message::Tool {
            title,
            kind,
            locations,
            content,
            raw_input,
            ..
        }) = matching_tool
        else {
            return;
        };
        if request.title == fallback_title && !title.is_empty() {
            request.title = title.clone();
        }
        if request.kind.is_none() {
            request.kind = kind.clone();
        }
        if request.locations.is_empty() && !locations.is_empty() {
            request.locations = locations
                .iter()
                .map(|loc| acp::ToolLocation {
                    path: loc.path.clone(),
                    line: loc.line,
                })
                .collect();
        }
        if request.content.is_empty() && !content.is_empty() {
            request.content = content
                .iter()
                .map(|item| match item {
                    ToolContent::Text { text } => acp::ToolContent::Text(text.clone()),
                    ToolContent::Diff {
                        path,
                        old_text,
                        new_text,
                    } => acp::ToolContent::Diff {
                        path: path.clone(),
                        old_text: old_text.clone(),
                        new_text: new_text.clone(),
                    },
                    ToolContent::Terminal { id } => acp::ToolContent::Terminal(id.clone()),
                })
                .collect();
        }
        if request.raw_input.is_none() {
            request.raw_input = raw_input.clone();
        }
    }
}
