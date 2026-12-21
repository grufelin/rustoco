//! Reusable Adwaita widget builders and text style helpers built over `rune` and `rune-kit`.

use rune::{El, GridTrack, Icon, IntoTextStr, TextStyle, Tx, col, el, icon, row, spacer, text};
use rune_kit::{
    Acts, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Select,
    SelectOption, SelectState, headless,
};

use crate::theme::{
    close_button_skin, danger_skin, disabled_skin, flat_skin, header_flat_skin, neutral_skin,
    primary_skin,
};
use crate::tokens::AdwaitaTokens;

pub fn title_style(t: &AdwaitaTokens) -> TextStyle {
    TextStyle::new(t.sizes.title, t.weights.bold).lh(t.sizes.title * t.line_heights.tight)
}

pub fn heading_style(t: &AdwaitaTokens) -> TextStyle {
    TextStyle::new(t.sizes.lg, t.weights.bold).lh(t.sizes.lg * t.line_heights.tight)
}

pub fn body_style(t: &AdwaitaTokens) -> TextStyle {
    TextStyle::new(t.sizes.base, t.weights.regular).lh(t.sizes.base * t.line_heights.normal)
}

pub fn body_medium_style(t: &AdwaitaTokens) -> TextStyle {
    TextStyle::new(t.sizes.base, t.weights.medium).lh(t.sizes.base * t.line_heights.normal)
}

pub fn body_bold_style(t: &AdwaitaTokens) -> TextStyle {
    TextStyle::new(t.sizes.base, t.weights.bold).lh(t.sizes.base * t.line_heights.normal)
}

pub fn caption_style(t: &AdwaitaTokens) -> TextStyle {
    TextStyle::new(t.sizes.sm, t.weights.regular).lh(t.sizes.sm * t.line_heights.normal)
}

pub fn caption_bold_style(t: &AdwaitaTokens) -> TextStyle {
    TextStyle::new(t.sizes.sm, t.weights.bold).lh(t.sizes.sm * t.line_heights.normal)
}

pub fn mono_style(t: &AdwaitaTokens) -> TextStyle {
    TextStyle::new(t.sizes.sm, t.weights.regular)
        .mono()
        .lh(t.sizes.sm * t.line_heights.normal)
}

/// Suggested primary blue Adwaita button (`#3584e4`, white bold label, 34px tall, 9px corners).
pub fn primary_button(label: impl Into<String>, t: &AdwaitaTokens) -> Button {
    Button::new(label)
        .variant(ButtonVariant::Contrast)
        .skin(primary_skin(t))
}

/// Standard neutral Adwaita button (`surface.control`, bold label, 34px tall, 9px corners).
pub fn neutral_button(label: impl Into<String>, t: &AdwaitaTokens) -> Button {
    Button::new(label)
        .variant(ButtonVariant::Neutral)
        .skin(neutral_skin(t))
}

/// Disabled neutral Adwaita button (`surface.control` with `fg.disabled` ink).
pub fn disabled_button(label: impl Into<String>, t: &AdwaitaTokens) -> Button {
    Button::new(label)
        .variant(ButtonVariant::Neutral)
        .skin(disabled_skin(t))
        .disabled(true)
}

/// Destructive solid red Adwaita button (`status.danger`, white bold label).
pub fn danger_button(label: impl Into<String>, t: &AdwaitaTokens) -> Button {
    Button::new(label)
        .variant(ButtonVariant::Danger)
        .skin(danger_skin(t))
}

/// Flat transparent Adwaita button that reveals `surface.controlHover` on hover.
pub fn flat_button(label: impl Into<String>, t: &AdwaitaTokens) -> Button {
    Button::new(label)
        .variant(ButtonVariant::Ghost)
        .skin(flat_skin(t))
}

