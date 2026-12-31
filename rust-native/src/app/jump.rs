//! Navigation is session-only. Store small view records, never document text.
use super::*;
use crate::navigation::same_recent;
use std::collections::VecDeque;
use std::ops::Range;
use std::path::Path;

const LIMIT: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Anchor {
    row: Option<usize>,
    line: usize,
    offset: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Place {
    path: Option<PathBuf>,
    boundary: Option<PathBuf>,
    pub(super) view: editor::View,
    mode: Mode,
    narrow: bool,
    preview: Option<Anchor>,
}

#[derive(Default)]
pub(super) struct History {
    back: VecDeque<Place>,
    forward: VecDeque<Place>,
    boundary: Option<PathBuf>,
    pub(super) pending: Option<Anchor>,
}

impl History {
    fn push(stack: &mut VecDeque<Place>, place: Place) {
        if stack.back() != Some(&place) {
            if stack.len() == LIMIT {
                stack.pop_front();
            }
            stack.push_back(place);
        }
    }

    fn record(&mut self, place: Place) {
        self.forward.clear();
        Self::push(&mut self.back, place);
    }

    fn target(&self, direction: Direction) -> Option<&Place> {
        match direction {
            Direction::Back => self.back.back(),
            Direction::Forward => self.forward.back(),
        }
    }

    fn travel(&mut self, direction: Direction, current: Place) -> Option<Place> {
        let (from, to) = match direction {
            Direction::Back => (&mut self.back, &mut self.forward),
            Direction::Forward => (&mut self.forward, &mut self.back),
        };
        let next = from.pop_back()?;
        Self::push(to, current);
        Some(next)
    }

    pub(super) fn saved_as(&mut self, old: Option<&PathBuf>, new: &Path) {
        if old.is_some_and(|path| same_recent(path, new)) {
            return;
        }
        self.boundary = None;
        // An untitled document only becomes a valid cross-file destination
        // after its first successful save. Discarded drafts never get reopened.
        if old.is_none() {
            for place in self.back.iter_mut().chain(&mut self.forward) {
                if place.path.is_none() {
                    place.path = Some(new.to_owned());
                }
            }
        }
    }

    fn discard_draft(&mut self) {
        self.back.retain(|p| p.path.is_some());
        self.forward.retain(|p| p.path.is_some());
    }
}

fn capture() -> Option<Place> {
    let (editor, visible) =
        APP.with_borrow(|s| s.as_ref().map(|a| (a.window.editor, a.show_editor)))?;
    // Visible history needs just the selection, even when the user has
    // scrolled the caret out of view. Leave a hidden editor's viewport alone.
    let view = if visible {
        editor::View::centered(editor::selection(editor))
    } else {
        editor::view(editor)
    };
    APP.with_borrow(|s| {
        let a = s.as_ref()?;
        let preview = a
            .layout
            .blocks()
            .get(a.preview_start)
            .filter(|_| a.show_preview)
            .map(|b| Anchor {
                row: Some(a.preview_start),
                line: b.source.start_line,
                offset: a.preview_offset,
            });
        Some(Place {
            path: a.saved.as_ref().map(|v| v.path.clone()),
            boundary: a.history.boundary.clone(),
            view,
            mode: a.settings.mode,
            narrow: a.narrow_preview,
            preview,
        })
    })
}

pub(super) fn begin() -> Option<Place> {
    // A deliberate jump wins over an outstanding history load. The worker
    // may still finish, but its operation can no longer replace the document.
    cancel_open();
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            a.history.pending = None;
        }
    });
    capture()
}

pub(super) fn finish(previous: Option<Place>) {
    if let Some(previous) = previous
        && capture().as_ref() != Some(&previous)
    {
        APP.with_borrow_mut(|s| {
            if let Some(a) = s.as_mut() {
                a.history.record(previous);
            }
        });
    }
}

pub(super) fn leave_document(
    next: Option<&PathBuf>,
    boundary: Option<PathBuf>,
    travel: Option<Direction>,
) -> Option<Place> {
    let current = capture()?;
    let destination = APP.with_borrow_mut(|s| {
        let h = &mut s.as_mut()?.history;
        let place = if let Some(direction) = travel {
            h.travel(direction, current)
        } else {
            if let Some(old) = current.path.as_deref() {
                if next.is_none_or(|path| !same_recent(path, old)) {
                    h.record(current);
                }
            } else {
                h.forward.clear();
            }
            None
        };
        h.discard_draft();
        h.boundary = boundary;
        place
    });
    if let Some(place) = &destination {
        restore_mode(place);
    }
    destination
}

