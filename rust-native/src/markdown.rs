use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy)]
pub enum BlockStyle {
    Heading(HeadingLevel),
    Code,
    Body,
}

pub struct Block {
    pub style: BlockStyle,
    pub text: String,
}

/// Converts Markdown events into text blocks with no Windows or HTML dependency.
/// The probe renders only the block styles it needs for first-screen measurement.
pub fn blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut buffer = String::new();
    let mut style = BlockStyle::Body;
    for event in Parser::new_ext(
        text,
        Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH,
    ) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => style = BlockStyle::Heading(level),
            Event::Start(Tag::CodeBlock(_)) => style = BlockStyle::Code,
            Event::Start(Tag::Item) => buffer.push_str("• "),
            Event::Text(value) | Event::Code(value) => buffer.push_str(&value),
            Event::SoftBreak => buffer.push(' '),
            Event::HardBreak => buffer.push('\n'),
            Event::TaskListMarker(checked) => {
                buffer.push_str(if checked { "[✓] " } else { "[ ] " })
            }
            Event::Rule => {
                push(&mut blocks, &mut buffer, &mut style);
                buffer.push_str("────────");
                push(&mut blocks, &mut buffer, &mut style);
            }
            Event::End(
                TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::Paragraph | TagEnd::Item,
            ) => {
                push(&mut blocks, &mut buffer, &mut style);
            }
            _ => {}
        }
    }
    push(&mut blocks, &mut buffer, &mut style);
    blocks
}

fn push(blocks: &mut Vec<Block>, text: &mut String, style: &mut BlockStyle) {
    if !text.trim().is_empty() {
        blocks.push(Block {
            style: *style,
            text: std::mem::take(text),
        });
    }
    *style = BlockStyle::Body;
}
