//! Converts the supported static HTML elements into the same model as Markdown.

use std::{borrow::Cow, cell::RefCell};

use html5ever::{
    tendril::StrTendril,
    tokenizer::{
        BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, states::RawKind,
    },
};

use crate::{InlineKind, Node, NodeKind, RowAlignment, SourceSpan};

pub(crate) fn expand(nodes: &[Node]) -> Cow<'_, [Node]> {
    if !contains_html(nodes) {
        return Cow::Borrowed(nodes);
    }
    let mut builder = Builder::default();
    expand_nodes(nodes, &mut builder);
    while !builder.stack.is_empty() {
        builder.close();
    }
    Cow::Owned(builder.nodes)
}

fn expand_nodes(nodes: &[Node], builder: &mut Builder) {
    for node in nodes {
        match &node.kind {
            NodeKind::HtmlBlock => expand_nodes(&node.children, builder),
            NodeKind::RawHtml(raw) => {
                let input = BufferQueue::default();
                input.push_back(StrTendril::from(raw.as_str()));
                let tokens = Tokenizer::new(
                    Sink {
                        builder: RefCell::new(builder),
                        source: &node.source,
                    },
                    Default::default(),
                );
                let _ = tokens.feed(&input);
                tokens.end();
            }
            _ if builder.ignored.is_none() => {
                let mut node = node.clone();
                if let Cow::Owned(children) = expand(&node.children) {
                    node.children = children;
                }
                builder.push(node);
            }
            _ => (),
        }
    }
}

fn contains_html(nodes: &[Node]) -> bool {
    nodes
        .iter()
        .any(|node| matches!(node.kind, NodeKind::RawHtml(_)) || contains_html(&node.children))
}

#[derive(Default)]
struct Builder {
    stack: Vec<(String, Node)>,
    nodes: Vec<Node>,
    ignored: Option<String>,
}

impl Builder {
    fn push(&mut self, node: Node) {
        if let Some((_, parent)) = self.stack.last_mut() {
            parent.children.push(node);
        } else {
            self.nodes.push(node);
        }
    }

    fn close(&mut self) {
        if let Some((_, mut node)) = self.stack.pop() {
            match &mut node.kind {
                NodeKind::Table(align) => {
                    let mut rows = Vec::new();
                    table_rows(node.children, &mut rows);
                    let columns = rows
                        .iter()
                        .map(|row| row.children.len())
                        .max()
                        .unwrap_or_default();
                    if columns == 0 {
                        return;
                    }
                    align.resize(columns, RowAlignment::Left);
                    for row in &mut rows {
                        row.children.resize_with(columns, || Node {
                            kind: NodeKind::TableCell,
                            source: row.source.clone(),
                            children: Vec::new(),
                        });
                    }
                    node.children = rows;
                }
                NodeKind::TableRow => {
                    node.children.retain(|child| {
                        matches!(child.kind, NodeKind::TableCell | NodeKind::HtmlHeaderCell)
                    });
                    if node
                        .children
                        .iter()
                        .any(|cell| matches!(cell.kind, NodeKind::HtmlHeaderCell))
                    {
                        node.kind = NodeKind::TableHead;
                    }
                }
                NodeKind::Details { .. } | NodeKind::Group | NodeKind::Paragraph => {
                    if let Some(last) = node.children.last() {
                        node.source.end_line = node.source.end_line.max(last.source.end_line);
                        node.source.bytes.end = node.source.bytes.end.max(last.source.bytes.end);
                    }
                }
                _ => (),
            }
            self.push(node);
        }
    }
}

fn table_rows(nodes: Vec<Node>, rows: &mut Vec<Node>) {
    for node in nodes {
        match node.kind {
            NodeKind::TableRow | NodeKind::TableHead if !node.children.is_empty() => {
                rows.push(node)
            }
            NodeKind::Group => table_rows(node.children, rows),
            _ => (),
        }
    }
}

struct Sink<'a> {
    builder: RefCell<&'a mut Builder>,
    source: &'a SourceSpan,
}

impl TokenSink for Sink<'_> {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut builder = self.builder.borrow_mut();
        if let Some(ignored) = &builder.ignored {
            if matches!(&token, Token::TagToken(tag) if tag.kind == TagKind::EndTag && &*tag.name == ignored)
            {
                builder.ignored = None;
            }
            return TokenSinkResult::Continue;
        }
        match token {
            Token::TagToken(tag) if tag.kind == TagKind::EndTag => {
                if let Some(index) = builder
                    .stack
                    .iter()
                    .rposition(|(name, _)| name == &*tag.name)
                {
                    while builder.stack.len() > index {
                        builder.close();
                    }
                }
            }
            Token::TagToken(tag) => {
                let name: &str = &tag.name;
                if matches!(
                    name,
                    "script" | "style" | "iframe" | "xmp" | "textarea" | "title"
                ) {
                    // Raw text is inert, even when it contains tag-like strings.
                    builder.ignored = Some(name.into());
                    return TokenSinkResult::RawData(RawKind::Rawtext);
                }
                if let Some(kind) = kind_for(&tag) {
                    let mut node = Node {
                        kind,
                        source: self.source.clone(),
                        children: Vec::new(),
                    };
                    if name == "img" {
                        if let Some(alt) = attribute(&tag, "alt") {
                            node.children.push(Node {
                                kind: NodeKind::Inline(InlineKind::Text(alt.into())),
                                source: self.source.clone(),
                                children: Vec::new(),
                            });
                        }
                        builder.push(node);
                    } else if !tag.self_closing && !matches!(name, "br" | "hr") {
                        builder.stack.push((name.into(), node));
                    } else {
                        builder.push(node);
                    }
                }
            }
            Token::CharacterTokens(text) if !text.is_empty() => {
                let value = text.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
                let mut value = if text.starts_with(char::is_whitespace) {
                    format!(" {value}")
                } else {
                    value
                };
                if text.ends_with(char::is_whitespace) && !value.ends_with(' ') {
                    value.push(' ');
                }
                builder.push(Node {
                    kind: NodeKind::Inline(InlineKind::Text(value)),
                    source: self.source.clone(),
                    children: Vec::new(),
                });
            }
            _ => (),
        }
        TokenSinkResult::Continue
    }
}

fn attribute<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|attr| &*attr.name.local == name)
        .map(|attr| attr.value.as_ref())
}

fn kind_for(tag: &Tag) -> Option<NodeKind> {
    Some(match &*tag.name {
        "details" => NodeKind::Details {
            open: attribute(tag, "open").is_some(),
        },
        "summary" => NodeKind::Summary,
        "table" => NodeKind::Table(Vec::new()),
        "tr" => NodeKind::TableRow,
        "td" => NodeKind::TableCell,
        "th" => NodeKind::HtmlHeaderCell,
        "thead" | "tbody" | "tfoot" | "div" => NodeKind::Group,
        "p" => NodeKind::Paragraph,
        "hr" => NodeKind::Rule,
        "br" => NodeKind::Inline(InlineKind::Break { hard: true }),
        "strong" | "b" => NodeKind::Inline(InlineKind::Strong),
        "em" | "i" => NodeKind::Inline(InlineKind::Emphasis),
        "s" | "del" => NodeKind::Inline(InlineKind::Strikethrough),
        "code" | "kbd" => NodeKind::Inline(InlineKind::Monospace),
        "a" => NodeKind::Inline(InlineKind::Link(attribute(tag, "href")?.into())),
        "img" => NodeKind::Inline(InlineKind::Image(attribute(tag, "src")?.into())),
        _ => return None,
    })
}