/// Flat square icon button (`34x34`, 9px radius, 16px stroke icon).
pub fn flat_icon_button(
    glyph: &'static Icon,
    label: impl Into<String>,
    t: &AdwaitaTokens,
) -> IconButton {
    IconButton::new(glyph)
        .variant(IconButtonVariant::Ghost)
        .label(label)
        .skin(flat_skin(t))
}

/// Headerbar flat icon button that dims its ink in unfocused (backdrop) windows.
pub fn header_icon_button(
    glyph: &'static Icon,
    label: impl Into<String>,
    t: &AdwaitaTokens,
) -> IconButton {
    IconButton::new(glyph)
        .variant(IconButtonVariant::Ghost)
        .label(label)
        .skin(header_flat_skin(t))
}

/// Headerbar circular close button (`26x26`, pill radius, `surface.control` or `border.subtle` in backdrop).
pub fn header_close_button(glyph: &'static Icon, t: &AdwaitaTokens) -> IconButton {
    IconButton::new(glyph)
        .control_size(ControlSize::Small)
        .variant(IconButtonVariant::Neutral)
        .label("Close")
        .skin(close_button_skin(t))
}

/// Segment definition for [`segmented_group`].
pub struct SegmentSpec<'a> {
    pub label: &'a str,
    pub icon: Option<&'static Icon>,
}

/// Adwaita segmented control (`surface.control` container, 3px inset, 12px radius, bold labels,
/// `surface.elevated` selected pill in light mode and `surface.controlActive` in dark mode).
#[allow(clippy::too_many_arguments)]
pub fn segmented_group<S: 'static>(
    group_key: &str,
    a11y_label: &str,
    segments: &[SegmentSpec<'_>],
    selected: usize,
    min_segment_width: Option<f32>,
    as_tabs: bool,
    t: &AdwaitaTokens,
    k: &Kit,
    on_pick: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
) -> El {
    let container = row()
        .key(group_key)
        .padding(3.0)
        .gap(2.0)
        .radius(t.radius.lg)
        .fill(t.surface.control)
        .center_y();

    let items = segments.iter().enumerate().map(|(i, seg)| {
        let active = i == selected;
        let seg_key = format!("{group_key}-seg-{i}");
        let mut cell = row()
            .key(seg_key.clone())
            .h(30.0)
            .px(14.0)
            .gap(t.metrics.gap)
            .center()
            .radius(t.radius.md)
            .focus_ring(t.border_metrics.focus_width, 1.0, t.border.focus);
        if let Some(min_w) = min_segment_width {
            cell = cell.min_w(min_w);
        }
        if active {
            cell = cell.fill(t.segment_selected_fill());
        } else {
            cell = k.interactive_with(cell, t.surface.control_hover, t.surface.control_active);
        }
        if let Some(ic) = seg.icon {
            cell = cell.child(
                icon(ic, t.metrics.icon_size)
                    .color(t.fg.primary)
                    .a11y_hidden(),
            );
        }
        cell = cell.child(
            text(seg.label)
                .font(body_bold_style(t))
                .color(t.fg.primary)
                .a11y_hidden(),
        );
        let f = on_pick.clone();
        let mut acts = Acts::new();
        acts.press_tx(move |s: &mut S, tx: &mut Tx| f(s, i, tx));
        headless::SegmentedItem::new(seg_key, seg.label)
            .visual(cell)
            .with_acts(acts)
    });

    let mut seg = headless::Segmented::new(a11y_label)
        .selected_opt(Some(selected))
        .container(container)
        .items(items);
    if as_tabs {
        seg = seg.as_tabs();
    }
    seg.build()
}

/// Adwaita grouped preference card (`12px` radius, `custom.card` fill, `1px` `border.default`,
/// 54px rows separated by 1px horizontal rules).
pub fn grouped_card(rows: Vec<El>, t: &AdwaitaTokens) -> El {
    let mut card = col()
        .w_full()
        .radius(t.radius.lg)
        .fill(t.custom.card)
        .border(t.border_metrics.width, t.border.default)
        .clip_rounded(t.radius.lg);
    for (idx, row_el) in rows.into_iter().enumerate() {
        if idx > 0 {
            card = card.child(
                el().w_full()
                    .h(t.border_metrics.width)
                    .fill(t.border.default),
            );
        }
        card = card.child(row_el);
    }
    card
}

