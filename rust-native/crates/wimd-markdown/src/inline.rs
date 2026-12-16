use std::ops::Range;

use crate::parse::{InlineKind, Node, NodeKind, SourceSpan, plain};
use crate::{Graphic, InlineGraphic};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InlineStyle {
    pub strong: bool,
    pub emphasis: bool,
    pub strikethrough: bool,
    pub monospace: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextRun {
    /// UTF-8 byte range in `RichText::text`.
    pub display: Range<usize>,
    /// Original Markdown token, including escapes or weaker transformations.
    pub source: SourceSpan,
    pub style: InlineStyle,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkRun {
    pub display: Range<usize>,
    pub source: SourceSpan,
    pub destination: String,
}

/// Text for one layout item. Glyphs, hit testing and link activation belong to
/// the host. Generated prefixes (such as list bullets) have no source run.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RichText {
    pub ordered_digits: u32,
    pub text: String,
    pub runs: Vec<TextRun>,
    pub links: Vec<LinkRun>,
    pub graphics: Vec<InlineGraphic>,
}

impl RichText {
    pub(crate) fn new(nodes: &[Node], prefix: String) -> Self {
        let mut value = Self {
            ordered_digits: prefix.bytes().take_while(u8::is_ascii_digit).count() as u32,
            text: prefix,
            ..Self::default()
        };
        value.append(nodes, InlineStyle::default(), false);
        value
    }

    fn append(&mut self, nodes: &[Node], style: InlineStyle, in_link: bool) {
        for node in nodes {
            match &node.kind {
                NodeKind::Inline(kind) => match kind {
                    InlineKind::Strong => self.append(
                        &node.children,
                        InlineStyle {
                            strong: true,
                            ..style
                        },
                        in_link,
                    ),
                    InlineKind::Emphasis => self.append(
                        &node.children,
                        InlineStyle {
                            emphasis: true,
                            ..style
                        },
                        in_link,
                    ),
                    InlineKind::Strikethrough => self.append(
                        &node.children,
                        InlineStyle {
                            strikethrough: true,
                            ..style
                        },
                        in_link,
                    ),
                    InlineKind::Monospace => self.append(
                        &node.children,
                        InlineStyle {
                            monospace: true,
                            ..style
                        },
                        in_link,
                    ),
                    InlineKind::Link(destination) if !in_link => {
                        let start = self.text.len();
                        self.append(&node.children, style, true);
                        if start < self.text.len() {
                            self.links.push(LinkRun {
                                display: start..self.text.len(),
                                source: node.source.clone(),
                                destination: destination.clone(),
                            });
                        }
                    }
                    InlineKind::Image(destination) => {
                        let alt = plain(&node.children);
                        let fallback = if alt.is_empty() { "图片" } else { &alt };
                        self.push_graphic(
                            fallback,
                            &node.source,
                            style,
                            Graphic::Image(destination.as_str().into()),
                        );
                    }
                    InlineKind::Math { display, source } => {
                        let delimiter = if *display { "$$" } else { "$" };
                        self.push_graphic(
                            &format!("{delimiter}{source}{delimiter}"),
                            &node.source,
                            style,
                            Graphic::Math {
                                source: source.as_str().into(),
                                display: *display,
                            },
                        );
                    }
                    InlineKind::Footnote(label) => {
                        let start = self.text.len();
                        self.push(&format!("[{label}]"), &node.source, style);
                        if !in_link {
                            self.links.push(LinkRun {
                                display: start..self.text.len(),
                                source: node.source.clone(),
                                destination: format!("#fn:{label}"),
                            });
                        }
                    }
                    InlineKind::Code(value) => self.push(
                        value,
                        &node.source,
                        InlineStyle {
                            monospace: true,
                            ..style
                        },
                    ),
                    _ => {
                        if let Some(value) = kind.plain_text() {
                            self.push(value, &node.source, style);
                        } else {
                            self.append(&node.children, style, in_link);
                        }
                    }
                },
                NodeKind::RawHtml(_) => (),
                _ => self.append(&node.children, style, in_link),
            }
        }
    }

    fn push_graphic(
        &mut self,
        fallback: &str,
        source: &SourceSpan,
        style: InlineStyle,
        graphic: Graphic,
    ) {
        let start = self.text.len();
        self.push(fallback, source, style);
        self.graphics.push(InlineGraphic {
            display: start..self.text.len(),
            graphic,
        });
    }

    fn push(&mut self, text: &str, source: &SourceSpan, style: InlineStyle) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        self.runs.push(TextRun {
            display: start..self.text.len(),
            source: source.clone(),
            style,
        });
    }
}
