//! Maps canonical [`AdwaitaTokens`] onto `rune-kit`'s [`Kit`], [`Palette`], [`Metrics`],
//! [`ButtonSkin`], and [`Glyphs`].

use std::sync::OnceLock;

use rune::{Color, Curve, Easing, Shadow, Spring, TextStyle};
use rune_kit::{
    BadgeMetrics, ButtonMetrics, ButtonSkin, BySize, CalloutMetrics, CheckboxColors, DialogMetrics,
    Elevation, FieldMetrics, FocusRingMetrics, Glyphs, IconButtonLook, IconButtonMetrics,
    ImageZoomMetrics, KeybindMetrics, Kit, MenuCheckPlacement, MenuMetrics, Metrics, Motion,
    Palette, PopoverMetrics, PopupBackdrop, PopupRowMetrics, ProgressMetrics, RadioLook, Radius,
    ScrollBarStyle, SegmentedMetrics, SelectMetrics, StandardSwitchMetrics, StateColors,
    SwitchLook, SwitchMetrics, TextAreaMetrics, TextRole, TextRoles, Type,
};

use crate::icons;
use crate::tokens::{AdwaitaTokens, mix_srgb, tokens, tokens_for};
use runestone::theme::{Chrome, Surface, Theme};

/// `AppSpec::families` matching `kits/adwaita/tokens.json` typography fallbacks.
pub const FAMILIES: (&str, &str) = (
    "Adwaita Sans, Cantarell, Inter, system-ui, sans-serif",
    "Adwaita Mono, JetBrains Mono, ui-monospace, monospace",
);

/// Component glyphs matching Adwaita's clean 2px stroke style.
pub const GLYPHS: Glyphs = Glyphs {
    check: &icons::CHECK_MARK,
    check_small: &icons::CHECK_MARK,
    chevron_down: &icons::CHEVRON_DOWN,
    close: &icons::CLOSE,
    clear: &icons::CLOSE,
    search: &icons::SEARCH,
    dash: &icons::DASH_MARK,
    chevron_up: &icons::CHEVRON_UP,
    caret_right: &icons::RIGHT,
    triangle_right: &icons::RIGHT,
    triangle_down: &icons::CHEVRON_DOWN,
    copy: &icons::COPY,
    lock: &icons::LOCK,
    eye: &icons::EYE,
    eye_off: &icons::EYE_OFF,
    circle_x: &icons::CIRCLE_X,
};

/// Construct once per application. Each surface follows Rune's window environment.
pub fn theme() -> Theme {
    Theme::new(
        FAMILIES,
        |env, surface, backdrop, reduced| {
            let t = tokens_for(env.dark, backdrop);
            let mut k = on_surface(&t, surface, reduced);
            if env.increased_contrast {
                k = k.increased_contrast();
            }
            if env.text_scale != 1.0 {
                k = k.with_text_scale(env.text_scale);
            }
            k
        },
        |env, backdrop| {
            let t = tokens_for(env.dark, backdrop);
            Chrome {
                header: t.custom.header,
                header_ink: t.header_fg(),
                navigation_selection: t.surface.selected,
                data_selection: t.accent.subtle,
                header_height: t.metrics.header_height,
                row_height: t.metrics.row_height,
                sidebar_width: t.metrics.sidebar_width,
                gap: t.metrics.gap,
                panel_padding: t.metrics.panel_padding,
                scroll_bar: ScrollBarStyle::native(t.border.strong, t.fg.muted)
                    .inside()
                    .width(t.metrics.scrollbar_width)
                    .hover_width(t.metrics.scrollbar_width),
                primary: primary_skin(&t),
                destructive: danger_skin(&t),
            }
        },
    )
}

/// Fixed previews. Use theme() in views that follow the host.
pub fn kit(dark: bool) -> &'static Kit {
    static KITS: [OnceLock<Kit>; 2] = [const { OnceLock::new() }; 2];
    KITS[dark as usize].get_or_init(|| build_kit(tokens(dark)))
}

