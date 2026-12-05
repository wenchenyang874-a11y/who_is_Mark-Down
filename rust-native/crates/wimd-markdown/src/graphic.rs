use std::{ops::Range, sync::Arc};

/// A rendering request. The application resolves resources and chooses a backend.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Graphic {
    Image(Arc<str>),
    Math { source: Arc<str>, display: bool },
    Mermaid(Arc<str>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InlineGraphic {
    pub display: Range<usize>,
    pub graphic: Graphic,
}
