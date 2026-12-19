use rune::{El, TextEdit, Tx, col};
use rune_kit_core::{Kit, TextArea};
use crate::shell::{Desktop, Overlay};

pub struct Composer<S> {
    pub key: &'static str,
    pub placeholder: &'static str,
    pub draft: fn(&mut S) -> &mut TextEdit,
    pub submit: fn(&mut S, &mut Tx),
    pub top: Option<El>,
    pub actions: Option<El>,
    /// Return a Desktop::popover ID on a trigger edit, e.g. typing "/".
    pub suggest: Option<fn(&TextEdit) -> Option<&'static str>>,
}

impl<S: Desktop> Composer<S> {
    pub fn build(self, value: &TextEdit, k: &Kit) -> El {
        let mut body = col().gap(8.).shrink_by(0.);
        if let Some(top) = self.top {
            body = body.child(top);
        }
        let mut area = TextArea::new(value)
            .width(None)
            .auto_grow(2, 6)
            .placeholder(self.placeholder)
            .on_edit(self.draft)
            .on_submit(self.submit);
        if let Some(suggest) = self.suggest {
            area = area.on_change(move |s: &mut S, tx: &mut Tx| {
                if s.shell().overlays.active().is_none()
                    && let Some(id) = suggest((self.draft)(s))
                {
                    s.shell_mut().overlays.open(
                        Overlay::Popover {
                            anchor: self.key,
                            id,
                        },
                        tx,
                    );
                }
            });
        }
        body = body.child(area.build(k).key(self.key));
        if let Some(actions) = self.actions {
            body = body.child(actions);
        }
        body
    }
}
