//! One Shell per window. The application owns its documents, tabs and actions.
mod appearance;
mod overlays;

use crate::theme::{ResolvedAppearance, Theme};
pub use appearance::Appearance;
pub use overlays::{Action, Overlay, Overlays, PopoverState, Popup, trigger};
use rune::{AppSpec, Cx, El, Key, KeyEvent, Tx, col};
use rune_kit_core::{KitCx, SplitPane, WindowTitlebar, root};

/// App-owned content is built in the window kit scope. Use the other scopes
/// on ResolvedAppearance for nested surfaces and reduced_motion() for custom loops.
pub trait Desktop: Sized + 'static {
    fn shell(&self) -> &Shell;
    fn shell_mut(&mut self) -> &mut Shell;
    fn actions(&self) -> &[Action<Self>];
    fn content(&self, cx: &mut Cx<Self>, style: &ResolvedAppearance<'_>) -> Panes;
    fn popover(&self, _id: &str, _cx: &mut Cx<Self>) -> Popup {
        rune::el().into()
    }
    fn dialog(&self, _id: &str, _cx: &mut Cx<Self>) -> El {
        rune::el()
    }
}

pub struct Shell {
    pub appearance: Appearance,
    pub overlays: Overlays,
    pub sidebar_ratio: f32,
    /// Fraction of the space after the sidebar occupied by main.
    pub main_ratio: f32,
}

impl Shell {
    pub fn new(theme: Theme) -> Self {
        Self {
            appearance: Appearance::new(theme),
            overlays: Overlays::default(),
            sidebar_ratio: 0.22,
            main_ratio: 0.68,
        }
    }
}

pub struct Panes {
    pub header: Option<WindowTitlebar>,
    pub sidebar: El,
    pub tabs: Option<El>,
    pub main: El,
    pub secondary: Option<El>,
}

/// Apply to a scroll viewport after attaching its ScrollSpec.
pub fn scroll_edges(style: &ResolvedAppearance<'_>, viewport: El, width: f32) -> El {
    viewport.scroll_edge_fade(if style.reduced_motion() { 0. } else { width })
}

/// Pass the same launch theme that the state constructor installs.
pub fn spec<S: Desktop>(
    title: &'static str,
    size: (f32, f32),
    theme: &Theme,
    init: fn() -> S,
) -> AppSpec<S> {
    AppSpec {
        families: theme.families,
        on_key: Some(on_key),
        ..AppSpec::new(title, size, init, view)
    }
}

pub fn on_key<S: Desktop>(s: &mut S, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        return s.shell_mut().overlays.dismiss(tx);
    }
    if s.shell().overlays.active().is_some() {
        return false;
    }
    if let Some(a) = s.actions().iter().find(|a| a.chord.matches_tx(event, tx)) {
        (a.run)(s, tx);
        return true;
    }
    false
}

pub fn view<S: Desktop>(s: &S, cx: &mut Cx<S>) -> El {
    let shell = s.shell();
    let style = shell.appearance.resolve(cx);
    let chrome = &style.chrome;
    cx.with_kit(&style.theme.window, |cx| {
        let k = cx.kit();
        let panes = s.content(cx, &style);
        let header = panes.header.map(|bar| {
            bar.height(chrome.header_height.max(k.ty.ui.size + 26.))
                .fill(chrome.header)
                .build(&k)
        });
        let mut main = col().key("main").role("main").fill(k.c.page);
        if let Some(tabs) = panes.tabs {
            main = main.child(
                tabs.h(chrome.row_height.max(k.ty.ui.size + 20.))
                    .grow(0.)
                    .shrink_by(0.),
            );
        }
        main = main.child(panes.main.grow(1.).min_h(0.));
        if let Some(panel) = panes.secondary {
            main = SplitPane::horizontal(shell.main_ratio, main, panel)
                .key("secondary")
                .label("Resize secondary panel")
                .tab_stop(true)
                .min_sizes(200., 180.)
                .on_change(|s: &mut S, r| s.shell_mut().main_ratio = r)
                .build(&k);
        }
        let split = SplitPane::horizontal(shell.sidebar_ratio, panes.sidebar, main)
            .key("sidebar")
            .label("Resize sidebar")
            .tab_stop(true)
            .min_sizes(140., 300.)
            .on_change(|s: &mut S, r| s.shell_mut().sidebar_ratio = r)
            .build(&k);
        let body = col()
            .fill(k.c.page)
            .children(header)
            .child(split.grow(1.).min_h(0.))
            .on_window_focus(|s: &mut S, focused, _| s.shell_mut().appearance.backdrop = !focused);
        style.theme.root(root(body, overlays::layers(s, cx)))
    })
}
