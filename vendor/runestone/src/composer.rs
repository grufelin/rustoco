use rune::{El, TextEdit, Tx, col};
use rune_kit_core::{Kit, TextArea};

pub struct Composer<S> {
    pub key: &'static str,
    pub placeholder: &'static str,
    pub draft: fn(&mut S) -> &mut TextEdit,
    pub submit: fn(&mut S, &mut Tx),
    pub top: Option<El>,
    pub actions: Option<El>,
}

impl<S: 'static> Composer<S> {
    pub fn build(self, value: &TextEdit, k: &Kit) -> El {
        self.build_with(value, k, |area| area)
    }

    /// Attach app-owned input hooks such as completion, selection and paste.
    /// For autocomplete, use one on_change handler to open a passive popover
    /// while the trigger matches and dismiss it when the trigger disappears.
    pub fn build_with(
        self,
        value: &TextEdit,
        k: &Kit,
        configure: impl FnOnce(TextArea) -> TextArea,
    ) -> El {
        let mut body = col().gap(8.).shrink_by(0.);
        if let Some(top) = self.top {
            body = body.child(top);
        }
        let area = TextArea::new(value)
            .width(None)
            .auto_grow(2, 6)
            .placeholder(self.placeholder);
        let area = configure(area).on_edit(self.draft).on_submit(self.submit);
        body = body.child(area.build(k).key(self.key));
        if let Some(actions) = self.actions {
            body = body.child(actions);
        }
        body
    }
}
