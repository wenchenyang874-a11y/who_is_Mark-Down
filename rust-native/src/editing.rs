use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Selection {
    pub anchor: usize,
    pub caret: usize,
}

impl Selection {
    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    pub fn with_range(self, range: Range<usize>) -> Self {
        if self.anchor <= self.caret {
            Self {
                anchor: range.start,
                caret: range.end,
            }
        } else {
            Self {
                anchor: range.end,
                caret: range.start,
            }
        }
    }
}

pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
    pub selection: Selection,
}

#[derive(Clone, Copy)]
pub enum Format {
    Bold,
    Italic,
    Strike,
    Code,
    Heading(usize),
}

impl Format {
    pub fn key(self) -> &'static str {
        match self {
            Self::Bold => "bold",
            Self::Italic => "italic",
            Self::Strike => "strikethrough",
            Self::Code => "inline_code",
            Self::Heading(_) => "heading",
        }
    }
}

pub fn format(source: &str, selection: Selection, format: Format) -> Option<Edit> {
    if let Format::Heading(level) = format {
        return heading(source, selection, level);
    }
    let mut range = selection.range();
    let selected = source.get(range.clone())?;
    if !matches!(format, Format::Code) && !selected.trim().is_empty() {
        range.start += selected.len() - selected.trim_start().len();
        range.end -= selected.len() - selected.trim_end().len();
    }
    let selected = &source[range.clone()];
    let left = &source[..range.start];
    let right = &source[range.end..];
    let (marker, count, fallback) = match format {
        Format::Bold => (b'*', 2, "粗体文本"),
        Format::Italic => (b'*', 1, "斜体文本"),
        Format::Strike => (b'~', 2, "删除线文本"),
        Format::Code => (b'`', 1, "代码"),
        Format::Heading(_) => unreachable!(),
    };
    let run_from = |text: &str| text.bytes().take_while(|byte| *byte == marker).count();
    let run_to = |text: &str| {
        text.bytes()
            .rev()
            .take_while(|byte| *byte == marker)
            .count()
    };
    let unwrap_count = |leading: usize, trailing: usize| {
        if marker == b'`' {
            (leading > 0 && leading == trailing).then_some(leading)
        } else {
            let valid = |run| run == count || marker == b'*' && run == 3;
            (valid(leading) && valid(trailing)).then_some(count)
        }
    };
    if !selected.is_empty() {
        if let Some(remove) = unwrap_count(run_from(selected), run_to(selected))
            && selected.len() > remove * 2
        {
            let text = &selected[remove..selected.len() - remove];
            let text = if marker == b'`' {
                unpad_code(text)
            } else {
                text
            };
            return Some(Edit {
                range: range.clone(),
                text: text.into(),
                selection: selection.with_range(range.start..range.start + text.len()),
            });
        }
        let padded_code = marker == b'`' && left.ends_with(' ') && right.starts_with(' ');
        let padding = usize::from(padded_code);
        if let Some(remove) = unwrap_count(
            run_to(&left[..left.len() - padding]),
            run_from(&right[padding..]),
        ) {
            let start = range.start - remove - padding;
            return Some(Edit {
                range: start..range.end + remove + padding,
                text: selected.into(),
                selection: selection.with_range(start..start + selected.len()),
            });
        }
    }
    let content = if selected.is_empty() {
        fallback
    } else {
        selected
    };
    let delimiter = char::from(marker).to_string().repeat(if marker == b'`' {
        content.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1
    } else {
        count
    });
    let pad = if marker == b'`'
        && (content.starts_with('`')
            || content.ends_with('`')
            || content.starts_with(' ')
                && content.ends_with(' ')
                && !content.bytes().all(|b| b == b' '))
    {
        " "
    } else {
        ""
    };
    let start = range.start + delimiter.len() + pad.len();
    Some(Edit {
        range,
        text: format!("{delimiter}{pad}{content}{pad}{delimiter}"),
        selection: selection.with_range(start..start + content.len()),
    })
}