/// One 54px row inside a [`grouped_card`], pairing a leading label with a trailing control or value.
pub fn card_row(label: impl IntoTextStr, trailing: El, t: &AdwaitaTokens) -> El {
    row()
        .w_full()
        .h(54.0)
        .px(t.metrics.panel_padding)
        .gap(12.0)
        .center_y()
        .child(text(label).font(body_style(t)).color(t.fg.primary))
        .child(spacer())
        .child(trailing)
}

/// Adwaita spinbox (`surface.control` pill, 34px tall, 9px radius, value on left, `−` and `+` buttons on right).
pub fn spinbox<S: 'static>(
    key: &str,
    value: i32,
    t: &AdwaitaTokens,
    k: &Kit,
    on_dec: impl Fn(&mut S) + 'static,
    on_inc: impl Fn(&mut S) + 'static,
) -> El {
    let step_btn = |btn_key: String, glyph: &'static str, label: &'static str| {
        k.interactive_with(
            row()
                .key(btn_key)
                .size(t.metrics.control_height, t.metrics.control_height)
                .center()
                .radius(t.radius.md)
                .focus_ring(t.border_metrics.focus_width, 1.0, t.border.focus)
                .child(
                    text(glyph)
                        .font(TextStyle::new(t.sizes.lg, t.weights.bold).lh(20.0))
                        .color(t.fg.primary)
                        .a11y_hidden(),
                ),
            t.surface.control_hover,
            t.surface.control_active,
        )
        .label(label)
    };

    let dec = headless::Button::new(step_btn(format!("{key}-dec"), "−", "Decrease take"))
        .label("Decrease take")
        .on_press(on_dec)
        .build();
    let inc = headless::Button::new(step_btn(format!("{key}-inc"), "+", "Increase take"))
        .label("Increase take")
        .on_press(on_inc)
        .build();

    row()
        .key(key)
        .w_full()
        .h(t.metrics.control_height)
        .radius(t.radius.md)
        .fill(t.surface.control)
        .center_y()
        .child(
            row().grow(1.0).pl(9.0).center_y().child(
                text(value.to_string())
                    .font(body_style(t))
                    .color(t.fg.primary),
            ),
        )
        .child(dec)
        .child(inc)
}

/// Adwaita range slider with solid `#3584e4` active track & thumb over a 4px rounded neutral track.
#[allow(clippy::too_many_arguments)]
pub fn adwaita_slider<S: 'static>(
    key: &str,
    label: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    t: &AdwaitaTokens,
    k: &Kit,
    on_change: impl Fn(&mut S, f32, bool) + 'static,
) -> El {
    let knob_d = 16.0;
    let hit_h = 24.0;
    let bar_h = t.metrics.track_height;
    let track_y = (hit_h - bar_h) * 0.5;
    let knob_y = (hit_h - knob_d) * 0.5;
    let track_bg = if t.dark {
        t.fg.secondary
    } else {
        t.surface.control_hover
    };

    let h = headless::Slider::new(key, value)
        .range(range)
        .step(1.0)
        .knob_size(knob_d)
        .label(label)
        .value_text(format!("{}%", value.round() as i32))
        .on_change(on_change);
    let frac = h.spec().frac(value);
    let lead = frac * 2.0;
    let trail = (1.0 - frac).max(0.0) * 2.0;

    let track = el()
        .key("track")
        .grid_place(0, 3, 0, 1)
        .h(bar_h)
        .mt(track_y)
        .radius(bar_h * 0.5)
        .fill(track_bg)
        .a11y_hidden();
    let fill = el()
        .key("fill")
        .grid_place(0, 2, 0, 1)
        .h(bar_h)
        .mt(track_y)
        .mr(knob_d * 0.5)
        .radius(bar_h * 0.5)
        .fill(t.accent.fill)
        .a11y_hidden();
    let knob = k.interactive_with(
        el().key("knob")
            .grid_place(1, 1, 0, 1)
            .size(knob_d, knob_d)
            .mt(knob_y)
            .radius(knob_d * 0.5)
            .fill(t.accent.fill)
            .focus_ring(t.border_metrics.focus_width, 1.0, t.border.focus)
            .a11y_hidden(),
        t.accent.hover,
        t.accent.active,
    );

    let visual = el()
        .w_full()
        .min_w(knob_d)
        .h(hit_h)
        .motion(k.motion.control)
        .grid_columns(&[
            GridTrack::new(0.0, lead),
            GridTrack::fixed(knob_d),
            GridTrack::new(0.0, trail),
        ])
        .child(track)
        .child(fill)
        .child(knob);

    h.content(visual).build()
}

