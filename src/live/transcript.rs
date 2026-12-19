use super::{Phase, Session, TextEdit};
use crate::storage::Message;
use runestone::{
    log::Log,
    transcript::{Body, Disclosure, Row, Status, Transcript},
};
use std::{collections::HashSet, rc::Rc};

pub(super) struct Conversation {
    pub session: Session,
    pub draft: TextEdit,
    pub transcript: Rc<Transcript>,
    pub rows: Vec<Row>,
    open: HashSet<u64>,
}

impl Conversation {
    pub fn new(index: usize, session: Session) -> Self {
        let mut result = Self {
            session,
            draft: TextEdit::default(),
            transcript: Transcript::new(index as u64 + 1),
            rows: vec![],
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
            Phase::Saved => "Saved",
            Phase::Connecting => "Connecting…",
            Phase::Ready => "Ready",
            Phase::Running => "Running",
            Phase::Stopping => "Stopping…",
            Phase::Disconnected(_) => "Disconnected",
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
