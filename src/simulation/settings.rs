use super::{Simulation, projection::VisibilityMode, rendering::RenderMode};
use rune::{ColorScheme, Cx, El, FontSmoothing, Tx, col, row, text};
use rune_kit_core::{Kit, KitCx, Placement, Select, SelectAppearance, Switch};
use runestone::shell::{Overlay, Popup};

pub const PANEL: Overlay = Overlay::Popover {
    anchor: "settings",
    id: "settings",
};

struct Settings<'a> {
    kit: &'a Kit,
    open_menu: Option<&'static str>,
    menus: Vec<El>,
}

impl Settings<'_> {
    fn row(&self, name: &str, control: El) -> El {
        row()
            .w_full()
            .gap(10.)
            .center_y()
            .min_h(30.)
            .child(
                text(name)
                    .font(self.kit.ty.ui)
                    .color(self.kit.c.std_text)
                    .grow(1.)
                    .min_w(0.)
                    .wrap(),
            )
            .child(control)
    }

    fn toggle(
        &self,
        key: &str,
        name: &str,
        on: bool,
        apply: impl Fn(&mut Simulation, &mut Tx) + 'static,
    ) -> El {
        self.row(
            name,
            Switch::new(on)
                .label(name)
                .hide_label()
                .on_toggle_tx(apply)
                .build(self.kit)
                .key(key)
                .keeps_text_selection(),
        )
    }

    fn field(
        &mut self,
        key: &'static str,
        name: &str,
        options: &[impl AsRef<str>],
        current: &str,
        apply: impl Fn(&mut Simulation, &str, &mut Tx) + Clone + 'static,
    ) -> El {
        let width = match key {
            "visibility" => 16.,
            "renderer" => 13.,
            _ => 8.,
        } * self.kit.ty.ui.size;
        let field = Select::new(key, options)
            .appearance(SelectAppearance::Field)
            .label(name)
            .width(width)
            .placement(Placement::BottomEnd)
            .current(Some(current))
            .open(self.open_menu == Some(key))
            .on_toggle(move |s: &mut Simulation| {
                s.shell.overlays.toggle_menu(key);
            })
            // The shell dismisses the menu without a listbox focus trap.
            .on_choose(move |s: &mut Simulation, value, tx| {
                s.shell.overlays.close_menu();
                apply(s, value, tx);
            })
            .build(self.kit, &mut self.menus)
            .h(self.kit.ty.ui.size + 16.)
            .keeps_text_selection();
        self.row(name, field)
    }
}

impl Simulation {
    pub fn settings(&self, cx: &mut Cx<Self>) -> Popup {
        let k = cx.kit();
        let mut panel = Settings {
            kit: &k,
            open_menu: self.shell.overlays.menu(),
            menus: vec![],
        };
        let a = &self.shell.appearance;
        let o = &self.options;
        let heading = |title: &str| text(title).font(k.ty.ui).color(k.c.text_muted);
        let visibility = VisibilityMode::ALL.map(VisibilityMode::label);
        let scheme = match a.scheme() {
            ColorScheme::Dark => "Dark",
            ColorScheme::Light => "Light",
            ColorScheme::System => "System",
        };
        let sizes = (14..=24).map(|n| format!("{n} px")).collect::<Vec<_>>();
        let size = format!("{} px", a.base_size().unwrap_or(18.));
        let weight = if a.text_weight() == Some(500.) {
            "Medium"
        } else {
            "Regular"
        };
        let modes = FontSmoothing::ALL
            .iter()
            .map(|m| format!("{m:?}"))
            .collect::<Vec<_>>();
        let animations = !cx.is_reduced_motion();
        let mut body = col()
            .key("settings-content")
            .w_full()
            .gap(7.)
            .padding(8.)
            .child(heading("Activity"))
            .child(panel.field(
                "visibility",
                "Visibility",
                &visibility,
                o.visibility.label(),
                |s, v, _| {
                    if let Some(mode) = VisibilityMode::ALL.into_iter().find(|m| m.label() == v) {
                        s.options.visibility = mode;
                        s.reproject();
                    }
                },
            ))
            .child(panel.toggle(
                "group-work",
                "Group consecutive work",
                o.group_work,
                |s, _| {
                    s.options.group_work = !s.options.group_work;
                    s.reproject();
                },
            ))
            .child(panel.toggle(
                "expand-tools",
                "Expand tool details",
                o.expand_tools_initially,
                |s, _| {
                    s.options.expand_tools_initially = !s.options.expand_tools_initially;
                    s.reproject();
                },
            ))
            .child(panel.toggle(
                "fold-response",
                "Fold earlier response",
                o.fold_completed_responses,
                |s, _| {
                    s.options.fold_completed_responses = !s.options.fold_completed_responses;
                    s.reproject();
                },
            ))
            .child(heading("Appearance").mt(8.))
            .child(
                panel.toggle("motion", "Animations", animations, move |s, tx| {
                    s.shell.appearance.reduced_motion = Some(animations);
                    tx.settle();
                }),
            )
            .child(panel.field(
                "scheme",
                "Theme",
                &["System", "Light", "Dark"],
                scheme,
                |s, v, tx| {
                    s.shell.appearance.set_scheme(
                        match v {
                            "Dark" => ColorScheme::Dark,
                            "Light" => ColorScheme::Light,
                            _ => ColorScheme::System,
                        },
                        tx,
                    )
                },
            ))
            .child(panel.field("size", "Text size", &sizes, &size, |s, v, _| {
                if let Ok(n) = v.trim_end_matches(" px").parse() {
                    s.shell.appearance.set_base_size(Some(n))
                }
            }))
            .child(panel.field(
                "weight",
                "Weight",
                &["Regular", "Medium"],
                weight,
                |s, v, _| {
                    s.shell.appearance.set_text_weight(Some(if v == "Medium" {
                        500.
                    } else {
                        400.
                    }))
                },
            ))
            .child(panel.field(
                "renderer",
                "Text rendering",
                &modes,
                &format!("{:?}", a.smoothing()),
                move |s, v, tx| {
                    if let Some(m) = FontSmoothing::ALL.iter().find(|m| format!("{m:?}") == v) {
                        s.shell.appearance.set_smoothing(*m, tx);
                    }
                },
            ));
        if let Some(reason) = a.renderer_notice() {
            body = body.child(text(reason).font(k.ty.small).color(k.c.text_muted).wrap());
        }
        body = body.child(panel.field(
            "window-rendering",
            "Window rendering *",
            &RenderMode::ALL.map(RenderMode::label),
            self.rendering.saved().label(),
            |s, value, _| {
                if let Some(mode) = RenderMode::ALL
                    .into_iter()
                    .find(|mode| mode.label() == value)
                {
                    s.rendering.save(mode);
                }
            },
        ));
        if let Some(error) = self.rendering.error() {
            body = body.child(text(error).font(k.ty.small).color(k.c.text_muted).wrap());
        }
        body = body.child(
            text("* Restart to apply changes.")
                .key("settings-restart-note")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
        let (w, h) = cx.window_size();
        Popup {
            body,
            placement: Placement::TopStart,
            width: (24. * k.ty.ui.size).clamp(360., (w - 32.).max(360.)),
            max_height: (h - 110.).max(120.),
            menus: panel.menus,
        }
    }
}
