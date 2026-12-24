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

// A partial cache would break F3 wraparound. Above 1 MiB of hit metadata,
// use the streaming locator and keep the exact total instead.
const HIT_LIMIT: usize = 65536;
pub struct Request {
    pub whole: bool,
    pub scope: Option<Range<usize>>,
    pub document: std::sync::Arc<String>,
    pub preview: Option<std::sync::Arc<wimd_markdown::Layout>>,
    pub selection: Selection,
    pub query: String,
    pub replacement: String,
    pub match_case: bool,
    pub regex: bool,
    pub action: Action,
}

pub struct Located {
    pub ordinal: usize,
    pub range: Range<usize>,
}

// Source offsets are UTF-8 bytes for Scintilla. Preview offsets are UTF-16
// within one DirectWrite layout. Never normalize Markdown in the query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub row: u32,
    pub column: u32,
    pub start: u32,
    pub end: u32,
}
impl Hit {
    pub fn key(self) -> (usize, usize) {
        (self.row as usize, self.column as usize)
    }
    pub fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}
#[derive(Default)]
pub struct Outcome {
    pub hits: Vec<Hit>,
    pub continuations: Vec<(Hit, usize)>,
    pub rows: usize,
    pub total: usize,
    pub located: Option<Located>,
    pub replaced: usize,
    pub edit: Option<Edit>,
}

// Serialize only multiline preview queries, using the same paragraph and
// cell boundaries as preview copy. Keep offsets in each DirectWrite layout.
fn multiline_preview(
    layout: &wimd_markdown::Layout,
    matcher: &regex::Regex,
    cancelled: &AtomicBool,
) -> Result<Outcome, &'static str> {
    let mut result = Outcome {
        rows: layout.blocks().len(),
        ..Default::default()
    };
    let mut body = String::new();
    let mut pieces = Vec::new();
    let mut previous = None;
    for (row, block) in layout.blocks().iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) {
            return Err("cancelled");
        }
        if matches!(block.content, wimd_markdown::BlockContent::Graphic { .. }) {
            continue;
        }
        for col in 0..block.content.text_items().len().max(1) {
            let Some(text) = crate::preview_selection::text_at(layout, row, col) else {
                continue;
            };
            if let Some(last) = previous {
                body.push_str(if last == row { "\t" } else { "\n\n" });
            }
            let start = body.len();
            body.push_str(text);
            pieces.push((start..body.len(), row, col));
            previous = Some(row);
        }
    }
    let mut index = 0;
    let mut offset = 0;
    let mut units = 0;
    for m in matcher.find_iter(&body) {
        if cancelled.load(Ordering::Relaxed) {
            return Err("cancelled");
        }
        if m.is_empty() {
            continue;
        }
        let n = result.hits.len();
        while let Some((r, row, col)) = pieces.get(index) {
            if r.start >= m.end() {
                break;
            }
            if r.end <= m.start() {
                index += 1;
                offset = 0;
                units = 0;
                continue;
            }
            let a = r.start.max(m.start());
            let b = r.end.min(m.end());
            units += body[offset.max(r.start)..a].encode_utf16().count() as u32;
            let start = units;
            units += body[a..b].encode_utf16().count() as u32;
            offset = b;
            let hit = Hit {
                row: *row as u32,
                column: *col as u32,
                start,
                end: units,
            };
            if result.hits.len() == n {
                result.hits.push(hit);
            } else {
                result.continuations.push((hit, n));
            }
            if b == m.end() {
                break;
            }
            index += 1;
            offset = 0;
            units = 0;
        }
        // A match made up entirely of paragraph separators has no glyph.
        if n == result.hits.len()
            && let Some((_, row, col)) = pieces.get(index)
        {
            result.hits.push(Hit {
                row: *row as u32,
                column: *col as u32,
                start: 0,
                end: 0,
            });
        }
    }
    result.total = result.hits.len();
    Ok(result)
}

const MAX_EDIT_BYTES: usize = 64 * 1024 * 1024;

// Resolve references once, before building an edit. A typo must not erase
// matched text. Unmatched optional groups, unlike unknown groups, are empty.
enum Part<'a> {
    Text(&'a str),
    Group(usize),
}