pub fn kit_on_card(dark: bool) -> &'static Kit {
    static KITS: [OnceLock<Kit>; 2] = [const { OnceLock::new() }; 2];
    KITS[dark as usize].get_or_init(|| on_surface(tokens(dark), Surface::Card, false))
}

pub fn kit_recessed(dark: bool) -> &'static Kit {
    static KITS: [OnceLock<Kit>; 2] = [const { OnceLock::new() }; 2];
    KITS[dark as usize].get_or_init(|| on_surface(tokens(dark), Surface::Recessed, false))
}

/// Builds a [`Kit`] directly from any [`AdwaitaTokens`] value (including backdrop-adjusted tokens).
pub fn build_kit(t: &AdwaitaTokens) -> Kit {
    on_surface(t, Surface::Window, false)
}

fn on_surface(t: &AdwaitaTokens, surface: Surface, reduced: bool) -> Kit {
    let (elevation, popup_edge) = elevation(t, reduced);
    let mut k = Kit {
        dark: t.dark,
        c: palette(t, surface, reduced),
        elevation,
        glyph: GLYPHS,
        ty: typography(t),
        radius: radii(t),
        motion: motion(t),
        blend_over: None,
        ring: None,
        invalid_text: false,
        segments_fit_labels: true,
        popover_escape: true,
        forced: None,
        metrics: Metrics::default(),
        roles: TextRoles::default()
            .with(TextRole::Meta, t.fg.secondary)
            .with(TextRole::Link, t.custom.accent_text)
            .with(TextRole::Code, t.fg.primary)
            .with(TextRole::Added, t.status.success)
            .with(TextRole::Removed, t.status.danger)
            .with(TextRole::Error, t.custom.error_text),
    };

    control_metrics(&mut k, t);
    overlay_metrics(&mut k, t, surface, popup_edge);
    k
}

fn palette(t: &AdwaitaTokens, surface: Surface, reduced: bool) -> Palette {
    let page = match surface {
        Surface::Window => t.surface.window,
        Surface::Panel => t.surface.panel,
        Surface::Card => t.custom.card,
        Surface::Recessed => t.surface.recessed,
    };
    let control = if surface == Surface::Card {
        t.card_control_fill()
    } else {
        t.surface.control
    };
    let status_bg = |status: Color| mix_srgb(page, status, 0.14);
    Palette {
        page,
        bg_base: if surface == Surface::Recessed {
            page
        } else {
            control
        },
        bg_deep: t.surface.recessed,
        // Select lists can sit directly on a popover (surface_raised).
        layer_01: if reduced && t.dark {
            mix_srgb(t.surface.elevated, t.fg.primary, 0.04)
        } else {
            t.surface.elevated
        },
        layer_02: t.custom.card,
        layer_03: t.surface.control,
        layer_04: t.surface.control_active,
        bg_inverse: t.fg.primary,
        bg_contrast: t.accent.fill,
        bg_button_neutral: control,
        bg_icon_button_contrast: t.accent.fill,
        bg_accent: t.accent.fill,
        submit_highlight: Color::TRANSPARENT,
        submit_hover: t.accent.hover,
        submit_fg: t.fg.on_accent,
        submit_icon: t.fg.on_accent,
        text_base: t.fg.primary,
        text_muted: t.fg.secondary,
        text_faint: t.fg.muted,
        text_inverse: t.fg.on_accent,
        text_contrast: t.fg.on_accent,
        text_accent: t.custom.accent_text,
        icon_base: t.fg.primary,
        icon_muted: t.fg.secondary,
        icon_faint: t.fg.muted,
        icon_inverse: t.fg.on_accent,
        icon_contrast: t.fg.on_accent,
        icon_accent: t.custom.accent_text,
        border_muted: t.border.subtle,
        border_base: t.border.default,
        border_strong: t.border.strong,
        border_focus: t.border.focus,
        hover: t.surface.control_hover,
        pressed: t.surface.control_active,
        contrast_hover: t.accent.hover,
        contrast_pressed: t.accent.active,
        scrim: t.custom.canvas,
        depth_top: Color::TRANSPARENT,
        depth_bottom: Color::TRANSPARENT,
        white: Color::WHITE,
        black: Color::BLACK,
        knob: t.fg.on_accent,
        knob_on: t.fg.on_accent,
        success: StateColors {
            bg: status_bg(t.status.success),
            fg: t.status.success,
            border: t.status.success,
            icon: t.status.success,
        },
        warning: StateColors {
            bg: status_bg(t.status.warning),
            fg: t.status.warning,
            border: t.status.warning,
            icon: t.status.warning,
        },
        danger: StateColors {
            bg: status_bg(t.status.danger),
            fg: t.custom.error_text,
            border: t.status.danger,
            icon: t.status.danger,
        },
        info: StateColors {
            bg: t.accent.subtle,
            fg: t.fg.primary,
            border: t.accent.fill,
            icon: t.custom.accent_text,
        },
        surface_base: control,
        surface_weak: t.surface.panel,
        surface_hover: t.surface.control_hover,
        surface_raised: t.surface.elevated,
        surface_raised_base: t.custom.card,
        surface_raised_hover: t.surface.control_hover,
        surface_float: t.surface.elevated,
        surface_disabled: t.surface.control,
        border_weak: t.border.default,
        border_hover: t.border.strong,
        border_active: t.accent.fill,
        border_disabled: t.border.subtle,
        text_strong: t.fg.primary,
        text_weak: t.fg.secondary,
        text_invert_strong: t.fg.on_accent,
        icon_weaker: t.fg.muted,
        std_border: t.border.default,
        std_icon: t.fg.secondary,
        std_icon_invert: t.fg.on_accent,
        std_icon_strong: t.fg.primary,
        std_text: t.fg.primary,
    }
}

