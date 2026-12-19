use rune::Icon;

macro_rules! outline {
    ($name:ident, $path:literal) => {
        pub(super) static $name: Icon = Icon {
            name: concat!("simulation-", stringify!($name)),
            view: 24.0,
            body: concat!(
                r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""#,
                $path,
                r#""/>"#
            ),
        };
    };
}

outline!(LAYERS, "m12 3 9 5-9 5-9-5zm-9 9 9 5 9-5m-18 4 9 5 9-5");
outline!(TERMINAL, "m4 6 6 6-6 6m8 0h8");
outline!(
    EDIT,
    "m13 6 5 5M4 20l1-5L16 4a2 2 0 0 1 3 0l1 1a2 2 0 0 1 0 3L9 19z"
);
outline!(
    TOOL,
    "M14 7l3 3 4-4a6 6 0 0 1-8 8l-6 6a2 2 0 0 1-3-3l6-6a6 6 0 0 1 8-8z"
);
outline!(
    REASONING,
    "M12 5a3 3 0 1 0-6 1 4 4 0 0 0-2 6 4 4 0 0 0 2 6 3 3 0 1 0 6 1V5a3 3 0 1 1 6 1 4 4 0 0 1 2 6 4 4 0 0 1-2 6 3 3 0 1 1-6 1M7 9l2 2m8-2-2 2m-9 7 2-3m10 3-2-3"
);
outline!(TASKS, "m3 6 2 2 4-4m-6 9 2 2 4-4m3-5h9m-9 7h9m-9 6h9");
outline!(
    TIMER,
    "M9 2h6m-3 7v4m8-6 1-1M4 13a8 8 0 1 0 16 0 8 8 0 1 0-16 0"
);
outline!(ALERT, "M12 8v4m0 4h.01M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0");

use super::projection::ActivityIconKind;

pub fn activity(kind: ActivityIconKind) -> &'static Icon {
    use ActivityIconKind::*;
    match kind {
        Command => &TERMINAL,
        Edit => &EDIT,
        Tool => &TOOL,
        Reasoning => &REASONING,
        Tasks => &TASKS,
        WorkGroup => &LAYERS,
        ResponseFold => &TIMER,
        Attention => &ALERT,
    }
}
outline!(GRID, "M3 3h7v7H3zM14 3h7v7h-7zM14 14h7v7h-7zM3 14h7v7H3z");
outline!(PLAY, "m6 4 14 8-14 8z");
outline!(
    SETTINGS,
    "m9 3-1 3-3 1-2 3 2 2v3l-1 2 3 3 3-1 2 2 3-1 1-3 3-1 2-3-2-2V8l1-2-3-2-3 1-2-2zM9 12a3 3 0 1 0 6 0 3 3 0 1 0-6 0"
);
