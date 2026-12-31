//! Source colors use the preview parser's byte ranges, never rendered text offsets.
use std::{cell::Cell, ops::Range};

use wimd_markdown::{Document, InlineKind, Node, NodeKind};
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::GetClientRect,
};

use crate::{
    appearance::{Color, Palette},
    editor::{self, call},
};

const SCI_STARTSTYLING: u32 = 2032;
const SCI_SETSTYLINGEX: u32 = 2073;
const SCI_POSITIONFROMPOINT: u32 = 2022;

// Scintilla reserves 32 and above for default text, line numbers, etc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Ink {
    Text = 0,
    Heading,
    Quote,
    Code,
    Link,
    Marker,
}

pub fn ids() -> impl Iterator<Item = usize> {
    Ink::Heading as usize..=Ink::Marker as usize
}

pub fn colors(p: Palette) -> impl Iterator<Item = (usize, Color)> {
    let (quote, code, link) = if p.dark {
        (0x84d6bc, 0xf4b987, 0x8fc3ff)
    } else {
        (0x19715f, 0xa24820, 0x2159a8)
    };
    ids().zip([
        p.source_ink(p.accent),
        p.source_ink(Color::hex(quote).mix(p.accent, 9)),
        p.source_ink(Color::hex(code).mix(p.accent, 8)),
        p.source_ink(Color::hex(link).mix(p.link, 15)),
        p.source_ink(p.muted),
    ])
}

// Store only transitions, including intervening plain text. Do not retain the
// parser tree or allocate a byte of style data per byte of an entire document.
struct Run {
    end: u32,
    ink: Ink,
}

#[derive(Default)]
pub struct Map(Vec<Run>);

impl Map {
    pub fn from_document(document: &Document) -> Self {
        let mut map = Self::default();
        for node in &document.nodes {
            map.visit(node, Ink::Text);
        }
        map
    }

    fn push(&mut self, end: usize, ink: Ink) {
        let end = end.min(u32::MAX as usize) as u32;
        if let Some(last) = self.0.last_mut() {
            if end <= last.end {
                return;
            }
            if ink == last.ink {
                last.end = end;
                return;
            }
        }
        if end != 0 {
            self.0.push(Run { end, ink });
        }
    }

    fn visit(&mut self, node: &Node, inherited: Ink) {
        use InlineKind as I;
        use NodeKind as N;
        let span = &node.source.bytes;
        let (text, gap) = match &node.kind {
            N::Heading(_) => (Ink::Heading, Ink::Marker),
            N::Quote => (Ink::Quote, Ink::Marker),
            N::ListItem | N::Inline(I::Emphasis | I::Strong | I::Strikethrough) => {
                (inherited, Ink::Marker)
            }
            N::Inline(I::Image(_) | I::Link(_)) => (Ink::Link, Ink::Link),
            // Code owns its entire source, including backticks. Never interpret
            // examples inside a fence as headings, tasks, links or emphasis.
            N::CodeBlock(_) | N::Inline(I::Code(_) | I::Monospace | I::Math { .. }) => {
                self.push(span.start, inherited);
                self.push(span.end, Ink::Code);
                return;
            }
            N::Rule | N::Inline(I::Task(_) | I::Footnote(_)) => (Ink::Marker, Ink::Marker),
            _ => (inherited, inherited),
        };
        self.push(span.start, inherited);
        for child in &node.children {
            // Container delimiters are the gaps between child spans. This also
            // covers Setext headings, nested markup and multi-byte text.
            if gap != text {
                self.push(child.source.bytes.start, gap);
            }
            if matches!(child.kind, N::Inline(I::Text(_) | I::Break { .. })) {
                // These leaves have no children and simply inherit their container.
                self.push(child.source.bytes.end, text);
                continue;
            }
            self.visit(child, text);
        }
        self.push(span.end, gap);
    }

    fn bytes(&self, range: Range<usize>) -> Vec<u8> {
        let mut output = Vec::with_capacity(range.len());
        let first = self
            .0
            .partition_point(|run| run.end as usize <= range.start);
        for run in &self.0[first..] {
            let end = (run.end as usize).min(range.end);
            output.resize(end - range.start, run.ink as u8);
            if end == range.end {
                break;
            }
        }
        output.resize(range.len(), Ink::Text as u8);
        output
    }
}

pub struct Viewport {
    map: Map,
    covered: Cell<(usize, usize)>,
}

impl Viewport {
    pub fn new(map: Map) -> Self {
        Self {
            map,
            covered: Cell::new((0, 0)),
        }
    }

