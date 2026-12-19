use rune::Icon;

macro_rules! outline {
    ($name:ident, $path:literal) => {
        pub static $name: Icon = Icon {
            name: concat!("rustoco-", stringify!($name)),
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
    SEARCH,
    "M11 4a7 7 0 1 0 0 14 7 7 0 1 0 0-14m10 17-4.35-4.35"
);
outline!(
    FILE,
    "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M8 13h8M8 17h5"
);
outline!(
    GLOBE,
    "M12 3a9 9 0 1 0 0 18 9 9 0 1 0 0-18M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"
);
outline!(ALERT, "M12 8v4m0 4h.01M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0");
outline!(PENCIL, "M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z");
outline!(
    TRASH,
    "M3 6h18M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2m3 0v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m5 5v6m4-6v6"
);
outline!(
    SETTINGS,
    "m9 3-1 3-3 1-2 3 2 2v3l-1 2 3 3 3-1 2 2 3-1 1-3 3-1 2-3-2-2V8l1-2-3-2-3 1-2-2zM9 12a3 3 0 1 0 6 0 3 3 0 1 0-6 0"
);
outline!(
    PAPERCLIP,
    "m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"
);
outline!(
    IMAGE,
    "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zm4 5a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3zm12 8-5-5-11 10"
);

#[cfg(feature = "simulation")]
outline!(
    TIMER,
    "M9 2h6m-3 7v4m8-6 1-1M4 13a8 8 0 1 0 16 0 8 8 0 1 0-16 0"
);
#[cfg(feature = "simulation")]
outline!(GRID, "M3 3h7v7H3zM14 3h7v7h-7zM14 14h7v7h-7zM3 14h7v7H3z");
#[cfg(feature = "simulation")]
outline!(PLAY, "m6 4 14 8-14 8z");

pub fn for_tool_kind(kind: Option<&str>) -> &'static Icon {
    match kind {
        Some("execute") => &TERMINAL,
        Some("edit" | "move") => &EDIT,
        Some("delete") => &TRASH,
        Some("read") => &FILE,
        Some("search") => &SEARCH,
        Some("fetch") => &GLOBE,
        Some("think") => &REASONING,
        _ => &TOOL,
    }
}