fn restore_mode(place: &Place) {
    let host = APP.with_borrow_mut(|s| {
        let a = s.as_mut()?;
        let changed =
            a.settings.mode != place.mode || a.narrow_preview != place.narrow || a.sidebar_overlay;
        a.settings.mode = place.mode;
        a.narrow_preview = place.narrow;
        a.sidebar_overlay = false;
        changed.then_some(a.window.host)
    });
    if let Some(h) = host {
        layout(h);
    }
}

pub(super) fn apply_pending(a: &mut App) {
    let Some(saved) = a.history.pending.take() else {
        return;
    };
    // An edit or external change may have inserted blocks above the anchor.
    // Use the original row only when it still refers to the same source line.
    let row = saved
        .row
        .filter(|&r| {
            a.layout
                .blocks()
                .get(r)
                .is_some_and(|b| b.source.start_line == saved.line)
        })
        .unwrap_or_else(|| a.layout.row_at_line(saved.line));
    if a.visible_rows.binary_search(&row).is_err() {
        a.layout.reveal(saved.line, &mut a.folded);
        a.layout.reveal_details(row, &mut a.details);
        a.update_preview_rows();
    }
    a.picture_scroll.motion = None;
    a.preview_start = a.visible_anchor(row);
    a.preview_offset = if a.preview_start == row {
        saved.offset
    } else {
        0.
    };
    a.preview_frame = Frame::default();
}

pub(super) fn loaded(place: Place) {
    let line = APP.with_borrow_mut(|s| {
        let a = s.as_mut()?;
        a.history.pending = place.preview;
        if a.parsed_revision == Some(a.revision) {
            apply_pending(a);
        }
        let line = place.preview.map_or(a.editor_line, |p| p.line);
        a.diagnostics.log.event(
            "history_restore",
            json!({"line":line,"revision":a.revision}),
        );
        Some(line)
    });
    if let Some(line) = line {
        sidebar::follow(line);
    }
    focus_current();
    submit_preview();
    invalidate_preview();
    queue_images();
}

pub fn travel(direction: Direction) {
    if !state_allows_edits() {
        status("正在保存或退出，请稍候。");
        return;
    }
    let Some(current) = capture() else { return };
    let target = APP.with_borrow(|s| s.as_ref()?.history.target(direction).cloned());
    let Some(target) = target else {
        status(if direction == Direction::Back {
            "没有更早的位置。"
        } else {
            "没有更后的位置。"
        });
        return;
    };
    if target.path != current.path {
        request(Intent::History(direction));
        return;
    }
    cancel_open();
    restore_mode(&target);
    let Some(ed) = APP.with_borrow_mut(|s| {
        let a = s.as_mut()?;
        a.history.travel(direction, current)?;
        a.suppress_scroll = true;
        Some(a.window.editor)
    }) else {
        return;
    };
    let text = source_snapshot(ed);
    editor::restore_view(ed, &text, target.view, false);
    sync_view(ed);
    loaded(target);
}

pub(super) fn open_target(direction: Direction) {
    let Some(target) = APP.with_borrow(|s| s.as_ref()?.history.target(direction).cloned()) else {
        return;
    };
    if let Some(path) = target.path {
        load(path, target.boundary, false, None, Some(direction));
    }
}

pub(super) fn sync_view(ed: HWND) {
    let first = editor::first_source_line(ed);
    let line = editor::call(
        ed,
        editor::SCI_LINEFROMPOSITION,
        editor::selection(ed).caret,
        0,
    ) as usize;
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            a.editor_line = first;
            a.caret_line = Some(line);
            a.suppress_scroll = false;
        }
    });
}

pub fn hit(x: f32, y: f32) -> Option<(u64, Range<usize>)> {
    APP.with_borrow(|s| {
        let a = s.as_ref()?;
        if a.parsed_revision != Some(a.revision) || a.drawn_revision != Some(a.revision) {
            return None;
        }
        let hit = a.preview_frame.source_hit(x, y)?;
        let span = hit.source(&a.layout, a.source_cache.as_ref()?)?;
        Some((a.revision, span))
    })
}

pub fn edit_at(revision: u64, span: Range<usize>) {
    source(revision, span, true);
}

