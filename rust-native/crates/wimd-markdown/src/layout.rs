use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use crate::inline::RichText;
use crate::parse::{
    Document, Heading, InlineKind, Node, NodeKind, RowAlignment, SourceSpan, plain,
};
use crate::{Graphic, Highlight, highlight::highlight};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockStyle {
    Heading(u8),
    Code,
    Body,
    Quote,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BlockContent {
    Text(RichText),
    Details {
        summary: RichText,
        open: bool,
        end: usize,
    },
    Code {
        text: String,
        language: Option<String>,
        highlights: Vec<Highlight>,
    },
    Task {
        text: RichText,
        checked: bool,
        marker: Range<usize>,
    },
    TableRow {
        header: bool,
        cells: Vec<RichText>,
        align: Vec<RowAlignment>,
    },
    Graphic {
        fallback: String,
        graphic: Graphic,
    },
    Rule,
}

impl BlockContent {
    pub fn text_items(&self) -> &[RichText] {
        match self {
            Self::Text(text) | Self::Task { text, .. } | Self::Details { summary: text, .. } => {
                std::slice::from_ref(text)
            }
            Self::TableRow { cells, .. } => cells,
            _ => &[],
        }
    }

    pub fn graphics(&self) -> impl Iterator<Item = &Graphic> {
        let block = match self {
            Self::Graphic { graphic, .. } => Some(graphic),
            _ => None,
        };
        block.into_iter().chain(
            self.text_items()
                .iter()
                .flat_map(|item| item.graphics.iter().map(|item| &item.graphic)),
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Block {
    pub style: BlockStyle,
    pub content: BlockContent,
    pub source: SourceSpan,
    pub indent: u16,
}

/// Logical rows shared by all drawing backends. Pixel measurements remain the
/// renderer's job; navigation uses this ordered source index in every view.
#[derive(Default)]
pub struct Layout {
    list_lines: Vec<usize>,
    blocks: Vec<Block>,
    headings: Vec<Heading>,
    anchors: Vec<usize>,
    heading_ends: Vec<usize>,
    footnotes: HashMap<String, usize>,
}

impl Layout {
    pub fn from_document(document: &Document) -> Self {
        let mut blocks = Vec::new();
        let mut footnotes = HashMap::new();
        build(
            &crate::html::expand(&document.nodes),
            0,
            false,
            &mut blocks,
            &mut footnotes,
        );
        let mut following = Vec::<usize>::new();
        let mut heading_ends = vec![usize::MAX; document.headings.len()];
        for (index, heading) in document.headings.iter().enumerate().rev() {
            while following
                .last()
                .is_some_and(|&next| document.headings[next].depth > heading.depth)
            {
                following.pop();
            }
            if let Some(&next) = following.last() {
                heading_ends[index] = document.headings[next].source.start_line;
            }
            following.push(index);
        }
        let mut anchors: Vec<_> = (0..document.headings.len()).collect();
        anchors.sort_unstable_by(|&left, &right| {
            document.headings[left]
                .anchor
                .cmp(&document.headings[right].anchor)
        });
        fn collect(nodes: &[crate::Node], lines: &mut Vec<usize>) {
            for node in nodes {
                if matches!(node.kind, NodeKind::ListItem) {
                    lines.push(node.source.start_line);
                }
                collect(&node.children, lines);
            }
        }
        let mut list_lines = Vec::new();
        collect(&document.nodes, &mut list_lines);
        Self {
            list_lines,
            blocks,
            headings: document.headings.clone(),
            anchors,
            heading_ends,
            footnotes,
        }
    }

    pub fn is_list_line(&self, line: usize) -> bool {
        self.list_lines.binary_search(&line).is_ok()
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn headings(&self) -> &[Heading] {
        &self.headings
    }

    pub fn row_at_line(&self, line: usize) -> usize {
        let index = self
            .blocks
            .partition_point(|row| row.source.start_line < line);
        if self
            .blocks
            .get(index)
            .is_some_and(|row| row.source.start_line == line)
        {
            index
        } else {
            index.saturating_sub(1)
        }
    }

    pub fn heading_at_line(&self, line: usize) -> Option<usize> {
        self.headings
            .partition_point(|heading| heading.source.start_line <= line)
            .checked_sub(1)
    }

    pub fn heading_on_line(&self, line: usize) -> Option<&Heading> {
        let heading = self.headings.get(self.heading_at_line(line)?)?;
        (heading.source.start_line == line).then_some(heading)
    }

    pub fn heading_for_anchor(&self, anchor: &str) -> Option<&Heading> {
        let index = self
            .anchors
            .binary_search_by(|&index| self.headings[index].anchor.as_str().cmp(anchor))
            .ok()?;
        self.headings.get(self.anchors[index])
    }

    /// Resolve a same-document link, including UTF-8 percent escapes.
    pub fn heading_for_fragment(&self, destination: &str) -> Option<&Heading> {
        let fragment = destination.strip_prefix('#')?;
        if !fragment.contains('%') {
            return self.heading_for_anchor(fragment);
        }
        let mut bytes = fragment.bytes();
        let mut decoded = Vec::with_capacity(fragment.len());
        while let Some(byte) = bytes.next() {
            if byte == b'%' {
                let high = char::from(bytes.next()?).to_digit(16)?;
                let low = char::from(bytes.next()?).to_digit(16)?;
                decoded.push((high * 16 + low) as u8);
            } else {
                decoded.push(byte);
            }
        }
        self.heading_for_anchor(std::str::from_utf8(&decoded).ok()?)
    }

    pub fn line_for_fragment(&self, destination: &str) -> Option<usize> {
        if destination == "#" {
            return Some(0);
        }
        if let Some(label) = destination.strip_prefix("#fn:") {
            return self.footnotes.get(label).copied();
        }
        self.heading_for_fragment(destination)
            .map(|heading| heading.source.start_line)
    }

    /// Model indices stay stable when the current screen folds sections.
    /// Hidden nested ranges are unioned without rescanning the document.
    pub fn visible_rows(&self, folded: &HashSet<String>) -> Vec<usize> {
        self.visible_rows_with_details(folded, &HashSet::new())
    }

    pub fn visible_rows_with_details(
        &self,
        folded: &HashSet<String>,
        details: &HashSet<usize>,
    ) -> Vec<usize> {
        if folded.is_empty()
            && details.is_empty()
            && !self
                .blocks
                .iter()
                .any(|block| matches!(block.content, BlockContent::Details { open: false, .. }))
        {
            return (0..self.blocks.len()).collect();
        }
        let mut hidden = self
            .headings
            .iter()
            .zip(&self.heading_ends)
            .filter(|(heading, _)| folded.contains(&heading.anchor))
            .peekable();
        let mut until = 0;
        let mut detail_end = 0;
        let mut rows = Vec::with_capacity(self.blocks.len());
        for (index, block) in self.blocks.iter().enumerate() {
            let line = block.source.start_line;
            while hidden
                .peek()
                .is_some_and(|(heading, _)| heading.source.start_line < line)
            {
                if let Some((_, end)) = hidden.next() {
                    until = until.max(*end);
                }
            }
            if index >= detail_end && line >= until {
                rows.push(index);
                if let BlockContent::Details { open, end, .. } = block.content
                    && open == details.contains(&index)
                {
                    detail_end = end;
                }
            }
        }
        rows
    }

    pub fn reveal_details(&self, row: usize, details: &mut HashSet<usize>) {
        for (index, block) in self.blocks.iter().enumerate().take(row) {
            if let BlockContent::Details { open, end, .. } = block.content
                && row < end
            {
                if open {
                    details.remove(&index);
                } else {
                    details.insert(index);
                }
            }
        }
    }

    pub fn reveal(&self, line: usize, folded: &mut HashSet<String>) {
        for (heading, &end) in self.headings.iter().zip(&self.heading_ends) {
            if heading.source.start_line < line && line < end {
                folded.remove(&heading.anchor);
            }
        }
    }
}

/// Resolve an editable checkbox against the same UTF-8 source used to parse it.
/// Callers can replace exactly the one ASCII marker byte in their undo buffer.
pub fn task_replacement(source: &str, marker: Range<usize>, checked: bool) -> Option<(usize, u8)> {
    source
        .as_bytes()
        .get(marker.clone())?
        .windows(3)
        .enumerate()
        .find_map(|(offset, token)| {
            let replacement = match (checked, token) {
                (true, b"[x]" | b"[X]") => b' ',
                (false, b"[ ]") => b'x',
                _ => return None,
            };
            Some((marker.start + offset + 1, replacement))
        })
}

/// Backend-neutral vertical flow measured in the consumer's logical units.
/// The backend supplies measured content heights. Only visible rows require
/// measurement, and the same placement rules can be reused by other hosts.
pub struct ViewportFlow {
    width: f32,
    height: f32,
    top: f32,
    margin: f32,
}

impl ViewportFlow {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            top: 22.0,
            margin: 24.0,
        }
    }

    pub fn with_margins(mut self, horizontal: f32, top: f32) -> Self {
        self.margin = horizontal;
        self.top = top;
        self
    }

    pub fn with_width_limit(mut self, content_width: f32) -> Self {
        self.margin = self.margin.max((self.width - content_width) / 2.0);
        self
    }

    pub fn with_offset(mut self, offset: f32) -> Self {
        self.top -= offset;
        self
    }

    pub fn cursor(&self) -> f32 {
        self.top
    }

    pub fn position(&self, indent: u16) -> Option<(f32, f32, f32)> {
        if self.top >= self.height {
            return None;
        }
        let indent =
            (f32::from(indent.min(8)) * 14.0).min((self.width - 2.0 * self.margin - 96.0).max(0.0));
        let left = self.margin + indent;
        Some((left, self.top, (self.width - left - self.margin).max(1.0)))
    }

    pub fn advance(&mut self, measured: f32, continuous_row: bool) {
        self.advance_with_gap(measured, if continuous_row { 0.0 } else { 12.0 });
    }

    pub fn advance_with_gap(&mut self, measured: f32, gap: f32) {
        self.top += measured.max(1.0) + gap;
    }

    pub fn column_width(available: f32, columns: usize) -> f32 {
        available / columns.max(1) as f32
    }
}

fn build(
    nodes: &[Node],
    indent: u16,
    quote: bool,
    blocks: &mut Vec<Block>,
    footnotes: &mut HashMap<String, usize>,
) {
    let body = if quote {
        BlockStyle::Quote
    } else {
        BlockStyle::Body
    };
    for node in nodes {
        let content = match &node.kind {
            NodeKind::Heading(depth) => (
                BlockStyle::Heading(*depth),
                BlockContent::Text(RichText::new(&node.children, String::new())),
            ),
            NodeKind::Paragraph => (body, paragraph(node)),
            NodeKind::CodeBlock(Some(language)) if language.eq_ignore_ascii_case("mermaid") => {
                let text = plain(&node.children);
                (
                    body,
                    BlockContent::Graphic {
                        graphic: Graphic::Mermaid(text.as_str().into()),
                        fallback: text,
                    },
                )
            }
            NodeKind::CodeBlock(language) => {
                let text = plain(&node.children);
                let highlights = highlight(&text, language.as_deref());
                (
                    BlockStyle::Code,
                    BlockContent::Code {
                        text,
                        language: language.clone(),
                        highlights,
                    },
                )
            }
            NodeKind::Quote => {
                build(
                    &node.children,
                    indent.saturating_add(1),
                    true,
                    blocks,
                    footnotes,
                );
                continue;
            }
            NodeKind::List(start) => {
                for (index, item) in node.children.iter().enumerate() {
                    let marker = start.map_or_else(
                        || "• ".to_owned(),
                        |initial| format!("{}. ", initial.saturating_add(index as u64)),
                    );
                    let inline_end = item
                        .children
                        .iter()
                        .position(|child| !matches!(child.kind, NodeKind::Inline(_)))
                        .unwrap_or(item.children.len());
                    let (inline, rest) = if inline_end > 0 {
                        item.children.split_at(inline_end)
                    } else if let Some((
                        Node {
                            kind: NodeKind::Paragraph,
                            children,
                            ..
                        },
                        rest,
                    )) = item.children.split_first()
                    {
                        (children.as_slice(), rest)
                    } else {
                        (&[][..], item.children.as_slice())
                    };
                    let content = if let Some((
                        Node {
                            kind: NodeKind::Inline(InlineKind::Task(checked)),
                            source,
                            ..
                        },
                        rest,
                    )) = inline.split_first()
                    {
                        BlockContent::Task {
                            text: RichText::new(rest, String::new()),
                            checked: *checked,
                            marker: source.bytes.clone(),
                        }
                    } else {
                        BlockContent::Text(RichText::new(inline, marker))
                    };
                    blocks.push(Block {
                        style: body,
                        content,
                        source: item.source.clone(),
                        indent,
                    });
                    build(rest, indent.saturating_add(1), quote, blocks, footnotes);
                }
                continue;
            }
            NodeKind::Table(align) => {
                for row in &node.children {
                    let cells = row
                        .children
                        .iter()
                        .map(|cell| RichText::new(&cell.children, String::new()))
                        .collect();
                    blocks.push(Block {
                        style: body,
                        content: BlockContent::TableRow {
                            header: matches!(row.kind, NodeKind::TableHead),
                            cells,
                            align: align.clone(),
                        },
                        source: row.source.clone(),
                        indent,
                    });
                }
                continue;
            }
            NodeKind::Rule => (body, BlockContent::Rule),
            NodeKind::RawHtml(_) => continue,
            NodeKind::Details { open } => {
                let split = node
                    .children
                    .iter()
                    .position(|node| matches!(node.kind, NodeKind::Summary));
                let summary = split.map_or_else(
                    || RichText::new(&[], "详情".into()),
                    |index| RichText::new(&node.children[index].children, String::new()),
                );
                let row = blocks.len();
                blocks.push(Block {
                    style: body,
                    content: BlockContent::Rule,
                    source: node.source.clone(),
                    indent,
                });
                build(
                    &node.children,
                    indent.saturating_add(1),
                    quote,
                    blocks,
                    footnotes,
                );
                blocks[row].content = BlockContent::Details {
                    summary,
                    open: *open,
                    end: blocks.len(),
                };
                continue;
            }
            NodeKind::Summary => continue,
            NodeKind::FootnoteDefinition(label) => {
                footnotes
                    .entry(label.clone())
                    .or_insert(node.source.start_line);
                blocks.push(Block {
                    style: body,
                    content: BlockContent::Text(RichText::new(&[], format!("[{label}]"))),
                    source: node.source.clone(),
                    indent,
                });
                build(
                    &node.children,
                    indent.saturating_add(1),
                    quote,
                    blocks,
                    footnotes,
                );
                continue;
            }
            NodeKind::Inline(InlineKind::Math {
                display: true,
                source,
            }) => (
                body,
                BlockContent::Graphic {
                    graphic: Graphic::Math {
                        source: source.as_str().into(),
                        display: true,
                    },
                    fallback: format!("$${source}$$"),
                },
            ),
            NodeKind::Inline(_) => {
                let text = RichText::new(std::slice::from_ref(node), String::new());
                if text.text.trim().is_empty() {
                    continue;
                }
                (body, BlockContent::Text(text))
            }
            _ => {
                build(&node.children, indent, quote, blocks, footnotes);
                continue;
            }
        };
        blocks.push(Block {
            style: content.0,
            content: content.1,
            source: node.source.clone(),
            indent,
        });
    }
}

fn paragraph(node: &Node) -> BlockContent {
    if let [only] = node.children.as_slice() {
        match &only.kind {
            NodeKind::Inline(InlineKind::Image(destination)) => {
                return BlockContent::Graphic {
                    fallback: plain(&only.children),
                    graphic: Graphic::Image(destination.as_str().into()),
                };
            }
            NodeKind::Inline(InlineKind::Math {
                display: true,
                source,
            }) => {
                return BlockContent::Graphic {
                    fallback: format!("$${source}$$"),
                    graphic: Graphic::Math {
                        source: source.as_str().into(),
                        display: true,
                    },
                };
            }
            _ => (),
        }
    }
    BlockContent::Text(RichText::new(&node.children, String::new()))
}