    pub fn update(&self, editor: HWND) {
        let first = call(editor, editor::SCI_GETFIRSTVISIBLELINE, 0, 0).max(0) as usize;
        let page = call(editor, editor::SCI_LINESONSCREEN, 0, 0).max(1) as usize;
        let line = |row| call(editor, editor::SCI_DOCLINEFROMVISIBLE, row, 0).max(0) as usize;
        let position = |line| call(editor, editor::SCI_POSITIONFROMLINE, line, 0);
        let start = position(line(first)).max(0) as usize;
        let end = usize::try_from(position(line(first + page) + 1))
            .unwrap_or_else(|_| editor::length(editor));
        let (left, right) = self.covered.get();
        if end <= start || (left <= start && end <= right) {
            return;
        }
        // A single wrapped line can be megabytes long. In that case use
        // Scintilla's character-aligned visible positions instead of the line.
        let range = if end - start > 64 * 1024 {
            let mut rect = RECT::default();
            if unsafe { GetClientRect(editor, &mut rect) }.is_err() {
                return;
            }
            let at = |x, y| call(editor, SCI_POSITIONFROMPOINT, x, y).max(0) as usize;
            let top = at(0, 0);
            let bottom = at(rect.right.max(1) as usize, rect.bottom.max(1) as isize);
            top..bottom
        } else {
            let from = position(line(first.saturating_sub(page)));
            let to = position(line(first + 2 * page) + 1);
            // Prefetch one screen on either side, unless a huge adjacent
            // paragraph would put unbounded work on the UI thread.
            let from = usize::try_from(from).unwrap_or(start).min(start);
            let to = usize::try_from(to)
                .unwrap_or_else(|_| editor::length(editor))
                .max(end);
            let from = if start - from <= 32 * 1024 {
                from
            } else {
                start
            };
            let to = if to - end <= 32 * 1024 { to } else { end };
            from..to
        };
        if range.is_empty() || (left <= range.start && range.end <= right) {
            return;
        }
        // Preserve the contiguous covered interval when scrolling. Jumping to
        // a distant location must not mark the unvisited gap as styled.
        let mut dirty = range.clone();
        if range.start <= right && range.end >= left {
            if range.start >= left {
                dirty.start = right;
            } else if range.end <= right {
                dirty.end = left;
            }
            self.covered
                .set((left.min(range.start), right.max(range.end)));
        } else {
            self.covered.set((range.start, range.end));
        }
        let bytes = self.map.bytes(dirty.clone());
        call(editor, SCI_STARTSTYLING, dirty.start, 0);
        call(
            editor,
            SCI_SETSTYLINGEX,
            bytes.len(),
            bytes.as_ptr() as isize,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::Theme;

    #[test]
    fn styles_follow_original_bytes_and_ignore_code_contents() {
        let source = "# 标题🙂 **强调**\r\n\r\n> 引用 [名字](note.md) 与 \x60foo\x60\r\n\r\n- [ ] 清单\r\n\r\n\x60\x60\x60md\r\n# 假标题\r\n\x60\x60\x60\r\n\r\n正文";
        let map = Map::from_document(&Document::parse(source));
        let all = map.bytes(0..source.len());
        for (text, ink) in [
            ("# ", Ink::Marker),
            ("标题🙂", Ink::Heading),
            ("**", Ink::Marker),
            ("强调", Ink::Heading),
            ("引用", Ink::Quote),
            ("名字", Ink::Link),
            ("note.md", Ink::Link),
            ("foo", Ink::Code),
            ("[ ]", Ink::Marker),
            ("清单", Ink::Text),
            ("# 假标题", Ink::Code),
            ("正文", Ink::Text),
        ] {
            let start = source.find(text).unwrap();
            assert!(
                all[start..start + text.len()]
                    .iter()
                    .all(|&v| v == ink as u8),
                "{text}"
            );
        }
        for i in 0..source.len() {
            let end = (i + 13).min(source.len());
            assert_eq!(map.bytes(i..end), all[i..end]);
        }
    }

    #[test]
    fn no_document_sized_map_for_plain_text() {
        let doc = Document::parse(&"普通文本。\n\n".repeat(5000));
        let map = Map::from_document(&doc);
        assert_eq!(map.0.len(), 1);
        assert_eq!(map.bytes(9..12), [0, 0, 0]);
    }

    #[test]
    fn source_colors_follow_all_themes() {
        for theme in Theme::ALL {
            let p = theme.palette();
            for (_, color) in colors(p) {
                assert!(color.contrast(p.editor) >= 4.5, "{theme:?}: {color:?}");
            }
            let inks: std::collections::HashSet<_> = colors(p).map(|(_, c)| c.0).collect();
            assert_eq!(inks.len(), ids().count());
        }
    }
}
