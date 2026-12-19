use rune::Icon;

macro_rules! outline {
    ($name:ident, $path:literal) => {
        pub(super) static $name: Icon = Icon {
            name: concat!("live-", stringify!($name)),
            view: 24.0,
            body: concat!(
                r#"<path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""#,
                $path,
                r#""/>"#
            ),
        };
    };
}

outline!(PENCIL, "M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z");
outline!(
    TRASH,
    "M3 6h18M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2m3 0v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m5 5v6m4-6v6"
);
outline!(
    SETTINGS,
    "m9 3-1 3-3 1-2 3 2 2v3l-1 2 3 3 3-1 2 2 3-1 1-3 3-1 2-3-2-2V8l1-2-3-2-3 1-2-2zM9 12a3 3 0 1 0 6 0 3 3 0 1 0-6 0"
);
outline!(ALERT, "M12 8v4m0 4h.01M3 12a9 9 0 1 0 18 0 9 9 0 1 0-18 0");
