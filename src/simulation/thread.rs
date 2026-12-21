use super::{
    bridge::DetailReply,
    icons,
    model::{ExecutionStatus, Section, ThreadSnapshot},
    projection::{ActivityIconKind, PresentationOptions, ProjectedRowKind, project_thread},
};
use rune::{TextEdit, Tx};
use runestone::{
    log::Log,
    transcript::{Body, Disclosure, Row, Status, Task, Transcript},
};
use std::{collections::HashMap, rc::Rc};

pub struct Thread {
    pub run: u64,
    pub view: Rc<Transcript>,
    pub rows: Vec<Row>,
    pub draft: TextEdit,
    expanded: HashMap<String, bool>,
    ids: HashMap<String, u64>,
    tools: HashMap<u64, Tool>,
    notes: Vec<String>,
}

struct Tool {
    item: String,
    open: bool,
    revision: u64,
    loaded: Option<u64>,
    pending: Option<u64>,
    log: Rc<Log>,
}

impl Thread {
    pub fn new(serial: u64, section: Section, run: u64) -> Self {
        Self {
            run,
            view: Transcript::with_following(serial, section != Section::Patterns),
            rows: vec![],
            draft: Default::default(),
            expanded: HashMap::new(),
            ids: HashMap::new(),
            tools: HashMap::new(),
            notes: vec![],
        }
    }
    pub fn project(&mut self, snapshot: &ThreadSnapshot, options: &PresentationOptions) {
        use ProjectedRowKind::*;
        self.rows.clear();
        for tool in self.tools.values_mut() {
            tool.open = false;
        }
        let revisions: HashMap<_, _> = snapshot
            .responses
            .iter()
            .flat_map(|r| &r.items)
            .filter(|item| item.kind.is_tool())
            .map(|item| (item.id.as_str(), item.updated))
            .collect();
        for projected in project_thread(snapshot, options, &self.expanded) {
            let next = self.ids.len() as u64;
            let id = *self.ids.entry(projected.id).or_insert(next);
            let body = match projected.kind {
                UserMessage { text } => Body::User(text),
                AssistantMessage { text, .. } => Body::Assistant(text),
                Attention {
                    title,
                    text,
                    status,
                } => Body::Attention {
                    title,
                    text,
                    status: mark(status),
                },
                ResponseFoldHeader {
                    title,
                    expanded,
                    live,
                    ..
                } => header(
                    title,
                    ActivityIconKind::ResponseFold,
                    if live {
                        Status::Running
                    } else {
                        Status::Completed
                    },
                    expanded,
                    None,
                ),
                WorkGroupHeader {
                    title,
                    icon,
                    status,
                    expanded,
                    ..
                } => header(title, icon, mark(status), expanded, None),
                ActivityHeader {
                    item_id,
                    title,
                    icon,
                    status,
                    expanded,
                    kind,
                } => {
                    let log = if expanded && kind.is_tool() {
                        let tool = self.tools.entry(id).or_insert_with(|| Tool {
                            item: item_id,
                            open: true,
                            revision: 0,
                            loaded: None,
                            pending: None,
                            log: Rc::new(Log::new("Loading…".into())),
                        });
                        tool.open = true;
                        tool.revision = revisions[tool.item.as_str()];
                        Some(tool.log.clone())
                    } else {
                        None
                    };
                    header(title, icon, mark(status), expanded, log)
                }
                ReasoningDetail { text, .. } => Body::Reasoning(text),
                TasksDetail { steps, .. } => Body::Tasks(
                    steps
                        .into_iter()
                        .map(|step| Task {
                            text: step.text,
                            status: mark(step.status),
                        })
                        .collect(),
                ),
                // Logs scroll inside their activity row.
                ToolDetail { .. } => continue,
            };
            self.rows.push(Row {
                id,
                depth: projected.depth,
                body,
            });
        }
        self.rows
            .extend(self.notes.iter().enumerate().map(|(i, n)| note(i, n)));
    }
    pub fn submit(&mut self, tx: &mut Tx) {
        if self.draft.text.trim().is_empty() {
            return;
        }
        self.rows.push(note(self.notes.len(), &self.draft.text));
        self.notes.push(self.draft.text.clone());
        self.draft.clear();
        self.view.latest(tx)
    }
    pub fn disclosure(&mut self, id: u64, open: bool) {
        if let Some((key, _)) = self.ids.iter().find(|(_, row)| **row == id) {
            self.expanded.insert(key.clone(), open);
        }
    }
    pub fn requests(&mut self, sequence: &mut u64) -> Vec<(String, u64)> {
        let mut requests = vec![];
        for tool in self.tools.values_mut() {
            if tool.open && tool.pending.is_none() && tool.loaded.is_none_or(|v| v < tool.revision)
            {
                *sequence += 1;
                tool.pending = Some(*sequence);
                requests.push((tool.item.clone(), *sequence));
            }
        }
        requests
    }
    pub fn waiting_for(&self, token: u64) -> bool {
        self.tools.values().any(|t| t.pending == Some(token))
    }
    pub fn receive(&mut self, reply: DetailReply) {
        let Some((&id, tool)) = self
            .tools
            .iter_mut()
            .find(|(_, t)| t.pending == Some(reply.detail_token))
        else {
            return;
        };
        tool.pending = None;
        tool.loaded = Some(if reply.detail_error.is_some() {
            tool.revision
        } else {
            reply.detail_revision
        });
        tool.log = Rc::new(Log::new(
            reply.detail_error.or(reply.detail_text).unwrap_or_default(),
        ));
        if tool.open
            && let Some(Row {
                body: Body::Disclosure(d),
                ..
            }) = self.rows.iter_mut().find(|r| r.id == id)
        {
            d.log = Some(tool.log.clone());
        }
    }
}

fn header(
    title: String,
    kind: ActivityIconKind,
    status: Status,
    expanded: bool,
    log: Option<Rc<Log>>,
) -> Body {
    Body::Disclosure(Disclosure {
        title,
        icon: Some(icons::activity(kind)),
        status,
        expanded,
        log,
    })
}

fn mark(status: ExecutionStatus) -> Status {
    match status {
        ExecutionStatus::Completed => Status::Completed,
        ExecutionStatus::Failed => Status::Failed,
        ExecutionStatus::Running => Status::Running,
        ExecutionStatus::Pending => Status::Pending,
        ExecutionStatus::Paused => Status::Paused,
        ExecutionStatus::Cancelled => Status::Cancelled,
        ExecutionStatus::Unknown(_) => Status::Unknown,
    }
}

// Notes stay below the recording even as new recorded items arrive.
fn note(index: usize, value: &str) -> Row {
    Row::new(u64::MAX - index as u64, Body::User(value.to_owned()))
}
