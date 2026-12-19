use super::*;
use model::PlaybackState;

use rune::{Cx, El, ScrollSpec, col, icon, row, text};
use rune_kit_core::{Button, ButtonVariant, Kit, KitCx, KitEnv, scroll_bar};
use rune_kit_core::{Markdown, MarkdownStyle};
use runestone::{
    composer::Composer,
    shell::{Desktop, Panes, Popup, scroll_edges, trigger},
    theme::WindowTheme,
    transcript::plain_text,
};

impl Desktop for Simulation {
    fn shell(&self) -> &Shell {
        &self.shell
    }
    fn shell_mut(&mut self) -> &mut Shell {
        &mut self.shell
    }
    fn actions(&self) -> &[Action<Self>] {
        &self.actions
    }
    fn content(&self, cx: &mut Cx<Self>, style: &WindowTheme) -> Panes {
        let k = cx.kit();
        let panel = style.panel.kit(&KitEnv::of(cx));
        let sidebar = self.sidebar(&panel, style);
        let main = if let Some(error) = &self.error {
            let help =
                "Check the recording path and that rustoco-simulator is installed beside rustoco.";
            col()
                .padding(28.)
                .gap(14.)
                .child(plain_text(error, &k))
                .child(plain_text(help, &k))
                .child(
                    Button::new("Retry")
                        .build(&k)
                        .key("retry")
                        .on_press(|s: &mut Self, _: &mut Tx| s.connect()),
                )
        } else if self.data.schema_version == 0 {
            col()
                .padding(24.)
                .child(plain_text("Connecting to simulator…", &k))
        } else {
            let mut body = col().child(self.controls(&k));
            if let Some(t) = self.current() {
                let transcript = t.view.view(
                    self,
                    |s| s.current().map_or(&[], |t| t.rows.as_slice()),
                    None,
                    style,
                    &KitEnv::of(cx),
                    |source, k| {
                        Markdown::new(source)
                            .selectable(true)
                            .tasks_read_only()
                            .wrap_code(true)
                            .render(&MarkdownStyle::from_kit(k))
                            .key("prose")
                            .w_full()
                            .clip_soft(0.)
                    },
                    |s, id, open| {
                        if let Some(t) = s.current_mut() {
                            t.disclosure(id, open)
                        }
                        s.reproject();
                    },
                );
                let composer = Composer {
                    key: "draft",
                    draft: |s: &mut Self| &mut s.current_mut().unwrap().draft,
                    submit: |s, tx| s.current_mut().unwrap().submit(tx),
                    top: None,
                    actions: None,
                    placeholder: "Add a local note with Enter…",
                    suggest: None,
                }
                .build(&t.draft, &k);
                body = body.child(transcript.key("reading")).child(
                    composer
                        .key("composer")
                        .role("form")
                        .label("Composer")
                        .padding(14.),
                );
            } else {
                body = body.child(
                    col().key("placeholder").padding(24.).child(
                        plain_text(
                            if self.data.stress_preparing {
                                "Loading recordings…"
                            } else {
                                "Choose a thread count and press Populate to start playback."
                            },
                            &k,
                        )
                        .key("empty"),
                    ),
                );
            }
            body
        };
        Panes {
            header: None,
            sidebar,
            main,
            tabs: None,
            secondary: None,
        }
    }
    fn popover(&self, _id: &str, cx: &mut Cx<Self>) -> Popup {
        self.settings(cx)
    }
}

