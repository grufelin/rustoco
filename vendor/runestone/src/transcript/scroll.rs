use crate::theme::ResolvedAppearance;
use rune::{El, Icon, ScrollSpec, Tx, col, el};
use rune_kit_core::{IconButton, scroll_bar};
use std::{cell::Cell, rc::Rc};

static DOWN: Icon = Icon {
    name: "transcript-latest",
    view: 24.,
    body: r#"<path d="M12 4v16m-7-7 7 7 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Keep one handle alongside each thread. Virtual row callbacks retain only
/// view state, never the conversation or a copy of the message list.
pub struct Transcript {
    pub(super) key: String,
    // Following is the intent for new output. Bottom describes the last drawn frame.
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

    fn detach(&self, tx: &mut Tx) {
        self.following.set(false);
        tx.release_stick_bottom(&self.key);
    }

    pub(super) fn disclosure_changed(&self, last: bool, header: &str, tx: &mut Tx) {
        if last && self.bottom.get() {
            self.latest(tx);
        } else {
            self.detach(tx);
            tx.keep_on_screen(header);
        }
    }

    pub(super) fn track_row<S: 'static>(self: &Rc<Self>, id: u64, row: El) -> El {
        let reader = self.clone();
        row.on_drawn_layout_tx(move |_: &mut S, rect, tx| {
            // A pixel offset into the whole list drifts when unmounted rows revert to estimates.
            let y = rect[1] - reader.viewport_y.get();
            if y <= 0. && y + rect[3] > 0. {
                reader.anchor.set(Some((id, y)));
            }
            tx.live_only();
        })
    }

    fn scroll_key(&self, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if tx.key_on_focused() || ev.mods != rune::Mods::default() {
            return false;
        }
        let delta = match ev.key {
            rune::Key::Up => -40.,
            rune::Key::Down => 40.,
            _ => return false,
        };
        if delta < 0. {
            self.detach(tx);
        }
        let next = (self.offset_y.get() + delta).max(0.);
        tx.scroll_to_y(&self.key, next);
        tx.live_only();
        true
    }

    pub(super) fn viewport<S: 'static>(self: &Rc<Self>, list: El) -> El {
        let watch = self.clone();
        let viewport_pos = self.clone();
        let edge = self.clone();
        let key_scroll = self.clone();
        col()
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
            .on_key_any(move |ev, tx| key_scroll.scroll_key(ev, tx))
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
            .child(list)
    }

    pub(super) fn frame<S: 'static>(
        self: &Rc<Self>,
        style: &ResolvedAppearance<'_>,
        viewport: El,
    ) -> El {
        let k = style.window();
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
