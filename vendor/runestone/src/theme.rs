//! Desktop roles outside Rune's KitEnv. Keep one Theme in app state so subtree
//! identities survive redraws. Pass ordinary KitTheme values to widget libraries.

use rune::{Anim, Color, Cx, El, Spring};
use rune_kit_core::{
    ButtonSkin, Elevation, Kit, KitEnv, KitTheme, Motion, PopupBackdrop, ScrollBarStyle,
};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Window,
    Panel,
    Card,
    Recessed,
}

/// Window furniture and action styles that Kit doesn't distinguish.
pub struct Chrome {
    pub header: Color,
    pub header_ink: Color,
    pub navigation_selection: Color,
    pub data_selection: Color,
    pub header_height: f32,
    pub row_height: f32,
    pub sidebar_width: f32,
    pub gap: f32,
    pub panel_padding: f32,
    pub scroll_bar: ScrollBarStyle,
    pub primary: ButtonSkin,
    pub destructive: ButtonSkin,
}

/// Stable Rune scopes for one combination of window activity and motion.
#[derive(Clone, Debug)]
pub struct WindowTheme {
    pub window: KitTheme,
    pub panel: KitTheme,
    pub card: KitTheme,
    pub recessed: KitTheme,
    backdrop: bool,
    reduced: bool,
    chrome: fn(&KitEnv, bool) -> Chrome,
}

/// One frame's effective environment, shared by the shell and application.
pub struct ResolvedAppearance<'a> {
    pub theme: &'a WindowTheme,
    pub env: KitEnv,
    pub chrome: Chrome,
}

impl ResolvedAppearance<'_> {
    pub fn window(&self) -> Rc<Kit> {
        self.theme.window.kit(&self.env)
    }

    pub fn panel(&self) -> Rc<Kit> {
        self.theme.panel.kit(&self.env)
    }

    pub fn card(&self) -> Rc<Kit> {
        self.theme.card.kit(&self.env)
    }

    pub fn recessed(&self) -> Rc<Kit> {
        self.theme.recessed.kit(&self.env)
    }

    pub fn reduced_motion(&self) -> bool {
        self.theme.reduced_motion()
    }
}

impl WindowTheme {
    pub fn resolve(&self, env: KitEnv) -> ResolvedAppearance<'_> {
        ResolvedAppearance {
            theme: self,
            env,
            chrome: self.chrome(&env),
        }
    }

    pub fn chrome(&self, env: &KitEnv) -> Chrome {
        let mut chrome = (self.chrome)(env, self.backdrop);
        if self.reduced {
            chrome.scroll_bar = chrome.scroll_bar.always_visible();
        }
        chrome
    }

    /// Use for app-owned effects such as spinners and scroll-edge fades.
    pub fn reduced_motion(&self) -> bool {
        self.reduced
    }

    /// Apply once around the complete window, including overlays. Rune's
    /// reduced-motion preference alone still allows short opacity transitions.
    pub fn root(&self, root: El) -> El {
        if self.reduced {
            root.instant_changes()
                .motion(Spring::NONE)
                .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        } else {
            root
        }
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub families: (&'static str, &'static str),
    variants: [[WindowTheme; 2]; 2],
}

impl Theme {
    /// The kit builder receives backdrop and reduced-motion flags, in that order.
    /// Themes can substitute flat borders before the shared effects policy runs.
    pub fn new(
        families: (&'static str, &'static str),
        build: fn(&KitEnv, Surface, bool, bool) -> Kit,
        chrome: fn(&KitEnv, bool) -> Chrome,
    ) -> Self {
        let variant = |backdrop, reduced| {
            let scope = |surface| {
                KitTheme::new(move |env| {
                    let mut kit = build(env, surface, backdrop, reduced);
                    if reduced {
                        kit.motion = Motion {
                            control: Spring::NONE,
                            overlay: Spring::NONE,
                            disclosure: Spring::NONE,
                            hover: Some((Anim::INSTANT, Anim::INSTANT)),
                            press: Some((Anim::INSTANT, Anim::INSTANT)),
                        };
                        // Rune also uses elevation for static field and menu borders.
                        let outlines = |layers: &[rune::Shadow]| {
                            layers
                                .iter()
                                .copied()
                                .filter(|s| s.blur == 0. && s.x == 0. && s.y == 0. && s.spread > 0.)
                                .collect::<Vec<_>>()
                        };
                        let mut flat =
                            Elevation::default().with_input(outlines(kit.elevation.input()));
                        flat.floating = outlines(&kit.elevation.floating);
                        kit.elevation = flat;
                        kit.metrics.popup_backdrop = Some(PopupBackdrop::NONE);
                    }
                    kit
                })
            };
            WindowTheme {
                window: scope(Surface::Window),
                panel: scope(Surface::Panel),
                card: scope(Surface::Card),
                recessed: scope(Surface::Recessed),
                backdrop,
                reduced,
                chrome,
            }
        };
        Self {
            families,
            variants: [false, true]
                .map(|backdrop| [false, true].map(|reduced| variant(backdrop, reduced))),
        }
    }

    /// Adapt each cached scope once when appearance preferences change.
    pub(crate) fn map_kits(&self, adapt: impl Fn(KitTheme) -> KitTheme) -> Self {
        let mut result = self.clone();
        for style in result.variants.iter_mut().flatten() {
            style.window = adapt(style.window.clone());
            style.panel = adapt(style.panel.clone());
            style.card = adapt(style.card.clone());
            style.recessed = adapt(style.recessed.clone());
        }
        result
    }

    /// Call after any cx.reduced_motion override for this frame.
    pub fn for_window<S>(&self, cx: &Cx<S>, backdrop: bool) -> &WindowTheme {
        self.variant(backdrop, cx.is_reduced_motion())
    }

    /// Explicit state for previews and headless consumers.
    pub fn variant(&self, backdrop: bool, reduced: bool) -> &WindowTheme {
        &self.variants[backdrop as usize][reduced as usize]
    }
}
