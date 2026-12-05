use std::{
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

use regex::RegexBuilder;

use crate::editing::{Edit, Selection};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Action {
    #[default]
    Count,
    Next,
    Previous,
    Replace,
    ReplaceAll,
}

impl Action {
    pub fn key(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Next => "next",
            Self::Previous => "previous",
            Self::Replace => "replace",
            Self::ReplaceAll => "replace_all",
        }
    }
}

pub struct Request {
    pub document: String,
    pub selection: Selection,
    pub query: String,
    pub replacement: String,
    pub match_case: bool,
    pub action: Action,
}

pub struct Located {
    pub ordinal: usize,
    pub range: Range<usize>,
}

#[derive(Default)]
pub struct Outcome {
    pub total: usize,
    pub located: Option<Located>,
    pub replaced: usize,
    pub edit: Option<Edit>,
}

pub fn run(request: Request, cancelled: &AtomicBool) -> Result<Outcome, &'static str> {
    if cancelled.load(Ordering::Relaxed) {
        return Err("cancelled");
    }
    if request.query.is_empty() {
        return Ok(Outcome::default());
    }
    let matcher = RegexBuilder::new(&regex::escape(&request.query))
        .case_insensitive(!request.match_case)
        .build()
        .map_err(|_| "query")?;
    let cursor = request.selection.range();
    let mut count = 0usize;
    let mut first = None;
    let mut last = None;
    let mut candidate = None;
    let mut replace_all = Replacement::new(request.selection);
    for matched in matcher.find_iter(&request.document) {
        if count.is_multiple_of(1024) && cancelled.load(Ordering::Relaxed) {
            return Err("cancelled");
        }
        count += 1;
        let range = matched.range();
        match request.action {
            Action::Count => continue,
            Action::Previous => {
                if range.end <= cursor.start {
                    candidate = Some((count, range.clone()));
                }
                last = Some((count, range));
            }
            Action::Next | Action::Replace => {
                let replace_selected = request.action == Action::Replace && range == cursor;
                if candidate.is_none() && (range.start >= cursor.end || replace_selected) {
                    candidate = Some((count, range.clone()));
                }
                first.get_or_insert((count, range));
            }
            Action::ReplaceAll => {
                replace_all.add(&request.document, range, &request.replacement)?;
            }
        }
    }
    let mut result = Outcome {
        total: count,
        ..Outcome::default()
    };
    if request.action == Action::ReplaceAll {
        result.replaced = replace_all.changed;
        result.edit = replace_all.finish();
    } else if let Some((ordinal, range)) = candidate.or(first).or(last) {
        if request.action == Action::Replace
            && request.document[range.clone()] != request.replacement
        {
            let end = range.start + request.replacement.len();
            result.edit = Some(Edit {
                range,
                text: request.replacement,
                selection: Selection {
                    anchor: end,
                    caret: end,
                },
            });
            result.replaced = 1;
        } else {
            result.located = Some(Located { ordinal, range });
        }
    }
    Ok(result)
}

/// Assemble one contiguous edit, without allocating one range per occurrence.
struct Replacement {
    range: Option<Range<usize>>,
    buffer: String,
    original: Selection,
    mapped: Selection,
    changed: usize,
}

impl Replacement {
    fn new(selection: Selection) -> Self {
        Self {
            range: None,
            buffer: String::new(),
            original: selection,
            mapped: selection,
            changed: 0,
        }
    }

    fn add(
        &mut self,
        source: &str,
        hit: Range<usize>,
        replacement: &str,
    ) -> Result<(), &'static str> {
        if source[hit.clone()] == *replacement {
            return Ok(());
        }
        let range = self.range.get_or_insert(hit.start..hit.start);
        let gap = &source[range.end..hit.start];
        let added = gap.len().checked_add(replacement.len()).ok_or("size")?;
        // Keep the temporary edit and Scintilla's undo snapshot within a bounded budget.
        const MAX_EDIT_BYTES: usize = 64 * 1024 * 1024;
        if self.buffer.len().saturating_add(added) > MAX_EDIT_BYTES {
            return Err("size");
        }
        self.buffer.try_reserve(added).map_err(|_| "size")?;
        self.buffer.push_str(gap);
        let start = range.start + self.buffer.len();
        let update = |input, mapped: &mut usize| {
            if hit.contains(&input) {
                *mapped = start
                    + replacement.floor_char_boundary((input - hit.start).min(replacement.len()));
            } else if input >= hit.end {
                *mapped = *mapped - hit.len() + replacement.len();
            }
        };
        update(self.original.anchor, &mut self.mapped.anchor);
        update(self.original.caret, &mut self.mapped.caret);
        self.buffer.push_str(replacement);
        range.end = hit.end;
        self.changed += 1;
        Ok(())
    }

    fn finish(self) -> Option<Edit> {
        Some(Edit {
            range: self.range?,
            text: self.buffer,
            selection: self.mapped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(document: &str, query: &str, action: Action) -> Request {
        Request {
            document: document.into(),
            query: query.into(),
            action,
            selection: Selection::default(),
            replacement: String::new(),
            match_case: false,
        }
    }

    #[test]
    fn literal_unicode_navigation_wraps_with_byte_ranges() {
        let mut find = request("甲[x]🙂乙[X]", "[x]", Action::Next);
        let end = find.document.len();
        find.selection = Selection {
            anchor: end - 3,
            caret: end,
        };
        let first = run(find, &AtomicBool::new(false)).unwrap();
        assert_eq!(first.total, 2);
        assert_eq!(first.located.unwrap().range, 3..6);
        let last = run(
            request("甲[x]🙂乙[X]", "[x]", Action::Previous),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(last.located.unwrap().range, end - 3..end);
    }

    #[test]
    fn replace_all_keeps_literal_replacement_and_maps_selection() {
        let mut find = request("甲 K K 中 [K] 尾", "K", Action::ReplaceAll);
        find.replacement = "$1🙂".into();
        find.selection = Selection {
            anchor: find.document.len(),
            caret: 0,
        };
        let original = find.document.clone();
        let result = run(find, &AtomicBool::new(false)).unwrap();
        assert_eq!(result.replaced, 3);
        let edit = result.edit.unwrap();
        let mut document = original;
        document.replace_range(edit.range, &edit.text);
        assert_eq!(document, "甲 $1🙂 $1🙂 中 [$1🙂] 尾");
        assert_eq!(
            edit.selection,
            Selection {
                anchor: document.len(),
                caret: 0
            }
        );
    }
}
