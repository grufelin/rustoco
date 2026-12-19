//! Reusable Adwaita desktop theme, tokens, icons, and widgets for Rune.
//!
//! Use [`theme()`] for desktop apps. Colors and base metrics come from the crate-local `tokens.json`.

#![forbid(unsafe_code)]

pub mod icons;
pub mod theme;
pub mod tokens;
pub mod widgets;

pub use theme::{
    FAMILIES, GLYPHS, build_kit, close_button_skin, danger_skin, disabled_skin, flat_skin,
    header_flat_skin, kit, kit_on_card, kit_recessed, neutral_skin, primary_skin, theme,
};
pub use tokens::{AdwaitaTokens, TOKENS_JSON, tokens, tokens_for};
