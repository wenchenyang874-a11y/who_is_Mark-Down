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
