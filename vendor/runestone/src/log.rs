use std::ops::Range;
use std::rc::Rc;

use rune::{Color, El, GrowthSpec, ScrollSpec, TextSelection, TextStyle, col, text};
pub struct Log {
    text: String,
    rows: Vec<Range<usize>>,
    version: u64,
}

/// Cap the work of shaping one virtual row, including a megabyte on a single source line.
const ROW_BYTES: usize = 256;

fn content_version(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

impl Log {
    pub fn new(text: String) -> Self {
        let mut rows = Vec::new();
        let mut start = 0;
        for line in text.split('\n') {
            let source_len = line.len();
            let line = if start + source_len < text.len() {
                line.strip_suffix('\r').unwrap_or(line)
            } else {
                line
            };
            let mut line = line;
            let mut offset = start;
            while line.len() > ROW_BYTES {
                let count = line.floor_char_boundary(ROW_BYTES);
                rows.push(offset..offset + count);
                offset += count;
                line = &line[count..];
            }
            rows.push(offset..offset + line.len());
            start += source_len + 1;
        }
        let version = content_version(&text);
        Self {
            text,
            rows,
            version,
        }
    }

    fn source_selection(&self, selection: &TextSelection) -> Option<String> {
        let mut selected = selection.texts().iter().filter(|part| part.is_selected());
        let first = selected.next()?;
        let last = selected.next_back().unwrap_or(first);
        let locate = |part: &rune::SelectedText, from_end: bool| {
            let row = self
                .rows
                .get(part.key()?.strip_prefix("line-")?.parse::<usize>().ok()?)?;
            let range = part.range();
            let index = if from_end { range.end } else { range.start };
            Some(row.start + index.min(row.len()))
        };
        let start = locate(first, false)?;
        let end = locate(last, true)?;
        self.text.get(start..end).map(str::to_owned)
    }

    pub fn pane<S: 'static>(self: &Rc<Self>, key: &str, style: TextStyle, ink: Color) -> El {
        self.pane_capped::<S>(key, style, ink, 306.0)
    }

    pub fn pane_capped<S: 'static>(
        self: &Rc<Self>,
        key: &str,
        style: TextStyle,
        ink: Color,
        max_height: f32,
    ) -> El {
        let lines = self.clone();
        let source = self.clone();
        let line_height = (style.size * 1.35).ceil();
        let height =
            (self.rows.len() as f32 * line_height).clamp(line_height, max_height.max(line_height));

        col()
            .key(key)
            .w_full()
            .h(height)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                col()
                    .key("lines")
                    .w_full()
                    .growth(GrowthSpec::default())
                    .selection_group(true)
                    .selection_copy(move |selection| source.source_selection(selection))
                    .virtual_rows(
                        self.rows.len(),
                        line_height,
                        |_: &S, index| format!("line-{index}").into(),
                        move |_: &S, index| {
                            let line = &lines.text[lines.rows[index].clone()];
                            // Keep empty lines addressable by Rune's selection. Copy maps the
                            // placeholder back to the source position, including original CRLF.
                            let visible = if line.is_empty() { "\u{200b}" } else { line };
                            text(visible)
                                .font(style.lh(line_height))
                                .color(ink)
                                .w_full()
                                .px(10.0)
                                .wrap_anywhere()
                                .selectable(true)
                        },
                    )
                    .virtual_rows_version(self.version),
            )
    }
}
