use super::projection::ActivityIconKind;
use crate::icons;
use rune::Icon;

pub(super) use crate::icons::{GRID, LAYERS, PLAY, SETTINGS};

pub fn activity(kind: ActivityIconKind) -> &'static Icon {
    use ActivityIconKind::*;
    match kind {
        Command => &icons::TERMINAL,
        Edit => &icons::EDIT,
        Tool => &icons::TOOL,
        Reasoning => &icons::REASONING,
        Tasks => &icons::TASKS,
        WorkGroup => &icons::LAYERS,
        ResponseFold => &icons::TIMER,
        Attention => &icons::ALERT,
    }
}