impl Simulation {
    fn sidebar(&self, k: &Kit, style: &WindowTheme) -> El {
        let d = &self.data;
        let cases = self.cases();
        let mut list = col()
            .key(format!("cases-{}", d.section.wire()))
            .gap(4.)
            .padding(8.)
            .scroll(ScrollSpec {
                stick_bottom: false,
            });
        for (i, case) in cases.iter().enumerate() {
            let id = case.id.clone();
            let selected = d.selected.as_ref() == Some(&id);
            let title = if case.running {
                format!("●  {}", case.title)
            } else {
                case.title.clone()
            };
            list = list.child(
                Button::new(&title)
                    .help(&title)
                    .label_with(move |font, ink| {
                        text(title).font(font).color(ink).truncate().w_full()
                    })
                    .variant(if selected {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::Ghost
                    })
                    .disabled(self.data.stress_preparing)
                    .build(k)
                    .key(format!("case-{i}"))
                    .w_full()
                    .shrink_by(0.)
                    .on_press(move |s: &mut Self, _: &mut Tx| s.control(json!({"select":id}))),
            );
        }
        let list = scroll_bar(
            k,
            "catalogue",
            &format!("cases-{}", d.section.wire()),
            scroll_edges(style, list.h_full(), 10.),
        )
        .grow(1.)
        .min_h(0.);
        let nav =
            |key: &str, label: &str, glyph: &'static rune::Icon, selected: bool, disabled: bool| {
                let font = k.ty.ui;
                let title = label.to_owned();
                Button::new(label)
                    .variant(if selected {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::Ghost
                    })
                    .label_with(move |_, ink| {
                        row()
                            .w_full()
                            .center_y()
                            .gap(9.)
                            .child(icon(glyph, 16.).color(ink))
                            .child(text(title).font(font).color(ink).min_w(0.).truncate())
                    })
                    .disabled(disabled)
                    .build(k)
                    .key(key)
                    .w_full()
                    .h((font.size + 14.).max(30.))
            };
        let mut modes = col()
            .pt(6.)
            .gap(2.)
            .border_sides([1., 0., 0., 0.], k.c.border_base);
        for (mode, glyph) in [
            (Section::Patterns, &icons::GRID),
            (Section::Replay, &icons::PLAY),
            (Section::Stress, &icons::LAYERS),
        ] {
            modes = modes.child(
                nav(
                    &format!("mode-{}", mode.wire()),
                    mode.label(),
                    glyph,
                    mode == d.section,
                    self.data.stress_preparing,
                )
                .on_press(move |s: &mut Self, _: &mut Tx| s.open(mode)),
            );
        }
        let active = self.shell.overlays.active().is_some();
        modes = modes.child(trigger::<Self>(
            nav("settings", "Settings", &icons::SETTINGS, active, false)
                .mt(4.)
                .expanded(active),
            settings::PANEL,
        ));
        col()
            .key("sidebar-scope")
            .role("navigation")
            .label("Sidebar")
            .focusable(true)
            .tab_index(-1)
            .landmark_entry()
            .no_focus_ring()
            .on_key(|s: &mut Self, ev: &KeyEvent, tx: &mut Tx| {
                if s.shell.overlays.active().is_some() || ev.mods != Mods::default() {
                    return false;
                }
                match ev.key {
                    Key::Up => s.step_case(-1, tx),
                    Key::Down => s.step_case(1, tx),
                    _ => false,
                }
            })
            .fill(k.c.page)
            .child(list)
            .child(col().padding(8.).pb(16.).shrink_by(0.).child(modes))
    }
    fn controls(&self, k: &Kit) -> El {
        let d = &self.data;
        let p = &d.playback;
        let mut bar = row().center_y().gap(8.).flex_wrap();
        let button = |key: &'static str, label: String, cmd: Value| {
            Button::new(label)
                .disabled(
                    self.data.stress_preparing
                        || (key == "step" && p.progress.state == PlaybackState::Completed),
                )
                .build(k)
                .key(key)
                .on_press(move |s: &mut Self, _: &mut Tx| s.control(cmd.clone()))
        };
        let action =
            |key: &'static str, label: &str| button(key, label.into(), json!({"action":key}));
        match d.section {
            Section::Patterns => (),
            Section::Replay => {
                let running = p.progress.state == PlaybackState::Running;
                bar = bar
                    .child(if running {
                        action("pause", "Pause")
                    } else {
                        action("play", "Play")
                    })
                    .child(
                        action("step", "Next update")
                            .help("Apply one recorded event and stay paused"),
                    )
                    .child(action("reset", "Reset"))
                    .child(button(
                        "speed",
                        format!("{}×", p.speed),
                        json!({"speed":next(&p.speeds,p.speed)}),
                    ))
                    .child(
                        text(format!(
                            "{:?}  {} / {}",
                            p.progress.state, p.progress.cursor, p.progress.total
                        ))
                        .key("progress")
                        .font(k.ty.small)
                        .color(k.c.std_text),
                    );
            }
            Section::Stress => {
                let active = d.threads.iter().filter(|c| c.running).count();
                bar = bar
                    .child(button(
                        "count",
                        format!("{} threads", p.population_count),
                        json!({"population_count":next(&p.population_counts,p.population_count)}),
                    ))
                    .child(action("populate", "Populate"))
                    .child(action("clear", "Clear"))
                    .child(
                        text(if d.stress_preparing {
                            "Preparing…".into()
                        } else {
                            format!("{active} running · {} loaded", d.threads.len())
                        })
                        .key("population")
                        .font(k.ty.small)
                        .color(k.c.std_text),
                    );
            }
        }
        let mut controls = col()
            .key("controls")
            .role("banner")
            .label("Controls")
            .padding(14.)
            .gap(8.)
            .shrink_by(0.)
            .child(
                text(&d.title)
                    .font(k.ty.ui_medium)
                    .color(k.c.text_strong)
                    .wrap_anywhere()
                    .key("title"),
            );
        if d.section != Section::Patterns {
            controls = controls
                .focusable(true)
                .tab_index(-1)
                .no_focus_ring()
                .child(bar);
        }
        controls
    }
}

fn next<T: Copy + PartialEq>(values: &[T], current: T) -> T {
    values
        .iter()
        .skip_while(|v| **v != current)
        .nth(1)
        .or(values.first())
        .copied()
        .unwrap_or(current)
}
