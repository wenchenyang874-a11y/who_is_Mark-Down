use crate::parse::{Document, InlineKind, Node, NodeKind, RowAlignment, SourceSpan, plain};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockStyle {
    Heading(u8),
    Code,
    Body,
    Quote,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BlockContent {
    Text(String),
    TableRow {
        header: bool,
        cells: Vec<String>,
        align: Vec<RowAlignment>,
    },
    Image {
        alt: String,
        destination: String,
    },
    Rule,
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
    pub blocks: Vec<Block>,
}

impl Layout {
    pub fn from_document(document: &Document) -> Self {
        let mut blocks = Vec::new();
        build(&document.nodes, 0, false, &mut blocks);
        Self { blocks }
    }

    pub fn row_at_line(&self, line: usize) -> usize {
        self.blocks
            .partition_point(|row| row.source.start_line <= line)
            .saturating_sub(1)
    }
}

/// Backend-neutral vertical flow measured in the consumer's logical units.
/// The backend supplies measured content heights. Only visible rows require
/// measurement, and the same placement rules can be reused by other hosts.
pub struct ViewportFlow {
    width: f32,
    height: f32,
    top: f32,
}

impl ViewportFlow {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            top: 22.0,
        }
    }

    pub fn position(&self, indent: u16) -> Option<(f32, f32, f32)> {
        if self.top >= self.height {
            return None;
        }
        let left = 24.0 + f32::from(indent.min(8)) * 14.0;
        Some((left, self.top, (self.width - left - 24.0).max(1.0)))
    }

    pub fn advance(&mut self, measured: f32, continuous_row: bool) {
        self.top += measured.max(1.0) + if continuous_row { 0.0 } else { 12.0 };
    }

    pub fn column_width(available: f32, columns: usize) -> f32 {
        available / columns.max(1) as f32
    }
}

fn build(nodes: &[Node], indent: u16, quote: bool, blocks: &mut Vec<Block>) {
    let body = if quote {
        BlockStyle::Quote
    } else {
        BlockStyle::Body
    };
    for node in nodes {
        let content = match &node.kind {
            NodeKind::Heading(depth) => (
                BlockStyle::Heading(*depth),
                BlockContent::Text(plain(&node.children)),
            ),
            NodeKind::Paragraph => (body, paragraph(node)),
            NodeKind::CodeBlock(_) => (BlockStyle::Code, BlockContent::Text(plain(&node.children))),
            NodeKind::Quote => {
                build(&node.children, indent.saturating_add(1), true, blocks);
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
                    let (first, rest) = if inline_end > 0 {
                        let (inline, rest) = item.children.split_at(inline_end);
                        (plain(inline), rest)
                    } else if let Some((
                        Node {
                            kind: NodeKind::Paragraph,
                            children,
                            ..
                        },
                        rest,
                    )) = item.children.split_first()
                    {
                        (plain(children), rest)
                    } else {
                        (String::new(), item.children.as_slice())
                    };
                    blocks.push(Block {
                        style: body,
                        content: BlockContent::Text(marker + &first),
                        source: item.source.clone(),
                        indent,
                    });
                    build(rest, indent.saturating_add(1), quote, blocks);
                }
                continue;
            }
            NodeKind::Table(align) => {
                for row in &node.children {
                    let cells = row
                        .children
                        .iter()
                        .map(|cell| plain(&cell.children))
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
            NodeKind::Inline(_) => {
                let text = plain(std::slice::from_ref(node));
                if text.is_empty() {
                    continue;
                }
                (body, BlockContent::Text(text))
            }
            _ => {
                build(&node.children, indent, quote, blocks);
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
    if let [image] = node.children.as_slice()
        && let NodeKind::Inline(InlineKind::Image(destination)) = &image.kind
    {
        return BlockContent::Image {
            alt: plain(&image.children),
            destination: destination.clone(),
        };
    }
    BlockContent::Text(plain(&node.children))
}