fn typography(t: &AdwaitaTokens) -> Type {
    let lh_normal = (t.sizes.base * t.line_heights.normal * 2.0).round() / 2.0;
    let lh_sm = (t.sizes.sm * t.line_heights.normal * 2.0).round() / 2.0;
    Type {
        ui: TextStyle::new(t.sizes.base, t.weights.regular).lh(lh_normal),
        ui_medium: TextStyle::new(t.sizes.base, t.weights.bold).lh(lh_normal),
        ui_compact: TextStyle::new(t.sizes.base, t.weights.regular).lh(20.0),
        small: TextStyle::new(t.sizes.sm, t.weights.regular).lh(lh_sm),
        small_medium: TextStyle::new(t.sizes.sm, t.weights.bold).lh(lh_sm),
        body: TextStyle::new(t.sizes.base, t.weights.regular).lh(lh_normal),
        body_medium: TextStyle::new(t.sizes.base, t.weights.medium).lh(lh_normal),
        text_small: TextStyle::new(t.sizes.base, t.weights.regular).lh(lh_normal),
        text_small_medium: TextStyle::new(t.sizes.base, t.weights.bold).lh(lh_normal),
        text_xsmall: TextStyle::new(t.sizes.sm, t.weights.regular).lh(lh_sm),
        text_xsmall_medium: TextStyle::new(t.sizes.sm, t.weights.bold).lh(lh_sm),
        mono: TextStyle::new(t.sizes.sm, t.weights.regular)
            .mono()
            .lh(lh_sm),
    }
}

fn radii(t: &AdwaitaTokens) -> Radius {
    Radius {
        xs: 4.0,
        sm: t.radius.sm,
        md: t.radius.md,
        lg: t.radius.lg,
        xl: t.radius.window,
    }
}

fn motion(t: &AdwaitaTokens) -> Motion {
    // Adwaita motion: 200ms ease-out fills, 100ms switch travel. Reduced motion skips both automatically.
    let fill_tween = Curve::tween(t.motion.normal_s, Easing::EASE_OUT);
    Motion {
        control: Spring::new(t.motion.fast_s, 0.0),
        overlay: Spring::new(t.motion.normal_s, 0.0),
        disclosure: Spring::new(t.motion.normal_s, 0.0),
        hover: None,
        press: None,
    }
    .hover_motion(fill_tween, fill_tween)
    .press_motion(fill_tween, fill_tween)
}