fn template<'a>(matcher: &regex::Regex, mut s: &'a str) -> Result<Vec<Part<'a>>, &'static str> {
    let mut parts = Vec::new();
    while let Some((prefix, rest)) = s.split_once('$') {
        if !prefix.is_empty() {
            parts.push(Part::Text(prefix));
        }
        if let Some(after) = rest.strip_prefix('$') {
            parts.push(Part::Text("$"));
            s = after;
            continue;
        }
        let key;
        if let Some(after) = rest.strip_prefix('{') {
            (key, s) = after.split_once('}').ok_or("capture")?;
        } else {
            let n = rest.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 {
                parts.push(Part::Text("$"));
                s = rest;
                continue;
            }
            (key, s) = rest.split_at(n);
        }
        let group = key
            .parse::<usize>()
            .ok()
            .filter(|i| *i < matcher.captures_len())
            .or_else(|| matcher.capture_names().position(|name| name == Some(key)))
            .ok_or("capture")?;
        parts.push(Part::Group(group));
    }
    if !s.is_empty() {
        parts.push(Part::Text(s));
    }
    Ok(parts)
}

fn expand(
    parts: &[Part<'_>],
    captures: regex::Captures<'_>,
    out: &mut String,
) -> Result<(), &'static str> {
    out.clear();
    for part in parts {
        let segment = match part {
            Part::Text(text) => *text,
            Part::Group(i) => captures.get(*i).map_or("", |m| m.as_str()),
        };
        if out.len().saturating_add(segment.len()) > MAX_EDIT_BYTES {
            return Err("size");
        }
        out.try_reserve(segment.len()).map_err(|_| "size")?;
        out.push_str(segment);
    }
    Ok(())
}

