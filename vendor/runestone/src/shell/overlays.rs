use super::Desktop;
use rune::{Chord, Cx, El, ScrollSpec, TextEdit, Tx, col, text};
use rune_kit_core::{
    Button, ButtonVariant, Dialog, Kit, KitCx, Placement, Popover, TextInput, Toast, ToastRegion,
    scrim_tx,
};

/// Convert a plain element with `.into()` for the standard shell popover.
/// Select menus belong above the panel, outside its scroll clip. Track the open menu with
/// [`Overlays::toggle_menu`] for selection-safe dismissal.
pub struct Popup {
    pub body: El,
    pub placement: Placement,
    pub width: f32,
    pub max_height: f32,
    pub menus: Vec<El>,
}

impl From<El> for Popup {
    fn from(body: El) -> Self {
        Self {
            body,
            placement: Placement::BottomEnd,
            width: 316.,
            max_height: 360.,
            menus: Vec::new(),
        }
    }
}

pub struct Action<S> {
    pub id: &'static str,
    pub label: &'static str,
    pub chord: Chord,
    pub run: fn(&mut S, &mut Tx),
    in_palette: bool,
}

impl<S> Action<S> {
    /// Keep a command such as “Find a command” out of its own search results.
    pub fn menu_only(mut self) -> Self {
        self.in_palette = false;
        self
    }

