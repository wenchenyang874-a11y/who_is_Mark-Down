use wimd_markdown::{BlockContent, Layout};

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub struct Position {
    pub row: usize,
    pub column: usize,
    pub unit: u32,
}

#[derive(Clone, Copy)]
pub struct Selection {
    pub anchor: Position,
    pub end: Position,
}

impl Selection {
    pub fn bounds(self) -> (Position, Position) {
        (self.anchor.min(self.end), self.anchor.max(self.end))
    }

    pub fn in_item(self, row: usize, column: usize, units: u32) -> std::ops::Range<u32> {
        let (start, finish) = self.bounds();
        let key = (row, column);
        let first = (start.row, start.column);
        let last = (finish.row, finish.column);
        if key < first || key > last {
            return 0..0;
        }
        let from = if key == first {
            start.unit.min(units)
        } else {
            0
        };
        let to = if key == last {
            finish.unit.min(units)
        } else {
            units
        };
        from..to
    }
}

pub fn text_at(layout: &Layout, row: usize, column: usize) -> Option<&str> {
    let content = &layout.blocks().get(row)?.content;
    match content {
        BlockContent::Code { text, .. } => (column == 0).then_some(text.as_str()),
        BlockContent::Graphic { fallback, .. } => (column == 0).then_some(fallback.as_str()),
        _ => content
            .text_items()
            .get(column)
            .map(|text| text.text.as_str()),
    }
}

pub fn preview_text(
    layout: &Layout,
    rows: &[usize],
    selection: Option<Selection>,
    limit: usize,
) -> Option<String> {
    let mut output = String::new();
    let mut previous_row = None;
    for &row in rows {
        let columns = layout.blocks()[row].content.text_items().len().max(1);
        for column in 0..columns {
            let Some(text) = text_at(layout, row, column) else {
                continue;
            };
            let text = if let Some(selection) = selection {
                let range = selection.in_item(row, column, text.encode_utf16().count() as u32);
                if range.is_empty() {
                    continue;
                }
                &text[byte_at(text, range.start)..byte_at(text, range.end)]
            } else {
                text
            };
            if output.len() + text.len() + 2 > limit {
                return None;
            }
            if let Some(previous) = previous_row {
                output.push_str(if previous == row { "\t" } else { "\r\n\r\n" });
            }
            output.push_str(text);
            previous_row = Some(row);
        }
    }
    Some(output)
}

fn byte_at(text: &str, unit: u32) -> usize {
    let mut current = 0;
    for (byte, value) in text.char_indices() {
        if current >= unit {
            return byte;
        }
        current += value.len_utf16() as u32;
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wimd_markdown::Document;

    #[test]
    fn selection_spans_rows_and_uses_utf16_cluster_offsets() {
        let layout = Layout::from_document(&Document::parse("甲🙂乙\n\n第二段"));
        let selection = Selection {
            anchor: Position {
                row: 1,
                column: 0,
                unit: 2,
            },
            end: Position {
                row: 0,
                column: 0,
                unit: 1,
            },
        };
        assert_eq!(
            preview_text(&layout, &[0, 1], Some(selection), 100).as_deref(),
            Some("🙂乙\r\n\r\n第二")
        );
    }
}
