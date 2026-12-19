use rune::{ColorScheme, Cx, FontSmoothing, Tx, text::SmoothingSupport};
use crate::theme::{Theme, WindowTheme};
use rune_kit_core::{KitEnv, KitTheme};

pub struct Appearance {
    theme: Theme,
    scheme: ColorScheme,
    base: Option<f32>,
    weight: Option<f32>,
    smoothing: FontSmoothing,
    pub reduced_motion: Option<bool>,
    pub(crate) backdrop: bool,
    variants: [[WindowTheme; 2]; 2],
}

impl Appearance {
    pub fn new(theme: Theme) -> Self {
        Self {
            variants: variants(&theme, ColorScheme::System, None, None),
            theme,
            scheme: ColorScheme::System,
            base: None,
            weight: None,
            smoothing: FontSmoothing::default(),
            reduced_motion: None,
            backdrop: false,
        }
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }
    pub fn scheme(&self) -> ColorScheme {
        self.scheme
    }
    pub fn base_size(&self) -> Option<f32> {
        self.base
    }
    pub fn smoothing(&self) -> FontSmoothing {
        self.smoothing
    }

    pub fn set_theme(&mut self, theme: Theme, tx: &mut Tx) {
        tx.set_font_families(theme.families.0, theme.families.1);
        self.theme = theme;
        self.refresh();
    }
    pub fn set_scheme(&mut self, scheme: ColorScheme, tx: &mut Tx) {
        tx.set_color_scheme(scheme);
        self.scheme = scheme;
        self.refresh();
    }
    /// Set the initial color scheme before a `Tx` is available (e.g. during app startup).
    /// Pair with `rune::App::color_scheme` so native window chrome matches at launch.
    pub fn set_initial_scheme(&mut self, scheme: ColorScheme) {
        self.scheme = scheme;
        self.refresh();
    }
    /// Logical points before the user's system text scale. None restores theme size.
    pub fn set_base_size(&mut self, points: Option<f32>) {
        self.base = points.filter(|v| v.is_finite() && *v > 0.);
        self.refresh();
    }
    /// Override UI and body weights together, leaving explicit rich-text emphasis to the renderer.
    pub fn set_text_weight(&mut self, weight: Option<f32>) {
        self.weight = weight.filter(|v| (1.0..=1000.0).contains(v));
        self.refresh();
    }
    pub fn text_weight(&self) -> Option<f32> {
        self.weight
    }

    fn refresh(&mut self) {
        self.variants = variants(&self.theme, self.scheme, self.base, self.weight);
    }

    pub fn set_smoothing(&mut self, mode: FontSmoothing, tx: &mut Tx) {
        self.smoothing = mode;
        tx.set_font_smoothing(mode);
    }
    /// Rune reports the last renderer's capabilities. No warning before GPU
    /// initialization does not prove that a shader or dual-source blend works.
    pub fn renderer_notice(&self) -> Option<&'static str> {
        match self.smoothing.support() {
            SmoothingSupport::No(reason) | SmoothingSupport::Fallback(reason) => Some(reason),
            _ => None,
        }
    }

    pub(crate) fn resolve<S>(&self, cx: &mut Cx<S>) -> (&WindowTheme, KitEnv) {
        cx.reduced_motion(
            self.reduced_motion
                .unwrap_or_else(|| cx.system_reduced_motion()),
        );
        let mut env = KitEnv::of(cx);
        apply_scheme(&mut env, self.scheme);
        (
            &self.variants[self.backdrop as usize][cx.is_reduced_motion() as usize],
            env,
        )
    }
}

fn apply_scheme(env: &mut KitEnv, scheme: ColorScheme) {
    match scheme {
        ColorScheme::System => (),
        ColorScheme::Dark => env.dark = true,
        ColorScheme::Light => env.dark = false,
    }
}

// The native scheme request doesn't run in a bare Runtime. Resolve all four
// scopes the same way there and in a window, retaining their identity across frames.
fn variants(
    theme: &Theme,
    scheme: ColorScheme,
    base: Option<f32>,
    weight: Option<f32>,
) -> [[WindowTheme; 2]; 2] {
    let adapt = |source: KitTheme| {
        if scheme == ColorScheme::System && base.is_none() && weight.is_none() {
            return source;
        }
        KitTheme::new(move |env| {
            let mut env = *env;
            apply_scheme(&mut env, scheme);
            let kit = source.kit(&env);
            let mut kit = match base {
                None => (*kit).clone(),
                Some(size) => {
                    kit.with_text_scale(size * kit.text_scale() / kit.ty.body.size * env.text_scale)
                }
            };
            if let Some(weight) = weight {
                let t = &mut kit.ty;
                for font in [
                    &mut t.ui,
                    &mut t.ui_medium,
                    &mut t.ui_compact,
                    &mut t.small,
                    &mut t.small_medium,
                    &mut t.body,
                    &mut t.body_medium,
                    &mut t.text_small,
                    &mut t.text_small_medium,
                    &mut t.text_xsmall,
                    &mut t.text_xsmall_medium,
                ] {
                    font.weight = weight;
                }
            }
            kit
        })
    };
    [false, true].map(|backdrop| {
        [false, true].map(|reduced| {
            let mut style = theme.variant(backdrop, reduced).clone();
            style.window = adapt(style.window);
            style.panel = adapt(style.panel);
            style.card = adapt(style.card);
            style.recessed = adapt(style.recessed);
            style
        })
    })
}