fn elevation(t: &AdwaitaTokens, reduced: bool) -> (Elevation, Color) {
    // Select draws its edge via elevation. Popover has a real border of its own.
    let outline = |color| Shadow {
        spread: t.border_metrics.width,
        color,
        inset: true,
        ..Default::default()
    };
    let field_edge = mix_srgb(t.border.default, t.border.strong, 0.45);
    let mut elevation = Elevation::default().with_input(vec![outline(field_edge)]);
    let popup_edge = if reduced {
        t.border.strong
    } else {
        // libadwaita 1.10, stylesheet/widgets/_popovers.scss, popover > contents.
        let drop = |y, blur, spread, opacity| Shadow {
            y,
            blur,
            spread,
            color: Color::BLACK.alpha(opacity),
            ..Default::default()
        };
        elevation.md = vec![drop(1., 5., 1., 0.09), drop(2., 14., 3., 0.05)];
        Color::BLACK.alpha(0.05)
    };
    elevation.floating.push(outline(popup_edge));
    elevation.floating.extend_from_slice(&elevation.md);
    (elevation, popup_edge)
}

fn control_metrics(k: &mut Kit, t: &AdwaitaTokens) {
    let btn = |height, padding_x, radius| ButtonMetrics {
        height,
        padding_x,
        radius,
        icon: t.metrics.icon_size,
    };
    let ib = |size, radius| IconButtonMetrics {
        size,
        radius,
        icon: t.metrics.icon_size,
    };
    let sw = SwitchMetrics {
        track_width: 48.0,
        track_height: t.metrics.control_height_sm,
        knob_width: 20.0,
        knob_height: 20.0,
        inset: 3.0,
    };

    k.metrics.button = Some(BySize {
        mini: btn(t.metrics.control_height_sm, 10.0, t.radius.md),
        small: btn(t.metrics.control_height_sm, 12.0, t.radius.md),
        regular: btn(t.metrics.control_height, t.metrics.padding_x, t.radius.md),
        large: btn(40.0, t.metrics.padding_x, t.radius.round),
        extra_large: btn(44.0, 20.0, t.radius.round),
    });
    k.metrics.icon_button = Some(BySize {
        mini: ib(t.metrics.control_height_sm, t.radius.round),
        small: ib(t.metrics.control_height_sm, t.radius.round),
        regular: ib(t.metrics.control_height, t.radius.md),
        large: ib(40.0, t.radius.round),
        extra_large: ib(44.0, t.radius.round),
    });
    k.metrics.icon_button_look = Some(IconButtonLook {
        active_fill: Some(t.surface.control_active),
        active_hover: Some(t.surface.control_hover),
        active_ink: Some(t.fg.primary),
    });
    k.metrics.switch = Some(BySize {
        mini: sw,
        small: sw,
        regular: sw,
        large: sw,
        extra_large: sw,
    });
    k.metrics.standard_switch = Some(StandardSwitchMetrics {
        track_width: sw.track_width,
        track_height: sw.track_height,
        thumb: sw.knob_width,
        inset: sw.inset,
    });
    k.metrics.disclosure_header_height = Some(t.metrics.row_height);
    k.metrics.divider_thickness = Some(t.border_metrics.width);
    k.metrics.keybind = Some(KeybindMetrics {
        height: t.metrics.control_height_sm,
        padding_x: t.metrics.gap,
        radius: t.radius.sm,
        border_width: t.border_metrics.width,
        border_color: t.border.default,
        label: k.ty.small_medium,
        fill: Some(t.surface.control),
        text_color: Some(t.fg.secondary),
    });
    k.metrics.image_zoom = Some(ImageZoomMetrics {
        bar_radius: t.radius.lg,
        preview_bar_fill: Some(t.surface.elevated),
        stage_backdrop_fill: Some(t.surface.recessed),
        stage_bar_fill: Some(t.surface.elevated),
        stage_bar_border_width: t.border_metrics.width,
        stage_bar_border_color: Some(t.border.default),
    });
    k.metrics.switch_look = Some(SwitchLook::flat(k));
    k.metrics.focus_ring = Some(FocusRingMetrics {
        width: t.border_metrics.focus_width,
        offset: 1.0,
    });
    k.metrics.field = Some(FieldMetrics {
        height: t.metrics.control_height,
        large_height: t.metrics.row_height,
        padding_x: 9.0,
        radius: t.radius.md,
        focus_width: t.border_metrics.focus_width,
        focus_offset: 1.0,
    });
    k.metrics.text_area = Some(TextAreaMetrics {
        style: k.ty.ui,
        padding: 9.0,
    });
    k.metrics.text_area_min_height = Some(60.0);
    k.metrics.checkbox = Some(CheckboxColors {
        fill: t.accent.fill,
        border: t.accent.fill,
        mark: t.fg.on_accent,
        unchecked_fill: Some(Color::TRANSPARENT),
        unchecked_border: Some(t.border.strong),
        size: 20.0,
        radius: t.radius.sm,
        border_width: 2.0,
    });
    k.metrics.radio_look = Some(RadioLook {
        size: 20.0,
        dot_size: 10.0,
        border_width: 2.0,
        unchecked_fill: Some(Color::TRANSPARENT),
        unchecked_border: Some(t.border.strong),
        checked_fill: Some(t.accent.fill),
        checked_border: Some(t.accent.fill),
        dot_fill: Some(t.fg.on_accent),
        ..RadioLook::flat(&k)
    });
    k.metrics.segmented = Some(SegmentedMetrics {
        height: 36.0,
        padding_x: 14.0,
        radius: t.radius.lg,
        inset: 3.0,
        gap: 2.0,
    });
    k.metrics.progress = Some(ProgressMetrics {
        height: t.metrics.track_height,
        border_width: 0.0,
        track_radius: t.radius.round,
        fill_radius: t.radius.round,
    });
    k.metrics.callout = Some(CalloutMetrics {
        padding_x: 14.0,
        padding_y: 10.0,
        gap: 12.0,
        radius: t.radius.md,
        border_width: 0.0,
        neutral_fill: Some(t.surface.panel),
        neutral_border: Some(t.border.default),
    });
    k.metrics.badge = Some(BadgeMetrics {
        height: 24.0,
        padding_x: 10.0,
        radius: t.radius.round,
        border_width: 0.0,
    });
}

