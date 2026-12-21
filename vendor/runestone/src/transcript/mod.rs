mod row;
mod scroll;

use crate::theme::ResolvedAppearance;
use row::Surfaces;
pub use row::{Body, Disclosure, Row, Status, Task, plain_text};
use rune::{El, GrowthSpec, col};
use rune_kit_core::Kit;
pub use scroll::Transcript;
use std::rc::Rc;

impl Transcript {
    /// Pass None for arbitrary row edits. For a streaming list, pass Some(revision)
    /// and bump it whenever the ID sequence changes except by appending.
    /// The caller owns expansion. Update its rows in response to changed(id, expanded).
    pub fn view<S: 'static, T: 'static>(
        self: &Rc<Self>,
        state: &S,
        rows: fn(&S) -> &[Row<T>],
        revision: Option<u64>,
        style: &ResolvedAppearance<'_>,
        render: impl Fn(&T, &Kit) -> El + 'static,
        changed: fn(&mut S, u64, bool),
    ) -> El {
        let surface = Surfaces {
            window: style.window(),
            card: style.card(),
            recessed: style.recessed(),
            reduced: style.reduced_motion(),
        };
        let thread = self.clone();
        let list = col()
            .key("rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                rows(state).len(),
                64.,
                move |s: &S, i| format!("row-{}", rows(s)[i].id).into(),
                move |s: &S, i| surface.row(&thread, rows(s), i, &render, changed),
            );
        let list = match revision {
            Some(version) => list
                .virtual_rows_version(version)
                .virtual_rows_append_only(),
            None => list,
        };
        let viewport = self.viewport::<S>(list);
        self.frame::<S>(style, viewport)
    }
}
