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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overlay {
    Menu {
        anchor: &'static str,
    },
    Popover(PopoverState),
    Palette,
    Dialog {
        id: &'static str,
        title: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopoverState {
    pub id: &'static str,
    pub anchor: String,
    behavior: PopoverBehavior,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PopoverBehavior {
    Interactive { child_menu: Option<&'static str> },
    Passive,
}

impl Overlay {
    pub fn popover(id: &'static str, anchor: impl Into<String>) -> Self {
        Self::Popover(PopoverState {
            id,
            anchor: anchor.into(),
            behavior: PopoverBehavior::Interactive { child_menu: None },
        })
    }

    fn passive(&self) -> bool {
        matches!(
            self,
            Self::Popover(PopoverState {
                behavior: PopoverBehavior::Passive,
                ..
            })
        )
    }
}

#[derive(Default)]
pub struct Overlays {
    active: Option<Overlay>,
    return_editor: Option<String>,
    query: TextEdit,
    /// Unique container keys for editors that share an inner focus key, such
    /// as Rune Kit's `TextInput` and `TextArea`. A passive popover already
    /// supplies its own editor anchor.
    pub editor_anchors: &'static [&'static str],
    pub toast: Option<String>,
}

impl Overlays {
    pub fn active(&self) -> Option<&Overlay> {
        self.active.as_ref()
    }

    pub fn is_passive(&self) -> bool {
        self.active().is_some_and(Overlay::passive)
    }

    fn owns_focus(&self) -> bool {
        self.active.is_some() && !self.is_passive()
    }

    pub fn menu(&self) -> Option<&'static str> {
        let Overlay::Popover(panel) = self.active()? else {
            return None;
        };
        match panel.behavior {
            PopoverBehavior::Interactive { child_menu } => child_menu,
            PopoverBehavior::Passive => None,
        }
    }

    fn child_menu(&mut self) -> Option<&mut Option<&'static str>> {
        let Overlay::Popover(panel) = self.active.as_mut()? else {
            return None;
        };
        match &mut panel.behavior {
            PopoverBehavior::Interactive { child_menu } => Some(child_menu),
            PopoverBehavior::Passive => None,
        }
    }

    pub fn toggle_menu(&mut self, id: &'static str) {
        if let Some(menu) = self.child_menu() {
            *menu = if *menu == Some(id) { None } else { Some(id) };
        }
    }

    pub fn close_menu(&mut self) {
        if let Some(menu) = self.child_menu() {
            *menu = None;
        }
    }

    fn focused_editor(&self, tx: &Tx) -> Option<&str> {
        if let Some(Overlay::Popover(panel)) = self.active()
            && tx.focus_within(&panel.anchor)
        {
            return Some(&panel.anchor);
        }
        self.editor_anchors
            .iter()
            .copied()
            .find(|key| tx.focus_within(key))
    }

    pub fn open(&mut self, overlay: Overlay, tx: &mut Tx) {
        if overlay.passive() {
            self.show_passive(overlay);
            return;
        }
        // Keep the first return target through menu -> dialog replacements.
        // Rune saves only the leaf key, which may be "input" for several editors.
        if !self.owns_focus() {
            self.return_editor = self.focused_editor(tx).map(str::to_owned);
            if self.return_editor.is_none() {
                tx.save_menu_return_focus();
            }
        }
        match overlay {
            Overlay::Palette => {
                self.query = TextEdit::default();
                tx.focus("command-search", true);
            }
            Overlay::Menu { .. } | Overlay::Popover(_)
                if tx.by_keys() && tx.text_selection().is_none() =>
            {
                tx.focus("popup-body", true);
            }
            _ => (),
        }
        self.active = Some(overlay);
    }

    pub fn open_popover_at(&mut self, id: &'static str, anchor: impl Into<String>, tx: &mut Tx) {
        self.open(Overlay::popover(id, anchor), tx);
    }

    /// Leave focus in the editor. A late suggestion cannot replace a dialog or menu.
    pub fn open_passive_popover(&mut self, id: &'static str, anchor: impl Into<String>) {
        self.show_passive(Overlay::Popover(PopoverState {
            id,
            anchor: anchor.into(),
            behavior: PopoverBehavior::Passive,
        }));
    }

    fn show_passive(&mut self, overlay: Overlay) {
        if !self.owns_focus() {
            self.active = Some(overlay);
        }
    }

    pub fn dismiss(&mut self, tx: &mut Tx) -> bool {
        if self.child_menu().and_then(Option::take).is_some() {
            return true;
        }
        let Some(overlay) = self.active.take() else {
            return self.toast.take().is_some();
        };
        if let Some(editor) = self.return_editor.take() {
            tx.return_focus(editor, true);
        } else if !overlay.passive() {
            tx.restore_menu_return_focus();
        }
        true
    }
}

/// Keep selection and the previous focus intact through the initial pointer down.
pub fn trigger<S: Desktop>(button: El, overlay: Overlay) -> El {
    button
        .keeps_text_selection()
        .preserve_focus_on_press(true)
        .on_press(move |s: &mut S, tx: &mut Tx| s.shell_mut().overlays.open(overlay.clone(), tx))
}

fn invoke<S: Desktop>(s: &mut S, run: fn(&mut S, &mut Tx), tx: &mut Tx) {
    // Retain the original focus target when a command replaces the menu with a dialog.
    let previous = s.shell().overlays.active.clone();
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
    let Some(active) = overlays.active() else {
        return layers;
    };
    let close = |s: &mut S, tx: &mut Tx| {
        s.shell_mut().overlays.dismiss(tx);
    };
    let (anchor_key, panel) = match active {
        Overlay::Popover(panel) => (panel.anchor.as_str(), s.popover(panel.id, cx)),
        Overlay::Menu { anchor } => (*anchor, commands(s, &k, false).into()),
        Overlay::Palette | Overlay::Dialog { .. } => {
            let (id, title, body) = match active {
                Overlay::Dialog { id, title } => (*id, *title, s.dialog(id, cx)),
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
            return layers;
        }
    };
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
    if overlays.is_passive() {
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
    layers
}
