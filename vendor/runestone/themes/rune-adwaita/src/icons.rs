//! Original SVG stroke icons matching `kits/adwaita/gallery/index.html`.

use rune::Icon;

macro_rules! stroke_icon {
    ($ident:ident, $name:literal, $d:literal) => {
        pub static $ident: Icon = Icon {
            name: $name,
            view: 24.0,
            body: concat!(
                r#"<path d=""#,
                $d,
                r#"" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#
            ),
        };
    };
}

stroke_icon!(
    WAVE,
    "adw-wave",
    "M2 10v4 M7 5v14 M12 2v20 M17 7v10 M22 9v6"
);
stroke_icon!(
    SUN,
    "adw-sun",
    "M12 1v2m0 18v2M1 12h2m18 0h2M4 4l2 2m12 12 2 2M4 20l2-2M18 6l2-2 M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0"
);
stroke_icon!(
    MOON,
    "adw-moon",
    "M21 15A10 10 0 0 1 9 3a10 10 0 1 0 12 12Z"
);
stroke_icon!(MENU, "adw-menu", "M3 5h18M3 12h18M3 19h18");
stroke_icon!(PLUS, "adw-plus", "M3 12h18M12 3v18");
stroke_icon!(
    SEARCH,
    "adw-search",
    "M16 10a6 6 0 1 1-12 0 6 6 0 1 1 12 0M15 15l6 6"
);
stroke_icon!(
    STAR,
    "adw-star",
    "M12 2l3 6.5 7 1-5 5 1 7-6-3.5-6 3.5 1-7-5-5 7-1Z"
);
stroke_icon!(
    CLOCK,
    "adw-clock",
    "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M12 6v6l4 2"
);
stroke_icon!(FOLDER, "adw-folder", "M2 5h8l2 3h10v12H2ZM2 10h20");
stroke_icon!(PANE, "adw-pane", "M2 4h20v16H2ZM9 4v16");
stroke_icon!(CLOSE, "adw-close", "M6 6l12 12M6 18 18 6");
stroke_icon!(CHECK, "adw-check", "M3 12l6 6L21 6");
stroke_icon!(
    GEAR,
    "adw-gear",
    "M3 6h5m4 0h9M3 12h12m4 0h2M3 18h2m4 0h12M9 4v4m8 2v4M7 16v4"
);
stroke_icon!(
    INFO,
    "adw-info",
    "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M12 11v6m0-10v.4"
);
stroke_icon!(CHEVRON_DOWN, "adw-chevron-down", "M6 9l6 6 6-6");
stroke_icon!(MINUS, "adw-minus", "M5 12h14");

pub static DOTS: Icon = Icon {
    name: "adw-dots",
    view: 24.0,
    body: r#"<path d="M5 12h.1M12 12h.1M19 12h.1" stroke="currentColor" stroke-width="4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static PLAY: Icon = Icon {
    name: "adw-play",
    view: 24.0,
    body: r#"<path d="M6 3l14 9-14 9Z" fill="currentColor" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static PAUSE: Icon = Icon {
    name: "adw-pause",
    view: 24.0,
    body: r#"<path d="M7 4h3v16H7ZM14 4h3v16h-3Z" fill="currentColor" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static STAR_FILLED: Icon = Icon {
    name: "adw-star-filled",
    view: 24.0,
    body: r#"<path d="M12 2l3 6.5 7 1-5 5 1 7-6-3.5-6 3.5 1-7-5-5 7-1Z" fill="currentColor" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static CHECK_MARK: Icon = Icon {
    name: "adw-check-mark",
    view: 16.0,
    body: r#"<path d="M3 8.5L6.5 12L13 4.5" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DASH_MARK: Icon = Icon {
    name: "adw-dash-mark",
    view: 16.0,
    body: r#"<path d="M3.5 8H12.5" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" fill="none"/>"#,
};

stroke_icon!(CHEVRON_UP, "adw-chevron-up", "M6 15l6-6 6 6");
stroke_icon!(RIGHT, "adw-right", "M9 6l6 6-6 6");
stroke_icon!(COPY, "adw-copy", "M9 9h12v12H9zM5 15H3V3h12v2");
stroke_icon!(
    LOCK,
    "adw-lock",
    "M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3M12 15v2"
);
stroke_icon!(
    EYE,
    "adw-eye",
    "M2 12Q12 -3 22 12Q12 27 2 12ZM9 12a3 3 0 1 0 6 0a3 3 0 1 0-6 0"
);
stroke_icon!(
    EYE_OFF,
    "adw-eye-off",
    "M3 3l18 18M5 9l-3 3q7 10 14 6M9 5q7-2 13 7l-3 3"
);
stroke_icon!(
    CIRCLE_X,
    "adw-circle-x",
    "M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0M9 9l6 6m0-6-6 6"
);
