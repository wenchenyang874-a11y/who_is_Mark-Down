//! Markdown model and layout input for native WIMD consumers.
//!
//! Parsing, source mapping and presentation structure are independent of
//! windows, files, networking and concrete drawing or font APIs.

mod graphic;
mod highlight;
mod html;
mod inline;
mod layout;
mod parse;

pub use graphic::{Graphic, InlineGraphic};
pub use highlight::Highlight;
pub use inline::{InlineStyle, LinkRun, RichText, TextRun};
pub use layout::{Block, BlockContent, BlockStyle, Layout, ViewportFlow, task_replacement};
pub use parse::{
    Document, Heading, InlineKind, Node, NodeKind, ParseOptions, RowAlignment, SourceSpan,
};

// Check block context with the same CommonMark parser as preview. A lexical
// marker alone would turn code samples and thematic breaks into list items.
pub fn starts_list_item(source: &str, marker: usize) -> bool {
    use pulldown_cmark::{Event, Parser, Tag};
    Parser::new(source).into_offset_iter().any(|(event, span)| {
        matches!(event, Event::Start(Tag::Item))
            && span.contains(&marker)
            && source
                .get(span.start..marker)
                .is_some_and(|s| s.trim_matches([' ', '\t']).is_empty())
    })
}
