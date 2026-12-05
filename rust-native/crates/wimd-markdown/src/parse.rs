use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceSpan {
    pub bytes: Range<usize>,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InlineKind {
    Emphasis,
    Strong,
    Strikethrough,
    Monospace,
    Link(String),
    Image(String),
    Code(String),
    Text(String),
    Break { hard: bool },
    Math { display: bool, source: String },
    Footnote(String),
    Task(bool),
}

impl InlineKind {
    pub(crate) fn plain_text(&self) -> Option<&str> {
        match self {
            Self::Text(value) | Self::Code(value) | Self::Math { source: value, .. } => Some(value),
            Self::Break { hard } => Some(if *hard { "\n" } else { " " }),
            Self::Task(done) => Some(if *done { "[✓] " } else { "[ ] " }),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NodeKind {
    Heading(u8),
    Paragraph,
    Quote,
    List(Option<u64>),
    ListItem,
    CodeBlock(Option<String>),
    Table(Vec<RowAlignment>),
    TableHead,
    TableRow,
    TableCell,
    HtmlHeaderCell,
    Details { open: bool },
    Summary,
    FootnoteDefinition(String),
    Rule,
    HtmlBlock,
    RawHtml(String),
    Inline(InlineKind),
    Group,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowAlignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Node {
    pub kind: NodeKind,
    pub source: SourceSpan,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Heading {
    pub depth: u8,
    pub title: String,
    pub anchor: String,
    pub source: SourceSpan,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Document {
    pub nodes: Vec<Node>,
    pub headings: Vec<Heading>,
}

/// CommonMark is the base grammar. Defaults are the WIMD document profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParseOptions {
    pub tables: bool,
    pub task_lists: bool,
    pub strikethrough: bool,
    pub math: bool,
    pub footnotes: bool,
}

impl ParseOptions {
    pub const COMMONMARK: Self = Self {
        tables: false,
        task_lists: false,
        strikethrough: false,
        math: false,
        footnotes: false,
    };
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            tables: true,
            task_lists: true,
            strikethrough: true,
            math: true,
            footnotes: true,
        }
    }
}

impl Document {
    /// Lines are zero-based and byte spans refer to the original UTF-8 text.
    /// Raw HTML and URL destinations remain inert data for the host policy.
    pub fn parse(source: &str) -> Self {
        Self::parse_with_options(source, ParseOptions::default())
    }

    pub fn parse_with_options(source: &str, profile: ParseOptions) -> Self {
        let mut options = Options::empty();
        options.set(Options::ENABLE_TABLES, profile.tables);
        options.set(Options::ENABLE_TASKLISTS, profile.task_lists);
        options.set(Options::ENABLE_STRIKETHROUGH, profile.strikethrough);
        options.set(Options::ENABLE_MATH, profile.math);
        options.set(Options::ENABLE_FOOTNOTES, profile.footnotes);
        let bytes = source.as_bytes();
        let starts: Vec<_> = std::iter::once(0)
            .chain(bytes.iter().enumerate().filter_map(|(index, byte)| {
                (*byte == b'\n' || *byte == b'\r' && bytes.get(index + 1) != Some(&b'\n'))
                    .then_some(index + 1)
            }))
            .collect();
        let span = |bytes: Range<usize>| SourceSpan {
            start_line: starts.partition_point(|line| *line <= bytes.start) - 1,
            end_line: starts
                .partition_point(|line| *line <= bytes.end.saturating_sub(1).max(bytes.start))
                - 1,
            bytes,
        };
        let mut document = Self::default();
        let mut stack = Vec::<Node>::new();
        for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
            let node = match event {
                Event::Start(tag) => {
                    stack.push(Node {
                        kind: container(tag),
                        source: span(range),
                        children: Vec::new(),
                    });
                    continue;
                }
                Event::End(_) => stack
                    .pop()
                    .expect("pulldown-cmark emits balanced containers"),
                event => {
                    let Some(kind) = leaf(event) else { continue };
                    Node {
                        kind,
                        source: span(range),
                        children: Vec::new(),
                    }
                }
            };
            if let Some(parent) = stack.last_mut() {
                parent.children.push(node);
            } else {
                document.nodes.push(node);
            }
        }
        collect_headings(
            &document.nodes,
            &mut document.headings,
            &mut HashSet::new(),
            &mut HashMap::new(),
        );
        document
    }
}

fn container(tag: Tag<'_>) -> NodeKind {
    match tag {
        Tag::Heading { level, .. } => NodeKind::Heading(level as u8),
        Tag::Paragraph => NodeKind::Paragraph,
        Tag::HtmlBlock => NodeKind::HtmlBlock,
        Tag::BlockQuote(_) => NodeKind::Quote,
        Tag::List(start) => NodeKind::List(start),
        Tag::Item => NodeKind::ListItem,
        Tag::CodeBlock(kind) => NodeKind::CodeBlock(match kind {
            CodeBlockKind::Indented => None,
            CodeBlockKind::Fenced(info) => info.split_whitespace().next().map(str::to_owned),
        }),
        Tag::Table(columns) => NodeKind::Table(
            columns
                .into_iter()
                .map(|value| match value {
                    Alignment::Right => RowAlignment::Right,
                    Alignment::Center => RowAlignment::Center,
                    _ => RowAlignment::Left,
                })
                .collect(),
        ),
        Tag::TableHead => NodeKind::TableHead,
        Tag::TableRow => NodeKind::TableRow,
        Tag::TableCell => NodeKind::TableCell,
        Tag::FootnoteDefinition(label) => NodeKind::FootnoteDefinition(label.into_string()),
        Tag::Emphasis => NodeKind::Inline(InlineKind::Emphasis),
        Tag::Strong => NodeKind::Inline(InlineKind::Strong),
        Tag::Strikethrough => NodeKind::Inline(InlineKind::Strikethrough),
        Tag::Link { dest_url, .. } => NodeKind::Inline(InlineKind::Link(dest_url.into_string())),
        Tag::Image { dest_url, .. } => NodeKind::Inline(InlineKind::Image(dest_url.into_string())),
        _ => NodeKind::Group,
    }
}

fn leaf(event: Event<'_>) -> Option<NodeKind> {
    let inline = match event {
        Event::Text(text) => InlineKind::Text(text.into_string()),
        Event::Code(text) => InlineKind::Code(text.into_string()),
        Event::SoftBreak => InlineKind::Break { hard: false },
        Event::HardBreak => InlineKind::Break { hard: true },
        Event::TaskListMarker(done) => InlineKind::Task(done),
        Event::FootnoteReference(label) => InlineKind::Footnote(label.into_string()),
        Event::InlineMath(value) => InlineKind::Math {
            display: false,
            source: value.into_string(),
        },
        Event::DisplayMath(value) => InlineKind::Math {
            display: true,
            source: value.into_string(),
        },
        Event::Html(html) | Event::InlineHtml(html) => {
            return Some(NodeKind::RawHtml(html.into_string()));
        }
        Event::Rule => return Some(NodeKind::Rule),
        _ => return None,
    };
    Some(NodeKind::Inline(inline))
}

pub(crate) fn plain(nodes: &[Node]) -> String {
    let mut text = String::new();
    append_plain(nodes, &mut text);
    text
}

fn append_plain(nodes: &[Node], text: &mut String) {
    for node in nodes {
        match &node.kind {
            NodeKind::Inline(kind) => {
                if let Some(value) = kind.plain_text() {
                    text.push_str(value);
                } else {
                    append_plain(&node.children, text);
                }
            }
            NodeKind::RawHtml(_) => (),
            _ => append_plain(&node.children, text),
        }
    }
}

fn collect_headings(
    nodes: &[Node],
    headings: &mut Vec<Heading>,
    anchors: &mut HashSet<String>,
    suffixes: &mut HashMap<String, usize>,
) {
    for node in nodes {
        if let NodeKind::Heading(depth) = node.kind {
            let title = plain(&node.children);
            let stem: String = title
                .trim()
                .chars()
                .flat_map(char::to_lowercase)
                .filter_map(|c| {
                    if c.is_whitespace() {
                        Some('-')
                    } else if c.is_alphanumeric() || c == '-' || c == '_' {
                        Some(c)
                    } else {
                        None
                    }
                })
                .collect();
            let mut anchor = stem.clone();
            if !anchors.insert(anchor.clone()) {
                let duplicate = suffixes.entry(stem.clone()).or_insert(1);
                loop {
                    anchor = format!("{stem}-{duplicate}");
                    *duplicate += 1;
                    if anchors.insert(anchor.clone()) {
                        break;
                    }
                }
            }
            headings.push(Heading {
                depth,
                title,
                anchor,
                source: node.source.clone(),
            });
        }
        collect_headings(&node.children, headings, anchors, suffixes);
    }
}