fn overlay_metrics(k: &mut Kit, t: &AdwaitaTokens, surface: Surface, popup_edge: Color) {
    k.metrics.popup_backdrop = Some(PopupBackdrop::NONE);
    k.metrics.dialog = Some(DialogMetrics {
        radius: t.radius.window,
        padding: 22.0,
        title: Some(
            TextStyle::new(t.sizes.lg, t.weights.bold).lh(t.sizes.lg * t.line_heights.tight),
        ),
        fill: Some(t.custom.dialog),
        border_width: t.border_metrics.width,
        border_color: Some(t.border.default),
        close_button_size: Some(rune_kit::ControlSize::Small),
    });
    k.metrics.popup_row = Some(PopupRowMetrics {
        // Rune scales this with the font and adds a two-point gap between options.
        height: t.metrics.control_height_sm + 2.,
        radius: t.radius.md,
        selected_fill: Some(if surface == Surface::Panel {
            t.surface.selected
        } else {
            t.accent.subtle
        }),
    });
    k.metrics.menu = Some(MenuMetrics {
        padding: t.metrics.gap,
        standard_padding: t.metrics.gap,
        separator_above: t.metrics.gap,
        separator_below: t.metrics.gap,
        standard_separator_above: t.metrics.gap,
        standard_separator_below: t.metrics.gap,
        standard_inner_border: t.border_metrics.width,
        border_width: t.border_metrics.width,
        border_color: Some(t.border.default),
        fill: Some(t.surface.elevated),
        check_placement: MenuCheckPlacement::Leading,
        check_color: Some(t.accent.fill),
        selected_fill: Some(t.surface.control_hover),
    });
    k.metrics.popover = Some(PopoverMetrics {
        min_width: 180.0,
        max_width: 320.0,
        border_width: t.border_metrics.width,
        border_color: Some(popup_edge),
    });
    k.metrics.select = Some(SelectMetrics {
        chevron: 14.0,
        chevron_box: 18.0,
    });
}