fn unpad_code(text: &str) -> &str {
    if text.starts_with(' ') && text.ends_with(' ') && !text.bytes().all(|b| b == b' ') {
        &text[1..text.len() - 1]
    } else {
        text
    }
}

fn heading(source: &str, selection: Selection, level: usize) -> Option<Edit> {
    if !(1..=6).contains(&level) {
        return None;
    }
    let selection_range = selection.range();
    let start = source[..selection_range.start]
        .rfind(['\r', '\n'])
        .map_or(0, |index| index + 1);
    let last_line = if selection_range.end > start
        && source
            .as_bytes()
            .get(selection_range.end - 1)
            .is_some_and(|byte| matches!(byte, b'\r' | b'\n'))
    {
        selection_range.end
    } else {
        selection_range.end
            + source[selection_range.end..]
                .find(['\r', '\n'])
                .unwrap_or(source.len() - selection_range.end)
    };
    let target = &source[start..last_line];
    let prefix = format!("{} ", "#".repeat(level));
    let mut replacement = String::new();
    let mut caret = selection.caret;
    let mut position = start;
    for line in target.split_inclusive(['\r', '\n']) {
        if !line.trim().is_empty() {
            let count = line.bytes().take_while(|&byte| byte == b'#').count();
            let remove = if (1..=6).contains(&count) && line.as_bytes().get(count) == Some(&b' ') {
                count + 1
            } else {
                0
            };
            if selection_range.is_empty()
                && selection.caret >= position
                && selection.caret <= position + line.len()
            {
                caret = position + prefix.len() + selection.caret.saturating_sub(position + remove);
            }
            replacement.push_str(&prefix);
            replacement.push_str(&line[remove..]);
        } else {
            replacement.push_str(line);
        }
        position += line.len();
    }
    if selection_range.is_empty() && target.trim().is_empty() {
        replacement.insert_str(0, &prefix);
        caret += prefix.len();
    }
    let updated = if selection_range.is_empty() {
        Selection {
            anchor: caret,
            caret,
        }
    } else {
        selection.with_range(start..start + replacement.len())
    };
    Some(Edit {
        range: start..last_line,
        text: replacement,
        selection: updated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(document: &str, range: Selection, action: Format) -> (String, Selection) {
        let edit = format(document, range, action).unwrap();
        let mut document = document.to_owned();
        document.replace_range(edit.range, &edit.text);
        (document, edit.selection)
    }

    #[test]
    fn toggle_around_unicode_with_reversed_selection_and_outer_spaces() {
        let source = "  中文🙂  ";
        let (bold, selected) = apply(
            source,
            Selection {
                anchor: source.len(),
                caret: 0,
            },
            Format::Bold,
        );
        assert_eq!(bold, "  **中文🙂**  ");
        assert!(selected.anchor > selected.caret);
        let (plain, _) = apply(&bold, selected, Format::Bold);
        assert_eq!(plain, source);
        let (bold_only, _) = apply(
            "***文字***",
            Selection {
                anchor: 3,
                caret: 9,
            },
            Format::Italic,
        );
        assert_eq!(bold_only, "**文字**");
    }

    #[test]
    fn code_delimiters_and_headings_preserve_source_content() {
        let source = "`中文";
        let (code, selected) = apply(
            source,
            Selection {
                anchor: 0,
                caret: source.len(),
            },
            Format::Code,
        );
        assert_eq!(code, "`` `中文 ``");
        assert_eq!(apply(&code, selected, Format::Code).0, source);
        let (heading, _) = apply(
            "# 前\r\n后\r\n末",
            Selection {
                anchor: 0,
                caret: "# 前\r\n后\r\n".len(),
            },
            Format::Heading(2),
        );
        assert_eq!(heading, "## 前\r\n## 后\r\n末");
    }
}