pub fn run(mut request: Request, cancelled: &AtomicBool) -> Result<Outcome, &'static str> {
    if cancelled.load(Ordering::Relaxed) {
        return Err("cancelled");
    }
    if request.query.is_empty() {
        return Ok(Outcome::default());
    }
    // Native EDIT uses CRLF. Accept a logical newline in mixed documents
    // without interpreting typed backslashes, stars or other metacharacters.
    let pattern = if request.regex {
        request.query.replace("\r\n", "\n").replace('\n', r"\r?\n")
    } else if request.query.contains(['\r', '\n']) {
        request
            .query
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .split('\n')
            .map(regex::escape)
            .collect::<Vec<_>>()
            // Never let two adjacent newline tokens split one CRLF.
            .join(
                if request.preview.is_none() && !request.document.contains('\n') {
                    r"\r"
                } else {
                    r"\r?\n"
                },
            )
    } else {
        regex::escape(&request.query)
    };
    let pattern = if request.whole {
        format!(r"\b{{start-half}}(?:{pattern})\b{{end-half}}")
    } else {
        pattern
    };
    if request.replacement.contains(['\r', '\n']) {
        let eol = match request
            .document
            .find(['\r', '\n'])
            .map(|i| &request.document[i..])
        {
            Some(s) if s.starts_with("\r\n") => "\r\n",
            Some(s) if s.starts_with('\r') => "\r",
            _ => "\n",
        };
        request.replacement = request
            .replacement
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\n', eol);
    }
    let matcher = RegexBuilder::new(&pattern)
        .case_insensitive(!request.match_case)
        .multi_line(request.regex)
        .crlf(request.regex)
        .build()
        .map_err(|_| if request.regex { "regex" } else { "query" })?;
    if let Some(layout) = request.preview.as_ref() {
        if matches!(request.action, Action::Replace | Action::ReplaceAll) {
            return Err("readonly");
        }
        if request.regex || request.query.contains(['\r', '\n']) {
            return multiline_preview(layout, &matcher, cancelled);
        }
        let mut result = Outcome {
            rows: layout.blocks().len(),
            ..Default::default()
        };
        for (row, block) in layout.blocks().iter().enumerate() {
            if cancelled.load(Ordering::Relaxed) {
                return Err("cancelled");
            }
            // An image fallback may contain its path. It is not rendered prose.
            if matches!(block.content, wimd_markdown::BlockContent::Graphic { .. }) {
                continue;
            }
            for column in 0..block.content.text_items().len().max(1) {
                let Some(text) = crate::preview_selection::text_at(layout, row, column) else {
                    continue;
                };
                let (mut byte, mut unit) = (0, 0u32);
                for m in matcher.find_iter(text) {
                    if cancelled.load(Ordering::Relaxed) {
                        return Err("cancelled");
                    }
                    if m.is_empty() {
                        continue;
                    }
                    unit += text[byte..m.start()].encode_utf16().count() as u32;
                    let start = unit;
                    unit += m.as_str().encode_utf16().count() as u32;
                    byte = m.end();
                    result.hits.push(Hit {
                        row: row as u32,
                        column: column as u32,
                        start,
                        end: unit,
                    });
                }
            }
        }
        result.total = result.hits.len();
        return Ok(result);
    }
    let line_break = if request.document.contains('\n') {
        b'\n'
    } else {
        b'\r'
    };
    let cursor = request.selection.range();
    let mut hits = Vec::new();
    let mut offset = 0;
    let mut line = 0u32;
    let mut count = 0usize;
    let mut first = None;
    let mut last = None;
    let mut candidate = None;
    let mut replace_all = Replacement::new(request.selection);
    let parts = (request.regex
        && matches!(request.action, Action::Replace | Action::ReplaceAll)
        && request.replacement.contains('$'))
    .then(|| template(&matcher, &request.replacement))
    .transpose()?;
    let mut expanded = String::new();
    let scope = request.scope.clone().unwrap_or(0..request.document.len());
    let subject = request.document.get(scope.clone()).ok_or("scope")?;
    let mut plain = matcher.find_iter(subject);
    let mut grouped = (parts.is_some() && request.action == Action::ReplaceAll)
        .then(|| matcher.captures_iter(subject));
    loop {
        let captures = grouped.as_mut().and_then(Iterator::next);
        let matched = match &captures {
            Some(c) => c.get(0).unwrap(),
            None if grouped.is_some() => break,
            None => match plain.next() {
                Some(m) => m,
                None => break,
            },
        };
        if cancelled.load(Ordering::Relaxed) {
            return Err("cancelled");
        }
        if matched.is_empty() {
            continue;
        }
        count += 1;
        let range = matched.start() + scope.start..matched.end() + scope.start;
        if count <= HIT_LIMIT && !matches!(request.action, Action::Replace | Action::ReplaceAll) {
            line += request.document[offset..range.start]
                .bytes()
                .filter(|b| *b == line_break)
                .count() as u32;
            offset = range.start;
            hits.push(Hit {
                row: line,
                column: 0,
                start: range.start as u32,
                end: range.end as u32,
            });
        }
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
                let value = if let Some(parts) = &parts {
                    // Preserve boundary and anchor context by matching in the full document.
                    expand(parts, captures.ok_or("capture")?, &mut expanded)?;
                    &expanded
                } else {
                    &request.replacement
                };
                replace_all.add(&request.document, range, value)?;
            }
        }
    }
    if count > HIT_LIMIT {
        hits = Vec::new();
    }
    let mut result = Outcome {
        rows: if hits.is_empty() {
            0
        } else {
            line as usize
                + 1
                + request.document[offset..]
                    .bytes()
                    .filter(|b| *b == line_break)
                    .count()
        },
        hits,
        total: count,
        ..Outcome::default()
    };
    if request.action == Action::ReplaceAll {
        result.replaced = replace_all.changed;
        result.edit = replace_all.finish();
    } else if let Some((ordinal, range)) = candidate.or(first).or(last) {
        if let Some(parts) = &parts {
            expand(
                parts,
                matcher
                    .captures_at(subject, range.start - scope.start)
                    .ok_or("capture")?,
                &mut expanded,
            )?;
            request.replacement = expanded;
        }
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
            whole: false,
            scope: None,
            document: document.to_owned().into(),
            preview: None,
            query: query.into(),
            action,
            selection: Selection::default(),
            replacement: String::new(),
            match_case: false,
            regex: false,
        }
    }

    #[test]
    fn word_boundary_and_scoped_replacement_keep_original_offsets() {
        let text = "中 cat catalog cat cat";
        let mut req = request(text, "cat", Action::ReplaceAll);
        req.scope = Some(4..19);
        req.whole = true;
        req.replacement = "猫".into();
        let result = run(req, &AtomicBool::new(false)).unwrap();
        let mut out = text.to_owned();
        let edit = result.edit.unwrap();
        out.replace_range(edit.range, &edit.text);
        assert_eq!(out, "中 猫 catalog 猫 cat");
    }

    #[test]
    fn dense_matches_keep_exact_counts_and_wrap_both_ways() {
        let n = HIT_LIMIT + 1;
        let text = "a".repeat(n);
        assert!(matches!(
            run(request(&text, "a", Action::Count), &AtomicBool::new(true)),
            Err("cancelled")
        ));
        for action in [
            Action::Count,
            Action::Next,
            Action::Previous,
            Action::ReplaceAll,
        ] {
            let mut req = request(&text, "a", action);
            if action == Action::Next {
                req.selection = Selection {
                    anchor: n,
                    caret: n,
                };
            }
            req.replacement = "b".into();
            let result = run(req, &AtomicBool::new(false)).unwrap();
            assert_eq!(result.total, n);
            assert!(result.hits.is_empty());
            match action {
                Action::Next => assert_eq!(result.located.unwrap().ordinal, 1),
                Action::Previous => assert_eq!(result.located.unwrap().ordinal, n),
                Action::ReplaceAll => assert_eq!(result.replaced, n),
                _ => {}
            }
        }
    }

    #[test]
    fn capture_replacements_are_checked_and_keep_context() {
        for action in [Action::Replace, Action::ReplaceAll] {
            let mut r = request("甲12 乙", r"(?P<word>[甲乙])(\d+)?", action);
            r.regex = true;
            r.replacement = "$2:${word}:$$:$0".into();
            let out = run(r, &AtomicBool::new(false)).unwrap();
            assert_eq!(
                out.edit.unwrap().text,
                if action == Action::Replace {
                    "12:甲:$:甲12"
                } else {
                    "12:甲:$:甲12 :乙:$:乙"
                }
            );
        }
        for bad in ["$2", "${bad}", "${"] {
            let mut r = request("abc", "(abc)", Action::ReplaceAll);
            r.regex = true;
            r.replacement = bad.into();
            assert!(matches!(run(r, &AtomicBool::new(false)), Err("capture")));
        }
    }

    #[test]
    fn multiline_keeps_newlines_and_literal_metacharacters() {
        for eol in ["\n", "\r\n", "\r"] {
            let doc = format!("甲*{eol}乙{eol}甲*{eol}乙");
            for (value, expected) in [
                ("一\r\n二", format!("一{eol}二{eol}一{eol}二")),
                ("", eol.to_owned()),
            ] {
                let mut req = request(&doc, "甲*\r\n乙", Action::ReplaceAll);
                req.replacement = value.into();
                let out = run(req, &AtomicBool::new(false)).unwrap();
                assert_eq!(out.replaced, 2);
                assert_eq!(out.edit.unwrap().text, expected);
            }
            let req = request(&doc, "\r\n", Action::Count);
            assert_eq!(run(req, &AtomicBool::new(false)).unwrap().total, 3);
        }
    }

    #[test]
    fn regex_search_is_optional_and_uses_display_offsets() {
        let run_query = |q: &str, preview: bool| {
            let mut req = request("🙂语音**处理**\r\nID-42", q, Action::Count);
            req.regex = true;
            if preview {
                req.preview = Some(std::sync::Arc::new(wimd_markdown::Layout::from_document(
                    &wimd_markdown::Document::parse(&req.document),
                )));
            }
            run(req, &AtomicBool::new(false))
        };
        assert_eq!(run_query(r"^id-\d+$", false).unwrap().total, 1);
        assert_eq!(run_query("语音.理", true).unwrap().hits[0].range(), 2..6);
        assert_eq!(run_query("^", false).unwrap().total, 0);
        assert_eq!(run_query("(", true).err(), Some("regex"));
    }

    #[test]
    fn blank_line_does_not_split_crlf() {
        let req = request("a\r\nb\r\n\r\nc", "\r\n\r\n", Action::Count);
        let result = run(req, &AtomicBool::new(false)).unwrap();
        assert_eq!(result.total, 1);
        assert_eq!(result.hits[0].range(), 4..8);
    }

    #[test]
    fn across_preview_paragraphs_counts_once() {
        use wimd_markdown::{Document, Layout};
        let mut req = request("", "语音\r\n\r\n处理", Action::Count);
        req.preview = Some(std::sync::Arc::new(Layout::from_document(
            &Document::parse("🙂**语音**\n\n处理"),
        )));
        let out = run(req, &AtomicBool::new(false)).unwrap();
        assert_eq!(out.total, 1);
        assert_eq!(out.hits[0].range(), 2..4);
        assert_eq!(out.continuations[0].0.range(), 0..2);
    }

    #[test]
    fn preview_search_is_literal_and_preserves_display_coordinates() {
        use wimd_markdown::{Document, Layout};
        let source = "🙂语音**处理** [文档](https://hidden.example)";
        let layout = std::sync::Arc::new(Layout::from_document(&Document::parse(source)));
        for (q, count) in [
            ("语音**处理**", 0),
            ("语音处理", 1),
            ("hidden.example", 0),
            ("文档", 1),
        ] {
            let mut req = request("", q, Action::Count);
            req.preview = Some(layout.clone());
            let outcome = run(req, &AtomicBool::new(false)).unwrap();
            assert_eq!(outcome.total, count);
            if q == "语音处理" {
                assert_eq!(outcome.hits[0].range(), 2..6);
            }
        }
        let result = run(
            request(source, "语音**处理**", Action::Count),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(result.total, 1);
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
        let original = (*find.document).clone();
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
