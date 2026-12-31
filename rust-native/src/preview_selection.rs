use std::ops::Range;
use wimd_markdown::{BlockContent, Graphic, Layout};

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub struct Position {
    pub row: usize,
    pub column: usize,
    pub unit: u32,
}

#[derive(Clone, Copy)]
pub enum SourceHit {
    Text(Position),
    Block(usize),
}

impl SourceHit {
    pub fn row(self) -> usize {
        match self {
            Self::Text(p) => p.row,
            Self::Block(row) => row,
        }
    }

    /// DirectWrite counts UTF-16 units, the parser and Scintilla use UTF-8.
    /// Never search for a string in the document: repeated text, entities and
    /// generated list markers would quietly send the caret to the wrong token.
    /// A point is an empty range. A formula owns the complete original token,
    /// including both delimiters, for feedback only, never an editor selection.
    pub fn source(self, layout: &Layout, source: &str) -> Option<Range<usize>> {
        let block = layout.blocks().get(self.row())?;
        let fallback = block.source.bytes.start;
        let raw = source.get(block.source.bytes.clone())?;
        if matches!(
            block.content,
            BlockContent::Graphic {
                graphic: Graphic::Math { .. },
                ..
            }
        ) {
            // A paragraph span can include the CRLF after the closing fence.
            // Its end must never light up the start of the following paragraph.
            let token = raw.trim_start();
            let start = fallback + raw.len() - token.len();
            let end = start + token.trim_end().len();
            return Some(start..end);
        }
        let Self::Text(p) = self else {
            return Some(fallback..fallback);
        };
        let exact = || {
            let text = text_at(layout, p.row, p.column)?;
            let byte = byte_at(text, p.unit);
            if byte >= text.len() {
                return None;
            }
            if let BlockContent::Code { .. } = &block.content {
                // Fences can contain the same substring many times. Walk from
                // the opener and accept only a verified prefix (including CRLF).
                if !raw.starts_with("```") && !raw.starts_with("~~~") {
                    return None;
                }
                let mut start = raw.find('\n')? + 1;
                if raw[start..].starts_with(text) {
                    let pos = fallback + start + byte;
                    return Some(pos..pos);
                }
                let mut remaining = byte;
                for rendered in text.split_inclusive('\n') {
                    let line = rendered.trim_end_matches(['\r', '\n']);
                    let rest = raw.get(start..)?.strip_prefix(line)?;
                    if remaining < line.len() {
                        let pos = fallback + start + remaining;
                        return Some(pos..pos);
                    }
                    let eol = if rest.starts_with("\r\n") {
                        2
                    } else if rest.starts_with('\n') {
                        1
                    } else {
                        return None;
                    };
                    start += line.len() + eol;
                    remaining = remaining.checked_sub(rendered.len())?;
                }
                return None;
            }
            let rich = block.content.text_items().get(p.column)?;
            let run = rich
                .runs
                .get(rich.runs.partition_point(|r| r.display.end <= byte))?;
            if !run.display.contains(&byte) {
                return None;
            }
            let original = source.get(run.source.bytes.clone())?;
            if let Some(g) = rich.graphics.iter().find(|g| g.display.contains(&byte)) {
                return (matches!(g.graphic, Graphic::Math { .. })
                    && run.display == g.display
                    && block.source.bytes.start <= run.source.bytes.start
                    && run.source.bytes.end <= block.source.bytes.end)
                    .then(|| run.source.bytes.clone());
            }
            let displayed = rich.text.get(run.display.clone())?;
            let start = if original == displayed {
                run.source.bytes.start
            } else if run.style.monospace && original.starts_with('`') {
                let ticks = original.bytes().take_while(|&c| c == b'`').count();
                let content = original.get(ticks..original.len().checked_sub(ticks)?)?;
                if content != displayed || !original.ends_with(&original[..ticks]) {
                    return None;
                }
                run.source.bytes.start + ticks
            } else {
                return None;
            };
            let result = start + (byte - run.display.start);
            (block.source.bytes.contains(&result) && source.is_char_boundary(result))
                .then_some(result..result)
        };
        Some(exact().unwrap_or(fallback..fallback))
    }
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