/// Flat primitive Adwaita button skin for a suggested (primary blue) action.
pub fn primary_skin(t: &AdwaitaTokens) -> ButtonSkin {
    ButtonSkin {
        fill: t.accent.fill,
        sheen: None,
        shadows: Vec::new(),
        ring: None,
        hover: t.accent.hover,
        pressed: t.accent.active,
        ink: t.fg.on_accent,
        icon: t.fg.on_accent,
        disabled_opacity: 0.5,
    }
}

/// Flat primitive Adwaita button skin for a standard neutral control button.
pub fn neutral_skin(t: &AdwaitaTokens) -> ButtonSkin {
    ButtonSkin {
        fill: t.surface.control,
        sheen: None,
        shadows: Vec::new(),
        ring: None,
        hover: t.surface.control_hover,
        pressed: t.surface.control_active,
        ink: t.fg.primary,
        icon: t.fg.primary,
        disabled_opacity: 1.0,
    }
}

/// Flat primitive Adwaita button skin for a disabled neutral control button.
pub fn disabled_skin(t: &AdwaitaTokens) -> ButtonSkin {
    ButtonSkin {
        fill: t.surface.control,
        sheen: None,
        shadows: Vec::new(),
        ring: None,
        hover: t.surface.control,
        pressed: t.surface.control,
        ink: t.fg.disabled,
        icon: t.fg.disabled,
        disabled_opacity: 1.0,
    }
}

/// Flat primitive Adwaita button skin for a destructive (solid red) action.
pub fn danger_skin(t: &AdwaitaTokens) -> ButtonSkin {
    ButtonSkin {
        fill: t.status.danger,
        sheen: None,
        shadows: Vec::new(),
        ring: None,
        hover: t.danger_hover(),
        pressed: t.danger_active(),
        ink: t.fg.on_accent,
        icon: t.fg.on_accent,
        disabled_opacity: 0.5,
    }
}

/// Flat primitive Adwaita button skin for a borderless/transparent action button.
pub fn flat_skin(t: &AdwaitaTokens) -> ButtonSkin {
    ButtonSkin {
        fill: Color::TRANSPARENT,
        sheen: None,
        shadows: Vec::new(),
        ring: None,
        hover: t.surface.control_hover,
        pressed: t.surface.control_active,
        ink: t.fg.primary,
        icon: t.fg.primary,
        disabled_opacity: 0.5,
    }
}

/// Flat headerbar button skin that follows unfocused backdrop ink dimming.
pub fn header_flat_skin(t: &AdwaitaTokens) -> ButtonSkin {
    let fg = t.header_fg();
    ButtonSkin {
        fill: Color::TRANSPARENT,
        sheen: None,
        shadows: Vec::new(),
        ring: None,
        hover: t.surface.control_hover,
        pressed: t.surface.control_active,
        ink: fg,
        icon: fg,
        disabled_opacity: 0.5,
    }
}

/// Circular close button skin inside an Adwaita headerbar.
pub fn close_button_skin(t: &AdwaitaTokens) -> ButtonSkin {
    let fg = t.header_fg();
    ButtonSkin {
        fill: t.close_button_fill(),
        sheen: None,
        shadows: Vec::new(),
        ring: None,
        hover: t.surface.control_hover,
        pressed: t.surface.control_active,
        ink: fg,
        icon: fg,
        disabled_opacity: 0.5,
    }
}
