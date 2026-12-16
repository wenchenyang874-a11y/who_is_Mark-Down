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
    Quote,
    Unordered,
    Ordered,
    Task,
    Link,
    Block,
    Rule,
    Table(usize, usize),
}

impl Format {
    pub fn key(self) -> &'static str {
        match self {
            Self::Bold => "bold",
            Self::Italic => "italic",
            Self::Strike => "strikethrough",
            Self::Code => "inline_code",
            Self::Heading(_) => "heading",
            Self::Quote => "quote",
            Self::Unordered => "unordered_list",
            Self::Ordered => "ordered_list",
            Self::Task => "task",
            Self::Link => "link",
            Self::Block => "code_block",
            Self::Rule => "separator",
            Self::Table(..) => "table",
        }
    }
}

// Scintilla positions are UTF-8 bytes. Only split after the marker, and
// remove an empty item's prefix in place so a second Enter adds no blank row.
pub fn list_enter(
    line: &str,
    offset: usize,
    eol: &str,
    context: impl FnOnce(usize) -> bool,
) -> Option<Edit> {
    let body = line.trim_start_matches([' ', '\t']);
    let indent = line.len() - body.len();
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let delimiter = *body.as_bytes().get(digits)?;
    match (digits, delimiter) {
        (0, b'-' | b'+' | b'*') | (1..=9, b'.' | b')') => {}
        _ => return None,
    }
    let rest = &body[digits + 1..];
    let content = rest.trim_start_matches([' ', '\t']);
    let mut prefix = line.len() - content.len();
    if prefix == indent + digits + 1 || offset < prefix || !line.is_char_boundary(offset) {
        return None;
    }
    let task = matches!(
        content.as_bytes(),
        [b'[', b' ' | b'x' | b'X', b']', b' ' | b'\t', ..]
    );
    if task {
        prefix += 4;
    }
    if offset < prefix || !context(indent) {
        return None;
    }
    let (range, text) = if line[prefix..].trim().is_empty() {
        (0..line.len(), String::new())
    } else {
        let mut next = format!("{eol}{}", &line[..indent]);
        if digits > 0 {
            let n = body[..digits].parse::<u32>().ok()? + 1;
            if n > 999_999_999 {
                return None;
            }
            let width = if body.starts_with('0') { digits } else { 0 };
            next.push_str(&format!("{n:0width$}"));
        }
        next.push(delimiter as char);
        next.push(' ');
        if task {
            next.push_str("[ ] ");
        }
        (offset..offset, next)
    };
    let caret = range.start + text.len();
    Some(Edit {
        range,
        text,
        selection: Selection {
            anchor: caret,
            caret,
        },
    })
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
        _ => return template(source, selection, format),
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

fn template(source: &str, sel: Selection, format: Format) -> Option<Edit> {
    let range = sel.range();
    let (before, after) = (&source[..range.start], &source[range.end..]);
    let nl = match source.find(['\r', '\n']).map(|i| &source[i..]) {
        Some(s) if s.starts_with("\r\n") => "\r\n",
        Some(s) if s.starts_with('\r') => "\r",
        _ => "\n",
    };
    let collapsed = |range, text, pos| {
        Some(Edit {
            range,
            text,
            selection: Selection {
                anchor: pos,
                caret: pos,
            },
        })
    };
    match format {
        Format::Link | Format::Block => {
            let selected = &source[range.clone()];
            let (prefix, suffix, placeholder) = if matches!(format, Format::Link) {
                ("[".to_string(), "](https://)".to_string(), "链接文字")
            } else {
                let width = selected
                    .split(|c| c != '`')
                    .map(str::len)
                    .max()
                    .unwrap_or(0);
                let fence = "`".repeat(3.max(width + 1));
                (format!("{fence}{nl}"), format!("{nl}{fence}"), "代码")
            };
            let content = if selected.is_empty() {
                placeholder
            } else {
                selected
            };
            let start = range.start + prefix.len();
            Some(Edit {
                range,
                text: format!("{prefix}{content}{suffix}"),
                selection: sel.with_range(start..start + content.len()),
            })
        }
        Format::Quote | Format::Task | Format::Unordered | Format::Ordered => {
            let marker = match format {
                Format::Quote => "> ",
                Format::Task => "- [ ] ",
                Format::Ordered => "1. ",
                _ => "- ",
            };
            let start = before.rfind(['\r', '\n']).map_or(0, |i| i + 1);
            let mut end = range.end;
            // A selection ending at column zero excludes the following line.
            if !range.is_empty() && source[..end].ends_with(['\r', '\n']) {
                end -= if source[..end].ends_with("\r\n") {
                    2
                } else {
                    1
                };
            } else {
                end += after.find(['\r', '\n']).unwrap_or(after.len());
            }
            let mut text = marker.to_owned();
            let input = source.get(start..end)?;
            for (i, ch) in input.char_indices() {
                text.push(ch);
                if ch == '\n' || (ch == '\r' && !input[i + 1..].starts_with('\n')) {
                    text.push_str(marker);
                }
            }
            let pos = if range.is_empty() {
                range.start + marker.len()
            } else {
                start + text.len()
            };
            collapsed(start..end, text, pos)
        }
        Format::Table(rows, cols) if (2..=20).contains(&rows) && (1..=12).contains(&cols) => {
            let mut text = String::new();
            if !before.is_empty() && !before.ends_with(['\r', '\n']) {
                text.push_str(nl);
            }
            for row in 0..=rows {
                if row > 0 {
                    text.push_str(nl);
                }
                text.push('|');
                for col in 1..=cols {
                    match row {
                        0 => text.push_str(&format!(" 列 {col} |")),
                        1 => text.push_str(" --- |"),
                        _ => text.push_str(" 内容 |"),
                    }
                }
            }
            let skip = if after.starts_with("\r\n") {
                2
            } else if after.starts_with(['\r', '\n']) {
                1
            } else {
                text.push_str(nl);
                0
            };
            let pos = range.start + text.len() + skip;
            collapsed(range, text, pos)
        }
        Format::Rule => {
            let mut text = String::new();
            if !before.is_empty() {
                let count = before.trim_end_matches(['\r', '\n']).len();
                let n = before[count..].replace("\r\n", "\n").len();
                text.push_str(&nl.repeat(2usize.saturating_sub(n)));
            }
            text.push_str("---");
            let n = after[..after.len() - after.trim_start_matches(['\r', '\n']).len()]
                .replace("\r\n", "\n")
                .len();
            text.push_str(&nl.repeat(2usize.saturating_sub(n)));
            let pos = range.start + text.len();
            collapsed(range, text, pos)
        }
        _ => None,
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

    #[test]
    fn enter_continues_only_markdown_items() {
        for (source, expected) in [
            ("9. 中文", Some("\r\n10. ")),
            ("09) 中文", Some("\r\n10) ")),
            ("- 父\n    * 子", Some("\r\n    * ")),
            ("+ 条目", Some("\r\n+ ")),
            ("- [x] 任务", Some("\r\n- [ ] ")),
            ("1. 甲\n2. ", Some("")),
            ("- ", Some("")),
            ("- - -", None),
            ("    - code", None),
            ("~~~md\n1. code", None),
            ("普通文本", None),
        ] {
            let line = source.rsplit('\n').next().unwrap();
            let edit = list_enter(line, line.len(), "\r\n", |indent| {
                wimd_markdown::starts_list_item(source, source.len() - line.len() + indent)
            });
            assert_eq!(edit.as_ref().map(|e| e.text.as_str()), expected, "{source}");
            if let Some(edit) = edit {
                assert_eq!(edit.selection.caret, edit.range.start + edit.text.len());
                if edit.text.is_empty() {
                    assert_eq!(edit.range, 0..line.len());
                }
            }
        }
    }

    fn apply(document: &str, range: Selection, action: Format) -> (String, Selection) {
        let edit = format(document, range, action).unwrap();
        let mut document = document.to_owned();
        document.replace_range(edit.range, &edit.text);
        (document, edit.selection)
    }

    #[test]
    fn line_actions_exclude_the_next_line_and_keep_endings() {
        let text = "甲\r\n乙\r\n丙";
        for (action, prefix) in [
            (Format::Quote, "> "),
            (Format::Unordered, "- "),
            (Format::Ordered, "1. "),
            (Format::Task, "- [ ] "),
        ] {
            let (edited, sel) = apply(
                text,
                Selection {
                    anchor: 10,
                    caret: 0,
                },
                action,
            );
            assert_eq!(edited, format!("{prefix}甲\r\n{prefix}乙\r\n丙"));
            assert_eq!(sel.caret, 8 + prefix.len() * 2);
            assert_eq!(sel.anchor, sel.caret);
            let (edited, sel) = apply(
                text,
                Selection {
                    anchor: 5,
                    caret: 5,
                },
                action,
            );
            assert_eq!(edited, format!("甲\r\n{prefix}乙\r\n丙"));
            assert_eq!(sel.caret, 5 + prefix.len());
        }
    }
    #[test]
    fn templates_select_content_and_leave_a_writable_line() {
        let (link, sel) = apply("", Selection::default(), Format::Link);
        assert_eq!(&link[sel.range()], "链接文字");
        let (table, sel) = apply(
            "甲\r\n乙",
            Selection {
                anchor: 3,
                caret: 3,
            },
            Format::Table(2, 1),
        );
        assert_eq!(table, "甲\r\n| 列 1 |\r\n| --- |\r\n| 内容 |\r\n乙");
        assert_eq!(&table[sel.caret..], "乙");
        let (rule, sel) = apply(
            "甲乙",
            Selection {
                anchor: 3,
                caret: 3,
            },
            Format::Rule,
        );
        assert_eq!(rule, "甲\n\n---\n\n乙");
        assert_eq!(&rule[sel.caret..], "乙");
        assert!(format("", Selection::default(), Format::Table(21, 12)).is_none());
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
