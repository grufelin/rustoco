use super::Transcript;
use crate::log::Log;
use rune::{El, Icon, TextStyle, Tx, col, icon, row, text};
use rune_kit_core::{Kit, Loader, scroll_bar};
use std::rc::Rc;

/// A flat list keeps children individually virtualized. Depth is relative to the reading column.
pub struct Row<T = String> {
    /// Unique within the thread and stable across filtering and edits.
    pub id: u64,
    pub depth: u8,
    pub body: Body<T>,
}

impl<T> Row<T> {
    pub fn new(id: u64, body: Body<T>) -> Self {
        Self { id, depth: 0, body }
    }
    pub(crate) fn activity(&self) -> bool {
        matches!(
            self.body,
            Body::Disclosure(_) | Body::Tasks(_) | Body::Reasoning(_)
        )
    }
}

pub enum Body<T = String> {
    User {
        text: String,
        attachments: Vec<String>,
    },
    Assistant(T),
    Attention {
        title: String,
        text: String,
        status: Status,
    },
    Disclosure(Disclosure),
    Reasoning(String),
    Tasks(Vec<Task>),
}

impl<T> Body<T> {
    pub fn user(text: impl Into<String>) -> Self {
        Self::User {
            text: text.into(),
            attachments: Vec::new(),
        }
    }
}

pub struct Disclosure {
    pub title: String,
    pub icon: Option<&'static Icon>,
    pub status: Status,
    pub expanded: bool,
    /// An inline log stays attached to its header. Other children follow as deeper rows.
    pub log: Option<Rc<Log>>,
}

pub struct Task {
    pub text: String,
    pub status: Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
    Unknown,
}

pub fn plain_text(source: &str, k: &Kit) -> El {
    text(source)
        .font(k.ty.body)
        .color(k.c.std_text)
        .wrap_anywhere()
        .selectable(true)
}

macro_rules! outline {
    ($name:ident, $path:literal) => {
        static $name: Icon = Icon {
            name: concat!("transcript-", stringify!($name)),
            view: 24.0,
            body: concat!(
                r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""#,
                $path,
                r#""/>"#
            ),
        };
    };
}
outline!(NOTICE, "M12 8v4m0 4h.01M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0");
outline!(CIRCLE, "M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0");
outline!(PAUSE, "M8 5v14M16 5v14");
outline!(RUNNING, "M12 3a9 9 0 1 1-9 9M12 8v5l3 2");

fn indicator(status: Status, k: &Kit, reduced: bool) -> El {
    let muted = k.c.text_muted;
    match status {
        Status::Completed => icon(k.glyph.check_small, 15.)
            .color(muted)
            .label("Completed"),
        Status::Running if !reduced => Loader::new()
            .size(16.)
            .color(muted)
            .build(k)
            .label("Running"),
        Status::Running => icon(&RUNNING, 16.).color(muted).label("Running"),
        Status::Failed => icon(&NOTICE, 16.).color(k.c.danger.fg).label("Failed"),
        Status::Cancelled => icon(k.glyph.circle_x, 16.).color(muted).label("Cancelled"),
        Status::Paused => icon(&PAUSE, 16.).color(muted).label("Paused"),
        Status::Pending => icon(&CIRCLE, 15.).color(muted).label("Pending"),
        Status::Unknown => icon(k.glyph.dash, 15.).color(muted).label("Unknown"),
    }
}

pub(crate) struct Surfaces {
    pub window: Rc<Kit>,
    pub card: Rc<Kit>,
    pub recessed: Rc<Kit>,
    pub reduced: bool,
}