/// Adwaita notice banner (`accent.subtle` fill, `9px` radius, info icon, text, trailing pill badge).
pub fn notice_banner(
    icon_glyph: &'static Icon,
    message: impl IntoTextStr,
    badge: impl IntoTextStr,
    t: &AdwaitaTokens,
) -> El {
    row()
        .w_full()
        .px(14.0)
        .py(10.0)
        .gap(12.0)
        .center_y()
        .radius(t.radius.md)
        .fill(t.accent.subtle)
        .child(icon(icon_glyph, t.metrics.icon_size).color(t.custom.accent_text))
        .child(
            text(message)
                .font(body_style(t))
                .color(t.fg.primary)
                .grow(1.0)
                .shrink()
                .wrap(),
        )
        .child(
            row()
                .px(10.0)
                .py(3.0)
                .radius(t.radius.round)
                .fill(t.custom.card)
                .child(
                    text(badge)
                        .font(caption_bold_style(t))
                        .color(t.custom.accent_text),
                ),
        )
}

/// Adwaita alert dialog card (`custom.dialog`, 15px radius, 1px border, centered copy, equal-width pill buttons).
pub fn alert_dialog_card(
    title: impl IntoTextStr,
    body: impl IntoTextStr,
    cancel_button: El,
    confirm_button: El,
    t: &AdwaitaTokens,
) -> El {
    col()
        .w_full()
        .max_w(334.0)
        .padding(22.0)
        .radius(t.radius.window)
        .fill(t.custom.dialog)
        .border(t.border_metrics.width, t.border.default)
        .items_center()
        .child(
            text(title)
                .font(heading_style(t))
                .color(t.fg.primary)
                .align(rune::Align::Center),
        )
        .child(
            text(body)
                .font(body_style(t))
                .color(t.fg.secondary)
                .align(rune::Align::Center)
                .wrap()
                .mt(8.0)
                .mb(20.0),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(cancel_button.grow(1.0))
                .child(confirm_button.grow(1.0)),
        )
}

/// Adwaita dropdown select built on `rune_kit::Select` in Field appearance with card-aware surface contrast.
#[allow(clippy::too_many_arguments)]
pub fn adwaita_select<S: 'static>(
    key: &str,
    a11y_label: &str,
    options: &[&str],
    current: &str,
    select_state: &SelectState,
    access: fn(&mut S) -> &mut SelectState,
    on_choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    k: &Kit,
    overlays: &mut Vec<El>,
) -> El {
    let opts: Vec<SelectOption> = options.iter().map(|o| SelectOption::new(*o, *o)).collect();
    Select::options(key, opts)
        .appearance(rune_kit::SelectAppearance::Field)
        .control_size(ControlSize::Regular)
        .fill()
        .current(Some(current))
        .open_state(select_state, access)
        .on_choose(on_choose)
        .build(k, overlays)
        .label(a11y_label)
}
