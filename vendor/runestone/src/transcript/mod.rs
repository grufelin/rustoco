mod row;
use crate::theme::WindowTheme;
use row::Surfaces;
pub use row::{Body, Disclosure, Row, Status, Task, plain_text};
use rune::{El, GrowthSpec, Icon, ScrollSpec, Tx, col, el};
use rune_kit_core::{IconButton, Kit, KitEnv, scroll_bar};
use std::{cell::Cell, rc::Rc};

static DOWN: Icon = Icon {
    name: "transcript-latest",
    view: 24.,
    body: r#"<path d="M12 4v16m-7-7 7 7 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Keep one handle alongside each thread. Virtual row callbacks retain only
/// view state, never the conversation or a copy of the message list.
pub struct Transcript {
    key: String,
    following: Cell<bool>,
    bottom: Cell<bool>,
    viewport_y: Cell<f32>,
    offset_y: Cell<f32>,
    anchor: Cell<Option<(u64, f32)>>,
}

impl Transcript {
    pub fn new(thread_id: u64) -> Rc<Self> {
        Self::with_following(thread_id, true)
    }

    /// Use false for completed documents that should open at the beginning.
    pub fn with_following(thread_id: u64, following: bool) -> Rc<Self> {
        Rc::new(Self {
            key: format!("thread-{thread_id}"),
            following: Cell::new(following),
            bottom: Cell::new(following),
            viewport_y: Cell::default(),
            offset_y: Cell::default(),
            anchor: Cell::default(),
        })
    }

    /// Call when switching to this thread, after updating the active rows.
    pub fn restore(&self, tx: &mut Tx) {
        if self.following.get() {
            tx.scroll_to_bottom_instant(&self.key)
        } else if let Some((id, y)) = self.anchor.get() {
            tx.scroll_key_to(format!("row-{id}"), y)
        }
    }

    pub fn latest(&self, tx: &mut Tx) {
        self.following.set(true);
        tx.scroll_to_bottom_instant(&self.key);
    }

    /// Pass None for arbitrary row edits. For a streaming list, pass Some(revision)
    /// and bump it whenever the ID sequence changes except by appending.
    /// The caller owns expansion. Update its rows in response to changed(id, expanded).
    #[allow(clippy::too_many_arguments)]
    pub fn view<S: 'static, T: 'static>(
        self: &Rc<Self>,
        state: &S,
        rows: fn(&S) -> &[Row<T>],
        revision: Option<u64>,
        style: &WindowTheme,
        env: &KitEnv,
        render: impl Fn(&T, &Kit) -> El + 'static,
        changed: fn(&mut S, u64, bool),
    ) -> El {
        let watch = self.clone();
        let viewport_pos = self.clone();
        let edge = self.clone();
        let thread = self.clone();
        let k = style.window.kit(env);
        let surface = Surfaces {
            window: k.clone(),
            card: style.card.kit(env),
            recessed: style.recessed.kit(env),
            reduced: style.reduced_motion(),
        };
        let list = col()
            .key("rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                rows(state).len(),
                64.,
                move |s: &S, i| format!("row-{}", rows(s)[i].id).into(),
                move |s: &S, i| {
                    let items = rows(s);
                    let item = &items[i];
                    let id = item.id;
                    let depth = item.depth;
                    let body = match &item.body {
                        Body::Assistant(content) => render(content, &surface.window),
                        Body::User(value) => surface.bubble(value),
                        Body::UserWithAttachments { text, attachments } => {
                            surface.bubble_with_attachments(text, attachments)
                        }
                        Body::Attention {
                            title,
                            text,
                            status,
                        } => surface.notice(title, text, *status),
                        Body::Reasoning(value) => surface.reasoning(value),
                        Body::Tasks(steps) => surface.tasks(steps),
                        Body::Disclosure(d) => {
                            let key = format!("trace-{id}");
                            let expanded = d.expanded;
                            let target = thread.clone();
                            let last = items[i + 1..].iter().all(|child| child.depth > depth);
                            let header = surface.header(d, depth > 0).key(&key).on_press(
                                move |s: &mut S, tx: &mut Tx| {
                                    changed(s, id, !expanded);
                                    if last && target.bottom.get() {
                                        target.latest(tx)
                                    } else {
                                        target.following.set(false);
                                        tx.release_stick_bottom(&target.key);
                                        tx.keep_on_screen(&key)
                                    }
                                },
                            );
                            if expanded && let Some(log) = &d.log {
                                let pane =
                                    surface.log::<S>(&format!("{}-log-{id}", thread.key), log);
                                col()
                                    .w_full()
                                    .gap(5.)
                                    .child(header)
                                    .child(col().pl(26.).pb(5.).child(pane))
                            } else {
                                header
                            }
                        }
                    };
                    let gap = if i == 0 {
                        18.
                    } else if item.activity() && items[i - 1].activity() {
                        2.
                    } else {
                        16.
                    };
                    let reader = thread.clone();
                    col()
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
                        )
                        .on_drawn_layout_tx(move |_: &mut S, rect, tx| {
                            // A pixel offset into the whole list drifts when unmounted rows revert to estimates.
                            let y = rect[1] - reader.viewport_y.get();
                            if y <= 0. && y + rect[3] > 0. {
                                reader.anchor.set(Some((id, y)));
                            }
                            tx.live_only();
                        })
                },
            );
        let list = match revision {
            Some(version) => list
                .virtual_rows_version(version)
                .virtual_rows_append_only(),
            None => list,
        };
        let scroll_key = self.key.clone();
        let key_scroll = self.clone();
        let viewport = col()
            .key(&self.key)
            .w_full()
            .h_full()
            .min_h(0.)
            .label_static("Transcript")
            .role("region")
            .focusable(true)
            .tab_index(-1)
            .landmark_entry()
            .no_focus_ring()
            .on_key_any(move |ev: &rune::KeyEvent, tx: &mut Tx| {
                if tx.key_on_focused() || ev.mods != rune::Mods::default() {
                    return false;
                }
                let delta = match ev.key {
                    rune::Key::Up => -40.,
                    rune::Key::Down => 40.,
                    _ => return false,
                };
                if delta < 0. {
                    key_scroll.following.set(false);
                    tx.release_stick_bottom(&scroll_key);
                }
                let next = (key_scroll.offset_y.get() + delta).max(0.);
                tx.scroll_to_y(&scroll_key, next);
                tx.live_only();
                true
            })
            .scroll(ScrollSpec {
                stick_bottom: self.following.get(),
            })
            .on_drawn_layout_tx(move |_: &mut S, rect, tx| {
                viewport_pos.viewport_y.set(rect[1]);
                tx.live_only();
            })
            .on_scroll_offset(move |pos| {
                watch.offset_y.set(pos.offset[1]);
                if matches!(
                    pos.source,
                    rune::ScrollSource::Direct | rune::ScrollSource::Momentum
                ) {
                    watch.following.set(pos.max[1] - pos.offset[1] <= 1.);
                }
            })
            .on_at_bottom_if(move |_: &mut S, at| {
                if at {
                    edge.following.set(true);
                }
                edge.bottom.replace(at) != at
            })
            .child(list);
        let mut frame = el().grow(1.).min_h(0.).w_full().child(
            scroll_bar(
                &k,
                "conversation",
                &self.key,
                crate::shell::scroll_edges(style, viewport, 12.),
            )
            .w_full()
            .h_full()
            .min_h(0.),
        );
        if !self.bottom.get() {
            let target = self.clone();
            frame = frame.child(
                IconButton::new(&DOWN)
                    .label("Scroll to latest")
                    .side(36.)
                    .build(&k)
                    .radius(18.)
                    .key("latest")
                    .pin(None, None, Some(16.), Some(10.))
                    .on_press(move |_: &mut S, tx: &mut Tx| target.latest(tx)),
            );
        }
        frame
    }
}