impl Surfaces {
    pub(super) fn row<S: 'static, T>(
        &self,
        thread: &Rc<Transcript>,
        items: &[Row<T>],
        i: usize,
        render: &impl Fn(&T, &Kit) -> El,
        changed: fn(&mut S, u64, bool),
    ) -> El {
        let item = &items[i];
        let id = item.id;
        let depth = item.depth;
        let body = match &item.body {
            Body::Assistant(content) => render(content, &self.window),
            Body::User { text, attachments } => self.bubble(text, attachments),
            Body::Attention {
                title,
                text,
                status,
            } => self.notice(title, text, *status),
            Body::Reasoning(value) => self.reasoning(value),
            Body::Tasks(steps) => self.tasks(steps),
            Body::Disclosure(d) => {
                let key = format!("trace-{id}");
                let expanded = d.expanded;
                let target = thread.clone();
                let last = items[i + 1..].iter().all(|child| child.depth > depth);
                let header =
                    self.header(d, depth > 0)
                        .key(&key)
                        .on_press(move |s: &mut S, tx: &mut Tx| {
                            changed(s, id, !expanded);
                            target.disclosure_changed(last, &key, tx);
                        });
                // A stable parent lets Rune keep the header anchored across expansion.
                let mut group = col().w_full().gap(5.).child(header);
                if expanded && let Some(log) = &d.log {
                    let pane = self.log::<S>(&format!("{}-log-{id}", thread.key), log);
                    group = group.child(col().pl(26.).pb(5.).child(pane));
                }
                group
            }
        };
        let gap = if i == 0 {
            18.
        } else if item.activity() && items[i - 1].activity() {
            2.
        } else {
            16.
        };
        let row = col()
            .w_full()
            .items_center()
            .px(20.)
            .pt(gap)
            .pb(if i + 1 == items.len() { 18. } else { 0. })
            .child(
                col()
                    .key("column")
                    .w_full()
                    .max_w(810.)
                    .pl(depth as f32 * 22.)
                    .child(body),
            );
        thread.track_row::<S>(id, row)
    }

    fn header(&self, d: &Disclosure, nested: bool) -> El {
        let k = &self.window;
        let mut header = row()
            .w_full()
            .min_w(0.)
            .min_h(33.)
            .center_y()
            .gap(10.)
            .px(9.)
            .py(4.)
            .radius(7.)
            .hover(k.c.hover)
            .role("button")
            .label(&d.title)
            .expanded(d.expanded)
            .focusable(true)
            .focus_ring(2., 1., k.c.border_focus);
        if let Some(glyph) = d.icon {
            header = header.child(icon(glyph, 17.).color(k.c.icon_muted).a11y_hidden());
        }
        header
            .child(
                text(&d.title)
                    .font(TextStyle {
                        weight: 400.,
                        ..k.ty.ui
                    })
                    .color(if nested { k.c.text_muted } else { k.c.std_text })
                    .grow(1.)
                    .min_w(0.)
                    .truncate(),
            )
            .child(indicator(d.status, k, self.reduced))
            .child(
                icon(
                    if d.expanded {
                        k.glyph.chevron_down
                    } else {
                        k.glyph.caret_right
                    },
                    15.,
                )
                .color(k.c.icon_muted)
                .a11y_hidden(),
            )
    }

    fn bubble(&self, value: &str, attachments: &[String]) -> El {
        let k = &self.window;
        let content = if attachments.is_empty() {
            plain_text(value, k)
        } else {
            let mut chips = row().gap(6.).flex_wrap();
            for (idx, label) in attachments.iter().enumerate() {
                chips = chips.child(
                    text(label)
                        .key(format!("message-attachment-{idx}"))
                        .font(k.ty.small_medium)
                        .color(k.c.text_strong)
                        .px(8.)
                        .py(3.)
                        .fill(k.c.page)
                        .border(1., k.c.border_muted)
                        .radius(6.)
                        .max_w(240.)
                        .truncate(),
                );
            }
            let mut content = col().gap(8.).child(chips);
            if !value.trim().is_empty() {
                content = content.child(plain_text(value, k));
            }
            content
        };
        let inner = content
            .key("message")
            .max_w(660.)
            .px(16.)
            .py(11.)
            .fill(k.c.info.bg)
            .radius(15.);
        col().w_full().items_end().pl(36.).child(inner)
    }

    fn notice(&self, title: &str, value: &str, status: Status) -> El {
        let k = &self.card;
        let failed = status == Status::Failed;
        let ink = if failed {
            k.c.danger.fg
        } else {
            k.c.text_strong
        };
        let mut card = col()
            .key("attention")
            .padding(15.)
            .gap(7.)
            .fill(k.c.page)
            .border(1., k.c.border_base)
            .radius(12.)
            .child(
                row()
                    .center_y()
                    .gap(9.)
                    .child(
                        icon(&NOTICE, 19.)
                            .color(if failed { ink } else { k.c.warning.fg })
                            .a11y_hidden(),
                    )
                    .child(
                        text(title)
                            .font(k.ty.ui_medium)
                            .color(ink)
                            .grow(1.)
                            .min_w(0.)
                            .wrap_anywhere()
                            .selectable(true),
                    ),
            );
        if !value.is_empty() {
            card = card.child(plain_text(value, k));
        }
        card
    }

    fn reasoning(&self, value: &str) -> El {
        let k = &self.window;
        col()
            .key("reasoning")
            .pl(14.)
            .py(4.)
            .border_sides([0., 0., 0., 1.], k.c.border_base)
            .child(plain_text(value.trim_end(), k).color(k.c.text_muted))
    }

    fn tasks(&self, steps: &[Task]) -> El {
        let k = &self.card;
        let mut card = col()
            .key("tasks")
            .padding(12.)
            .gap(9.)
            .selection_group(true)
            .fill(k.c.page)
            .radius(10.)
            .border(1., k.c.border_base);
        if steps.is_empty() {
            card = card.child(text("No tasks").font(k.ty.ui).color(k.c.text_muted));
        }
        for (i, step) in steps.iter().enumerate() {
            card = card.child(
                row()
                    .key(format!("task-{i}"))
                    .gap(10.)
                    .child(indicator(step.status, k, self.reduced).mt(4.))
                    .child(plain_text(&step.text, k).font(k.ty.ui).grow(1.).min_w(0.)),
            );
        }
        card
    }

    fn log<S: 'static>(&self, key: &str, log: &Rc<Log>) -> El {
        let k = &self.recessed;
        let pane = log.pane::<S>(key, k.ty.small.mono(), k.c.std_text);
        col()
            .w_full()
            .py(9.)
            .fill(k.c.page)
            .clip_rounded(9.)
            .child(scroll_bar(k, &format!("{key}-area"), key, pane).w_full())
    }
}