pub fn line(revision: u64, line: usize, heading: bool) {
    let Some((ed, parsed)) = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        (a.revision == revision).then_some((a.window.editor, a.parsed_revision == Some(revision)))
    }) else {
        status("文档已变化，请重新选择。");
        return;
    };
    if heading && parsed {
        navigate_to_heading(revision, line, "quick_heading");
        focus_current();
        return;
    }
    let pos = editor::call(ed, editor::SCI_POSITIONFROMLINE, line, 0);
    if let Ok(pos) = usize::try_from(pos) {
        source(revision, pos..pos, false);
    }
}

// Jump without making a selection that would overwrite text on the next key.
// A reverse jump preserves the preview viewport the user just clicked.
fn source(revision: u64, span: Range<usize>, from_preview: bool) {
    let Some(ed) = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        (a.revision == revision && a.can_search()).then_some(a.window.editor)
    }) else {
        status("文档已变化，请重新定位。");
        return;
    };
    let pos = span.start;
    if editor::composing(ed) || span.end > editor::length(ed) {
        return;
    }
    let previous = begin();
    let Some(w) = editing_window() else { return };
    let overlay = APP.with_borrow_mut(|s| {
        s.as_mut()
            .is_some_and(|a| std::mem::take(&mut a.sidebar_overlay))
    });
    if overlay {
        layout(w.host);
    }
    let line = editor::call(ed, editor::SCI_LINEFROMPOSITION, pos, 0) as usize;
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            a.suppress_scroll = true;
            a.picture_scroll.motion = None;
            if !from_preview && a.show_preview {
                a.history.pending = Some(Anchor {
                    row: None,
                    line,
                    offset: 0.,
                });
                if a.parsed_revision == Some(revision) {
                    apply_pending(a);
                }
            }
            a.diagnostics.log.event(
                if from_preview {
                    "preview_source_jump"
                } else {
                    "quick_line"
                },
                json!({"revision":revision,"line":line,"byte":pos,"end_byte":span.end}),
            );
        }
    });
    editor::select(
        ed,
        editing::Selection {
            anchor: pos,
            caret: pos,
        },
    );
    unsafe {
        let _ = SetFocus(Some(ed));
    }
    // A text hit identifies one caret, not a one-row highlight. Preserve
    // explicit formula bounds and stop ordinary feedback before the hard EOL.
    let highlight = if span.is_empty() {
        pos..editor::line_end(ed, line).max(pos)
    } else {
        span
    };
    editor::reveal_source(ed, &highlight);
    sync_view(ed);
    sidebar::follow(line);
    finish(previous);
    if !from_preview {
        invalidate_preview();
        queue_images();
    }
    crate::motion::source_jump(w, highlight);
}

pub fn has_target(direction: Direction) -> bool {
    APP.with_borrow(|s| {
        s.as_ref()
            .is_some_and(|a| a.history.target(direction).is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(line: usize) -> Place {
        Place {
            path: Some("test.md".into()),
            boundary: None,
            view: editor::View::reading(line, line * 5),
            mode: Mode::Split,
            narrow: false,
            preview: Some(Anchor {
                row: Some(line),
                line,
                offset: 1.5,
            }),
        }
    }

    #[test]
    fn history_only_commits_successful_traversals_and_branches() {
        let mut h = History::default();
        h.record(mark(1));
        h.record(mark(1));
        assert_eq!(h.back.len(), 1);
        assert_eq!(h.target(Direction::Back), Some(&mark(1)));
        assert_eq!(h.target(Direction::Back), Some(&mark(1)));
        assert_eq!(h.travel(Direction::Back, mark(2)), Some(mark(1)));
        assert_eq!(h.travel(Direction::Forward, mark(3)), Some(mark(2)));
        assert_eq!(h.travel(Direction::Back, mark(4)), Some(mark(3)));
        h.record(mark(5));
        assert!(h.target(Direction::Forward).is_none());
        for i in 0..200 {
            h.record(mark(i));
        }
        assert_eq!(h.back.len(), LIMIT);
        assert_eq!(h.back.front(), Some(&mark(200 - LIMIT)));
    }

    #[test]
    fn unsaved_destinations_cannot_cross_a_document_replacement() {
        let mut h = History::default();
        let draft = Place {
            path: None,
            ..mark(1)
        };
        h.record(draft.clone());
        h.discard_draft();
        assert!(h.back.is_empty());
        h.record(draft);
        h.saved_as(None, Path::new("test.md"));
        h.discard_draft();
        assert_eq!(h.target(Direction::Back), Some(&mark(1)));
    }
}
