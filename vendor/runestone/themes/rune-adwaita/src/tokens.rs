//! Adwaita semantic tokens loaded from the crate-local `tokens.json`.

use std::sync::OnceLock;

use rune::Color;
use serde::Deserialize;

/// Raw Adwaita token document bundled with this crate.
pub const TOKENS_JSON: &str = include_str!("../tokens.json");

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceTokens {
    pub window: Color,
    pub panel: Color,
    pub recessed: Color,
    pub control: Color,
    pub control_hover: Color,
    pub control_active: Color,
    pub elevated: Color,
    pub selected: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FgTokens {
    pub primary: Color,
    pub secondary: Color,
    pub muted: Color,
    pub disabled: Color,
    pub on_accent: Color,
    pub on_selected: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderTokens {
    pub subtle: Color,
    pub default: Color,
    pub strong: Color,
    pub focus: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AccentTokens {
    pub fill: Color,
    pub hover: Color,
    pub active: Color,
    pub subtle: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusTokens {
    pub info: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropTokens {
    pub window: Color,
    pub fg: Color,
    pub selected: Color,
    pub panel: Color,
    pub header: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CustomColors {
    pub header: Color,
    pub card: Color,
    pub dialog: Color,
    pub hover: Color,
    pub error_text: Color,
    pub accent_text: Color,
    pub wave: Color,
    pub canvas: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeSizes {
    pub xs: f32,
    pub sm: f32,
    pub base: f32,
    pub lg: f32,
    pub title: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeWeights {
    pub regular: f32,
    pub medium: f32,
    pub bold: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineHeights {
    pub tight: f32,
    pub normal: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetricTokens {
    pub control_height: f32,
    pub control_height_sm: f32,
    pub padding_x: f32,
    pub padding_y: f32,
    pub gap: f32,
    pub panel_padding: f32,
    pub scrollbar_width: f32,
    pub icon_size: f32,
    pub header_height: f32,
    pub row_height: f32,
    pub sidebar_width: f32,
    pub track_height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadiusTokens {
    pub none: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub window: f32,
    pub round: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderMetrics {
    pub width: f32,
    pub focus_width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionTokens {
    pub fast_s: f32,
    pub normal_s: f32,
}

/// Complete resolved Adwaita token set for one appearance (`light` or `dark`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdwaitaTokens {
    pub dark: bool,
    pub backdrop: bool,
    pub surface: SurfaceTokens,
    pub fg: FgTokens,
    pub border: BorderTokens,
    pub accent: AccentTokens,
    pub status: StatusTokens,
    pub backdrop_palette: BackdropTokens,
    pub custom: CustomColors,
    pub sizes: TypeSizes,
    pub weights: TypeWeights,
    pub line_heights: LineHeights,
    pub metrics: MetricTokens,
    pub radius: RadiusTokens,
    pub border_metrics: BorderMetrics,
    pub motion: MotionTokens,
    /// Raw hex strings preserved for swatch labels and diagnostics.
    pub hex: TokenHexes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenHexes {
    pub window: &'static str,
    pub panel: &'static str,
    pub recessed: &'static str,
    pub control: &'static str,
    pub elevated: &'static str,
    pub accent: &'static str,
    pub success: &'static str,
    pub warning: &'static str,
    pub danger: &'static str,
}

impl AdwaitaTokens {
    /// Returns a copy adjusted for an unfocused (backdrop) window: window and document content stay
    /// intact while headerbar chrome returns to the window fill with dimmed ink and the sidebar
    /// shifts to its backdrop surface and selection tint.
    pub fn with_backdrop(mut self, unfocused: bool) -> Self {
        if self.backdrop && !unfocused {
            let active = tokens(self.dark);
            self.surface.window = active.surface.window;
            self.surface.panel = active.surface.panel;
            self.surface.selected = active.surface.selected;
            self.custom.header = active.custom.header;
        }
        self.backdrop = unfocused;
        if unfocused {
            self.surface.window = self.backdrop_palette.window;
            self.surface.panel = self.backdrop_palette.panel;
            self.surface.selected = self.backdrop_palette.selected;
            self.custom.header = self.backdrop_palette.header;
        }
        self
    }

    /// Foreground color used by headerbar titles and buttons.
    pub fn header_fg(&self) -> Color {
        if self.backdrop {
            self.backdrop_palette.fg
        } else {
            self.fg.primary
        }
    }

    /// Close button background fill inside the window headerbar.
    pub fn close_button_fill(&self) -> Color {
        if self.backdrop {
            self.border.subtle
        } else {
            self.surface.control
        }
    }

    /// Selected segment background inside a segmented control (`elevated` in light, `controlActive` in dark).
    pub fn segment_selected_fill(&self) -> Color {
        if self.dark {
            self.surface.control_active
        } else {
            self.surface.elevated
        }
    }

    /// Control fill inside grouped cards (dark mode steps up to `controlHover` for contrast).
    pub fn card_control_fill(&self) -> Color {
        if self.dark {
            self.surface.control_hover
        } else {
            self.surface.control
        }
    }

    /// Danger button hover fill (`color-mix(in srgb, danger, white 10%)`).
    pub fn danger_hover(&self) -> Color {
        mix_srgb(self.status.danger, Color::WHITE, 0.10)
    }

    /// Danger button active fill (`color-mix(in srgb, danger, black 20%)`).
    pub fn danger_active(&self) -> Color {
        mix_srgb(self.status.danger, Color::BLACK, 0.20)
    }
}

/// Mixes two opaque colors in sRGB space (`t = 0.0` returns `a`, `t = 1.0` returns `b`).
pub(crate) fn mix_srgb(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let mix = |ca: f32, cb: f32| {
        let sa = rune::theme::srgb_encode(ca);
        let sb = rune::theme::srgb_encode(cb);
        rune::theme::srgb_decode(sa + (sb - sa) * t)
    };
    Color {
        r: mix(a.r, b.r),
        g: mix(a.g, b.g),
        b: mix(a.b, b.b),
        a: a.a + (b.a - a.a) * t,
    }
}

/// Returns the canonical Adwaita tokens for `light` (`dark = false`) or `dark` (`dark = true`).
pub fn tokens(dark: bool) -> &'static AdwaitaTokens {
    static LIGHT: OnceLock<AdwaitaTokens> = OnceLock::new();
    static DARK: OnceLock<AdwaitaTokens> = OnceLock::new();
    if dark {
        DARK.get_or_init(|| parse_tokens(true))
    } else {
        LIGHT.get_or_init(|| parse_tokens(false))
    }
}

/// Returns tokens for `(dark, backdrop)`.
pub fn tokens_for(dark: bool, backdrop: bool) -> AdwaitaTokens {
    tokens(dark).with_backdrop(backdrop)
}

#[derive(Deserialize)]
struct RawDoc {
    modes: RawModes,
    typography: RawTypography,
    metrics: RawMetrics,
    radius: RawRadius,
    border: RawBorderMetrics,
    motion: RawMotion,
    custom: RawCustomMetrics,
}

#[derive(Deserialize)]
struct RawModes {
    light: RawMode,
    dark: RawMode,
}

#[derive(Deserialize)]
struct RawMode {
    color: RawColors,
    custom: RawCustomColors,
}

#[derive(Deserialize)]
struct RawColors {
    surface: RawSurface,
    fg: RawFg,
    border: RawBorder,
    accent: RawAccent,
    status: RawStatus,
    backdrop: RawBackdrop,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSurface {
    window: String,
    panel: String,
    recessed: String,
    control: String,
    control_hover: String,
    control_active: String,
    elevated: String,
    selected: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFg {
    primary: String,
    secondary: String,
    muted: String,
    disabled: String,
    on_accent: String,
    on_selected: String,
}

#[derive(Deserialize)]
struct RawBorder {
    subtle: String,
    default: String,
    strong: String,
    focus: String,
}

#[derive(Deserialize)]
struct RawAccent {
    fill: String,
    hover: String,
    active: String,
    subtle: String,
}

#[derive(Deserialize)]
struct RawStatus {
    info: String,
    success: String,
    warning: String,
    danger: String,
}

#[derive(Deserialize)]
struct RawBackdrop {
    window: String,
    fg: String,
    selected: String,
    panel: String,
    header: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCustomColors {
    header: String,
    card: String,
    dialog: String,
    hover: String,
    error_text: String,
    accent_text: String,
    wave: String,
    canvas: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTypography {
    size: RawTypeSizes,
    weight: RawTypeWeights,
    line_height: RawLineHeights,
}

#[derive(Deserialize)]
struct RawTypeSizes {
    xs: String,
    sm: String,
    base: String,
    lg: String,
    title: String,
}

#[derive(Deserialize)]
struct RawTypeWeights {
    regular: f32,
    medium: f32,
    bold: f32,
}

#[derive(Deserialize)]
struct RawLineHeights {
    tight: f32,
    normal: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMetrics {
    control_height: String,
    control_height_sm: String,
    padding_x: String,
    padding_y: String,
    gap: String,
    panel_padding: String,
    scrollbar_width: String,
    icon_size: String,
}

#[derive(Deserialize)]
struct RawRadius {
    none: String,
    sm: String,
    md: String,
    lg: String,
    window: String,
    round: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBorderMetrics {
    width: String,
    focus_width: String,
}

#[derive(Deserialize)]
struct RawMotion {
    fast: String,
    normal: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCustomMetrics {
    header_height: String,
    row_height: String,
    sidebar_width: String,
    track_height: String,
}

fn parse_hex(s: &str) -> Color {
    rune::color::hex(s).unwrap_or_else(|| panic!("invalid hex color in Adwaita tokens.json: {s:?}"))
}

fn parse_px(s: &str) -> f32 {
    s.strip_suffix("px")
        .unwrap_or(s)
        .parse::<f32>()
        .unwrap_or_else(|e| panic!("invalid px value {s:?} in Adwaita tokens.json: {e}"))
}

fn parse_ms_to_s(s: &str) -> f32 {
    s.strip_suffix("ms")
        .unwrap_or(s)
        .parse::<f32>()
        .unwrap_or_else(|e| panic!("invalid ms value {s:?} in Adwaita tokens.json: {e}"))
        / 1000.0
}

fn leak_str(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn parse_tokens(dark: bool) -> AdwaitaTokens {
    let doc: RawDoc =
        serde_json::from_str(TOKENS_JSON).expect("tokens.json should parse cleanly");
    let mode = if dark {
        doc.modes.dark
    } else {
        doc.modes.light
    };
    let c = mode.color;
    let hex = TokenHexes {
        window: leak_str(c.surface.window.clone()),
        panel: leak_str(c.surface.panel.clone()),
        recessed: leak_str(c.surface.recessed.clone()),
        control: leak_str(c.surface.control.clone()),
        elevated: leak_str(c.surface.elevated.clone()),
        accent: leak_str(c.accent.fill.clone()),
        success: leak_str(c.status.success.clone()),
        warning: leak_str(c.status.warning.clone()),
        danger: leak_str(c.status.danger.clone()),
    };
    AdwaitaTokens {
        dark,
        backdrop: false,
        surface: SurfaceTokens {
            window: parse_hex(&c.surface.window),
            panel: parse_hex(&c.surface.panel),
            recessed: parse_hex(&c.surface.recessed),
            control: parse_hex(&c.surface.control),
            control_hover: parse_hex(&c.surface.control_hover),
            control_active: parse_hex(&c.surface.control_active),
            elevated: parse_hex(&c.surface.elevated),
            selected: parse_hex(&c.surface.selected),
        },
        fg: FgTokens {
            primary: parse_hex(&c.fg.primary),
            secondary: parse_hex(&c.fg.secondary),
            muted: parse_hex(&c.fg.muted),
            disabled: parse_hex(&c.fg.disabled),
            on_accent: parse_hex(&c.fg.on_accent),
            on_selected: parse_hex(&c.fg.on_selected),
        },
        border: BorderTokens {
            subtle: parse_hex(&c.border.subtle),
            default: parse_hex(&c.border.default),
            strong: parse_hex(&c.border.strong),
            focus: parse_hex(&c.border.focus),
        },
        accent: AccentTokens {
            fill: parse_hex(&c.accent.fill),
            hover: parse_hex(&c.accent.hover),
            active: parse_hex(&c.accent.active),
            subtle: parse_hex(&c.accent.subtle),
        },
        status: StatusTokens {
            info: parse_hex(&c.status.info),
            success: parse_hex(&c.status.success),
            warning: parse_hex(&c.status.warning),
            danger: parse_hex(&c.status.danger),
        },
        backdrop_palette: BackdropTokens {
            window: parse_hex(&c.backdrop.window),
            fg: parse_hex(&c.backdrop.fg),
            selected: parse_hex(&c.backdrop.selected),
            panel: parse_hex(&c.backdrop.panel),
            header: parse_hex(&c.backdrop.header),
        },
        custom: CustomColors {
            header: parse_hex(&mode.custom.header),
            card: parse_hex(&mode.custom.card),
            dialog: parse_hex(&mode.custom.dialog),
            hover: parse_hex(&mode.custom.hover),
            error_text: parse_hex(&mode.custom.error_text),
            accent_text: parse_hex(&mode.custom.accent_text),
            wave: parse_hex(&mode.custom.wave),
            canvas: parse_hex(&mode.custom.canvas),
        },
        sizes: TypeSizes {
            xs: parse_px(&doc.typography.size.xs),
            sm: parse_px(&doc.typography.size.sm),
            base: parse_px(&doc.typography.size.base),
            lg: parse_px(&doc.typography.size.lg),
            title: parse_px(&doc.typography.size.title),
        },
        weights: TypeWeights {
            regular: doc.typography.weight.regular,
            medium: doc.typography.weight.medium,
            bold: doc.typography.weight.bold,
        },
        line_heights: LineHeights {
            tight: doc.typography.line_height.tight,
            normal: doc.typography.line_height.normal,
        },
        metrics: MetricTokens {
            control_height: parse_px(&doc.metrics.control_height),
            control_height_sm: parse_px(&doc.metrics.control_height_sm),
            padding_x: parse_px(&doc.metrics.padding_x),
            padding_y: parse_px(&doc.metrics.padding_y),
            gap: parse_px(&doc.metrics.gap),
            panel_padding: parse_px(&doc.metrics.panel_padding),
            scrollbar_width: parse_px(&doc.metrics.scrollbar_width),
            icon_size: parse_px(&doc.metrics.icon_size),
            header_height: parse_px(&doc.custom.header_height),
            row_height: parse_px(&doc.custom.row_height),
            sidebar_width: parse_px(&doc.custom.sidebar_width),
            track_height: parse_px(&doc.custom.track_height),
        },
        radius: RadiusTokens {
            none: parse_px(&doc.radius.none),
            sm: parse_px(&doc.radius.sm),
            md: parse_px(&doc.radius.md),
            lg: parse_px(&doc.radius.lg),
            window: parse_px(&doc.radius.window),
            round: parse_px(&doc.radius.round),
        },
        border_metrics: BorderMetrics {
            width: parse_px(&doc.border.width),
            focus_width: parse_px(&doc.border.focus_width),
        },
        motion: MotionTokens {
            fast_s: parse_ms_to_s(&doc.motion.fast),
            normal_s: parse_ms_to_s(&doc.motion.normal),
        },
        hex,
    }
}
