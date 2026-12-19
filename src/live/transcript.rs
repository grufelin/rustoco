use super::{Phase, Session, TextEdit};
use crate::storage::Message;
use runestone::{
    log::Log,
    transcript::{Body, Disclosure, Row, Status, Transcript},
};
use std::{collections::HashSet, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionStatus {
    NeedsPermission,
    Running,
    Connecting,
    Ready,
    Unread,
    Disconnected,
    Draft,
    Saved,
}

pub(super) struct Conversation {
    pub id: usize,
    pub session: Session,
    pub draft: TextEdit,
    pub transcript: Rc<Transcript>,
    pub rows: Vec<Row>,
    pub unread: bool,
    open: HashSet<u64>,
}

impl Conversation {
    pub fn new(id: usize, session: Session) -> Self {
        let mut result = Self {
            id,
            session,
            draft: TextEdit::default(),
            transcript: Transcript::new(id as u64 + 1),
            rows: vec![],
            unread: false,
            open: HashSet::new(),
        };
        result.project();
        result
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
            Phase::Disconnected(_) => "Disconnected",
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
            Phase::Disconnected(_) => SessionStatus::Disconnected,
            Phase::Ready => {
                if self.unread {
                    SessionStatus::Unread
                } else {
                    SessionStatus::Ready
                }
            }
            Phase::Saved => {
                if self.unread {
                    SessionStatus::Unread
                } else {
                    SessionStatus::Saved
                }
            }
        }
    }

    pub fn toggle(&mut self, id: u64, open: bool) {
        if open {
            self.open.insert(id);
        } else {
            self.open.remove(&id);
        }
        self.project();
    }

    pub fn project(&mut self) {
        let messages = &self.session.history.messages;
        self.rows.clear();
        let mut i = 0;
        while i < messages.len() {
            let id = (i as u64) * 2;
            let body = match &messages[i] {
                Message::User(t) => Body::User(t.clone()),
                Message::Assistant(t) => Body::Assistant(t.clone()),
                Message::Thought(t) => Body::Reasoning(t.clone()),
                Message::Notice(t) => Body::Attention {
                    title: "Turn ended".into(),
                    text: t.clone(),
                    status: Status::Paused,
                },
                Message::Tool { .. } => {
                    let count = messages[i..]
                        .iter()
                        .take_while(|m| matches!(m, Message::Tool { .. }))
                        .count();
                    let grouped = count > 1;
                    if grouped {
                        let expanded = self.open.contains(&id);
                        let state = messages[i..i + count]
                            .iter()
                            .map(tool_status)
                            .max_by_key(|s| match s {
                                Status::Failed => 3,
                                Status::Running => 2,
                                Status::Pending => 1,
                                _ => 0,
                            })
                            .unwrap();
                        self.rows.push(Row::new(
                            id,
                            Body::Disclosure(Disclosure {
                                title: format!("{count} tool calls"),
                                status: state,
                                expanded,
                                icon: None,
                                log: None,
                            }),
                        ));
                        if !expanded {
                            i += count;
                            continue;
                        }
                    }
                    for message in &messages[i..i + count] {
                        let Message::Tool { title, detail, .. } = message else {
                            unreachable!()
                        };
                        let id = (i as u64) * 2 + 1;
                        let expanded = self.open.contains(&id);
                        self.rows.push(Row {
                            id,
                            depth: grouped as u8,
                            body: Body::Disclosure(Disclosure {
                                title: title.clone(),
                                status: tool_status(message),
                                expanded,
                                icon: None,
                                log: expanded.then(|| {
                                    Rc::new(Log::new(if detail.is_empty() {
                                        "No output yet".into()
                                    } else {
                                        detail.clone()
                                    }))
                                }),
                            }),
                        });
                        i += 1;
                    }
                    continue;
                }
            };
            self.rows.push(Row::new(id, body));
            i += 1;
        }
    }
}

fn tool_status(m: &Message) -> Status {
    let Message::Tool { status, .. } = m else {
        unreachable!()
    };
    match status.as_str() {
        "completed" => Status::Completed,
        "failed" => Status::Failed,
        "in_progress" => Status::Running,
        "pending" => Status::Pending,
        _ => Status::Unknown,
    }
}