    /// Shortcuts are application constants. Invalid chord syntax panics here.
    pub fn new(
        id: &'static str,
        label: &'static str,
        shortcut: &str,
        run: fn(&mut S, &mut Tx),
    ) -> Self {
        Self {
            id,
            label,
            chord: Chord::parse(shortcut).expect("invalid action shortcut"),
            run,
            in_palette: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Menu {
        anchor: &'static str,
    },
    Popover {
        anchor: &'static str,
        id: &'static str,
    },
    Palette,
    Dialog {
        id: &'static str,
        title: &'static str,
    },
}

#[derive(Default)]
pub struct Overlays {
    active: Option<Overlay>,
    anchor_override: Option<String>,
    passive: bool,
    menu: Option<&'static str>,
    query: TextEdit,
    pub toast: Option<String>,
}

impl Overlays {
    pub fn active(&self) -> Option<Overlay> {
        self.active
    }

    /// The open child menu in the active popover.
    pub fn menu(&self) -> Option<&'static str> {
        self.menu
    }

    pub fn toggle_menu(&mut self, id: &'static str) {
        self.menu = if self.menu == Some(id) {
            None
        } else {
            Some(id)
        };
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    pub fn open(&mut self, overlay: Overlay, tx: &mut Tx) {
        if self.active.is_none() {
            tx.save_menu_return_focus();
        }
        self.active = Some(overlay);
        self.anchor_override = None;
        self.passive = false;
        self.menu = None;
        match overlay {
            Overlay::Palette => {
                self.query = TextEdit::default();
                tx.focus("command-search", true);
            }
            Overlay::Menu { .. } | Overlay::Popover { .. }
                if tx.by_keys() && tx.text_selection().is_none() =>
            {
                tx.focus("popup-body", true);
            }
            _ => (),
        }
    }

    /// Open a popover anchored to a dynamic element key (e.g. a row menu button).
    pub fn open_popover_at(&mut self, id: &'static str, anchor: impl Into<String>, tx: &mut Tx) {
        self.open(Overlay::Popover { anchor: "", id }, tx);
        self.anchor_override = Some(anchor.into());
    }

    /// Open a non-blocking popover that keeps focus in the active input (e.g. autocomplete).
    pub fn open_passive_popover(&mut self, id: &'static str, anchor: impl Into<String>) {
        self.active = Some(Overlay::Popover { anchor: "", id });
        self.anchor_override = Some(anchor.into());
        self.passive = true;
        self.menu = None;
    }

    pub fn is_passive(&self) -> bool {
        self.passive && self.active.is_some()
    }

    pub fn dismiss(&mut self, tx: &mut Tx) -> bool {
        if self.menu.take().is_some() {
            true
        } else if self.active.take().is_some() {
            self.anchor_override = None;
            let was_passive = std::mem::take(&mut self.passive);
            if !was_passive {
                tx.restore_menu_return_focus();
            }
            true
        } else {
            self.toast.take().is_some()
        }
    }
}

/// Keep selection and the previous focus intact through the initial pointer down.
pub fn trigger<S: Desktop>(button: El, overlay: Overlay) -> El {
    button
        .keeps_text_selection()
        .preserve_focus_on_press(true)
        .on_press(move |s: &mut S, tx: &mut Tx| s.shell_mut().overlays.open(overlay, tx))
}

fn invoke<S: Desktop>(s: &mut S, run: fn(&mut S, &mut Tx), tx: &mut Tx) {
    // Retain the original focus target when a command replaces the menu with a dialog.
    let previous = s.shell().overlays.active;
    run(s, tx);
    if s.shell().overlays.active == previous {
        s.shell_mut().overlays.dismiss(tx);
    }
}

fn commands<S: Desktop>(s: &S, k: &Kit, search: bool) -> El {
    let overlays = &s.shell().overlays;
    let query = if search {
        overlays.query.text.trim().to_lowercase()
    } else {
        String::new()
    };
    let mut list = col().gap(3.);
    let mut first = None;
    for a in s
        .actions()
        .iter()
        .filter(|a| (!search || a.in_palette) && a.label.to_lowercase().contains(&query))
    {
        let run = a.run;
        first.get_or_insert(run);
        let item = Button::new(a.label)
            .variant(ButtonVariant::Ghost)
            .shortcut(a.chord.label())
            .show_shortcut()
            .press_on_return(true)
            .build(k)
            .key(a.id)
            .preserve_focus_on_press(true)
            .on_press(move |s: &mut S, tx: &mut Tx| invoke(s, run, tx));
        list = list.child(item);
    }
    if first.is_none() {
        list = list.child(
            text("No matching commands")
                .font(k.ty.ui)
                .color(k.c.std_text),
        );
    }
    if !search {
        return list;
    }
    let input = TextInput::new(&overlays.query)
        .placeholder("Find a command")
        .width(None)
        .on_edit(|s: &mut S| &mut s.shell_mut().overlays.query)
        .on_submit(move |s: &mut S, tx: &mut Tx| {
            if let Some(run) = first {
                invoke(s, run, tx);
            }
        })
        .build(k)
        .key("command-search");
    col().gap(8.).child(input).child(list)
}

pub(crate) fn layers<S: Desktop>(s: &S, cx: &mut Cx<S>) -> Vec<El> {
    let k = cx.kit();
    let mut layers = vec![];
    let overlays = &s.shell().overlays;
    if let Some(message) = &overlays.toast {
        let toast =
            Toast::new("toast", message).on_close(|s: &mut S| s.shell_mut().overlays.toast = None);
        layers.push(ToastRegion::new().toast(toast.build(&k)).build(&k));
    }
    let Some(active) = overlays.active else {
        return layers;
    };
    let close = |s: &mut S, tx: &mut Tx| {
        s.shell_mut().overlays.dismiss(tx);
    };
    match active {
        Overlay::Menu { anchor } | Overlay::Popover { anchor, .. } => {
            let panel = match active {
                Overlay::Popover { id, .. } => s.popover(id, cx),
                _ => commands(s, &k, false).into(),
            };
            let anchor_key = overlays.anchor_override.as_deref().unwrap_or(anchor);
            let mut popup = Vec::new();
            let mut popover = Popover::new("popup")
                .anchor_key(anchor_key)
                .open(true)
                .placement(panel.placement)
                .width(panel.width)
                .padding(8.)
                .on_close_tx(close)
                .child(
                    col()
                        .key("popup-body")
                        .max_h(panel.max_height)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(panel.body),
                );
            if overlays.passive {
                popover = popover.non_blocking_dismiss(true);
            }
            popover.build_overlay(&k, &mut popup);
            if overlays.menu().is_some() && !panel.menus.is_empty() {
                popup.push(scrim_tx("popup-menu-scrim", |s: &mut S, _| {
                    s.shell_mut().overlays.close_menu();
                }));
            }
            for layer in popup.into_iter().chain(panel.menus) {
                layers.push(layer.keeps_text_selection().preserve_focus_on_press(true));
            }
        }
        Overlay::Palette | Overlay::Dialog { .. } => {
            let (id, title, body) = match active {
                Overlay::Dialog { id, title } => (id, title, s.dialog(id, cx)),
                _ => ("palette", "Commands", commands(s, &k, true)),
            };
            Dialog::new(id, title)
                .open(true)
                .fit()
                .width(440.)
                .body_padded(true)
                .body_scrollable(true)
                .child(body)
                .on_close_tx(close)
                .build(&k, &mut layers);
        }
    }
    layers
}