    fn locate(source: &str, row: usize, column: usize, unit: u32) -> usize {
        let layout = Layout::from_document(&Document::parse(source));
        SourceHit::Text(Position { row, column, unit })
            .source(&layout, source)
            .unwrap()
            .start
    }

    #[test]
    fn links_and_repeated_formatted_text_use_token_offsets_not_string_search() {
        let text = "重复🙂 **重复** 和 [重复](page.md)\r\n";
        assert_eq!(locate(text, 0, 0, 5), text.find("**").unwrap() + 2);
        assert_eq!(locate(text, 0, 0, 11), text.rfind("重复").unwrap() + 3);
        let text = "## 中文🙂字\n";
        assert_eq!(locate(text, 0, 0, 4), text.find('字').unwrap());
    }

    #[test]
    fn maps_cells_and_literal_code_but_not_generated_glyphs() {
        let table = "| 甲 | 乙 |\n|---|---|\n| 甲 | 乙 |\n";
        assert_eq!(locate(table, 1, 1, 0), table.rfind('乙').unwrap());
        let code = "~~~rs\nabc🙂xyz\n~~~\n";
        assert_eq!(locate(code, 0, 0, 5), code.find('x').unwrap());
        let windows = "~~~rs\r\nabc🙂\r\n中文\r\n~~~\r\n";
        let layout = Layout::from_document(&Document::parse(windows));
        let displayed = text_at(&layout, 0, 0).unwrap();
        let unit = displayed.split_once("文").unwrap().0.encode_utf16().count() as u32;
        assert_eq!(locate(windows, 0, 0, unit), windows.find('文').unwrap());
        let inline = "示例 `abc` 完毕";
        assert_eq!(locate(inline, 0, 0, 4), inline.find('b').unwrap());
        assert_eq!(locate("中文 &amp; 甲", 0, 0, 3), 0);
    }

    #[test]
    fn unmapped_positions_return_their_own_block_start() {
        let text = "第一段\n\n$$x+y$$\n";
        let layout = Layout::from_document(&Document::parse(text));
        let start = text.find("$$").unwrap();
        assert_eq!(
            SourceHit::Block(1).source(&layout, text),
            Some(start..start + 7)
        );
        assert_eq!(SourceHit::Block(2).source(&layout, text), None);
        assert_eq!(SourceHit::Block(1).source(&layout, ""), None);
        assert_eq!(locate("前文\n\n正文", 1, 0, 100), "前文\n\n".len());
    }

    #[test]
    fn math_ranges_include_both_delimiters_but_no_neighboring_text() {
        for eol in ["\n", "\r\n"] {
            let formula = ["$$", "a", "=", "b + c", "", "+ d", "$$"].join(eol);
            let text = ["前文🙂", "", &formula, "", &formula, "", "后文"].join(eol);
            let layout = Layout::from_document(&Document::parse(&text));
            let expected = text.rfind(&formula).unwrap();
            let span = SourceHit::Block(2).source(&layout, &text).unwrap();
            assert_eq!(span, expected..expected + formula.len());
            assert_eq!(&text[span], formula);
        }
        let text = "中🙂 $x+y$ 和 $x+y$。";
        let layout = Layout::from_document(&Document::parse(text));
        let rich = &layout.blocks()[0].content.text_items()[0];
        let unit = rich.text[..rich.graphics[1].display.start]
            .encode_utf16()
            .count() as u32;
        let hit = SourceHit::Text(Position {
            row: 0,
            column: 0,
            unit,
        });
        let start = text.rfind("$x+y$").unwrap();
        assert_eq!(hit.source(&layout, text), Some(start..start + 5));
    }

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
