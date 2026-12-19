use super::{Action, App, Page, Phase, Shell, Tx};
use rune::{Cx, El, ScrollSpec, col, row, text};
use rune_kit_core::{
    Button, ButtonVariant, Kit, KitCx, KitEnv, Markdown, MarkdownStyle, scroll_bar,
};
use runestone::{
    composer::Composer,
    shell::{Desktop, Panes, scroll_edges},
    theme::WindowTheme,
    transcript::plain_text,
};

impl Desktop for App {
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
        let mut main = col();
        if let Some(error) = &self.error {
            main = main.child(plain_text(error, &k).key("error").padding(14.));
        }
        let body = match self.page {
            Page::Session(i) => self.conversation(i, &k, style, &KitEnv::of(cx)),
            _ => self.form(&k),
        };
        Panes {
            sidebar: self.sidebar(&panel, style),
            main: main.child(body.grow(1.).min_h(0.)),
            header: None,
            tabs: None,
            secondary: None,
        }
    }
}

impl App {
    fn sidebar(&self, k: &Kit, style: &WindowTheme) -> El {
        let mut list = col().key("sessions").gap(5.).scroll(ScrollSpec {
            stick_bottom: false,
        });
        for (index, c) in self.sessions.iter().enumerate().rev() {
            let selected = self.page == Page::Session(index);
            let title = c.session.history.title.clone();
            let status = format!("{} · {}", c.session.history.agent, c.status());
            let small = k.ty.small;
            let muted = if c.session.requests.is_empty() {
                k.c.text_muted
            } else {
                k.c.text_strong
            };
            list = list.child(
                Button::new(&title)
                    .help(&title)
                    .variant(if selected {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::Ghost
                    })
                    .label_with(move |font, ink| {
                        col()
                            .w_full()
                            .gap(3.)
                            .child(text(title).font(font).color(ink).w_full().truncate())
                            .child(text(status).font(small).color(muted).w_full().truncate())
                    })
                    .build(k)
                    .key(format!("session-{index}"))
                    .w_full()
                    .h(56.)
                    .shrink_by(0.)
                    .on_press(move |s: &mut App, tx: &mut Tx| s.select(index, tx)),
            );
        }
        col()
            .role("navigation")
            .label("Sessions")
            .fill(k.c.page)
            .padding(10.)
            .gap(10.)
            .child(
                Button::new("+  New session")
                    .build(k)
                    .key("new-session")
                    .w_full()
                    .on_press(|s: &mut App, _: &mut Tx| s.show(Page::New)),
            )
            .child(
                scroll_bar(
                    k,
                    "session-scroll",
                    "sessions",
                    scroll_edges(style, list.h_full(), 10.),
                )
                .grow(1.)
                .min_h(0.),
            )
            .child(
                Button::new("Settings")
                    .variant(ButtonVariant::Ghost)
                    .build(k)
                    .w_full()
                    .key("settings")
                    .on_press(|s: &mut App, _: &mut Tx| s.show(Page::Settings)),
            )
    }

    fn conversation(&self, index: usize, k: &Kit, style: &WindowTheme, env: &KitEnv) -> El {
        let c = &self.sessions[index];
        let session = &c.session;
        let h = &session.history;
        let mut header = row()
            .center_y()
            .gap(12.)
            .padding(14.)
            .child(
                col()
                    .grow(1.)
                    .min_w(0.)
                    .gap(3.)
                    .child(
                        text(&h.title)
                            .font(k.ty.ui_medium)
                            .color(k.c.text_strong)
                            .truncate(),
                    )
                    .child(
                        text(format!("{} · {}", h.agent, h.cwd.display()))
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .truncate(),
                    ),
            )
            .child(
                text(c.status())
                    .font(k.ty.small)
                    .color(k.c.std_text)
                    .key("phase"),
            );
        if matches!(session.phase, Phase::Saved | Phase::Disconnected(_)) {
            header = header.child(
                Button::new(if h.remote.is_some() {
                    "Resume"
                } else {
                    "Connect"
                })
                .build(k)
                .key("resume")
                .on_press(move |s: &mut App, _: &mut Tx| s.connect(index)),
            );
        }
        let mut body = col().child(header.shrink_by(0.));
        if let Some(error) = &session.save_error {
            body = body.child(plain_text(error, k).padding(12.))
        }
        if let Phase::Disconnected(error) = &session.phase {
            body = body.child(plain_text(error, k).padding(12.).key("disconnected"));
        }
        let messages = c.transcript.view(
            self,
            |s| match s.page {
                Page::Session(i) => &s.sessions[i].rows,
                _ => &[],
            },
            None,
            style,
            env,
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
            |s, id, open| s.current_mut().toggle(id, open),
        );
        body = body.child(messages.key("reading"));
        if let Some(request) = session.requests.front() {
            let mut buttons = row().gap(6.).flex_wrap();
            for (n, (option, label)) in request.options.iter().enumerate() {
                let id = request.id.clone();
                let option = option.clone();
                buttons = buttons.child(
                    Button::new(label)
                        .build(k)
                        .key(format!("permission-{n}"))
                        .on_press(move |s: &mut Self, _: &mut Tx| {
                            s.error = s.sessions[index]
                                .session
                                .answer(id.clone(), Some(&option))
                                .err();
                        }),
                );
            }
            let id = request.id.clone();
            buttons = buttons.child(
                Button::new("Dismiss")
                    .variant(ButtonVariant::Ghost)
                    .build(k)
                    .key("dismiss")
                    .on_press(move |s: &mut Self, _: &mut Tx| {
                        s.error = s.sessions[index].session.answer(id.clone(), None).err()
                    }),
            );
            body = body.child(
                col()
                    .key("request")
                    .padding(14.)
                    .gap(8.)
                    .fill(k.c.page)
                    .child(plain_text(
                        &format!("{} requests permission · {}", h.agent, request.title),
                        k,
                    ))
                    .child(buttons),
            );
        }
        let action = match session.phase {
            Phase::Running => Button::new("Stop").build(k).key("cancel").on_press(
                move |s: &mut Self, _: &mut Tx| s.error = s.sessions[index].session.cancel().err(),
            ),
            _ => Button::new("Send")
                .variant(ButtonVariant::Submit)
                .disabled(session.phase != Phase::Ready)
                .build(k)
                .key("send")
                .on_press(Self::submit),
        };
        let composer = Composer {
            key: "draft",
            placeholder: "Message the agent…",
            draft: |s: &mut Self| &mut s.current_mut().draft,
            submit: Self::submit,
            top: None,
            actions: Some(row().child(rune::el().grow(1.)).child(action)),
            suggest: None,
        }
        .build(&c.draft, k);
        body.child(
            col()
                .key("composer")
                .items_center()
                .shrink_by(0.)
                .child(composer.w_full().max_w(838.).padding(14.)),
        )
    }
}
