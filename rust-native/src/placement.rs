//! Bounded child-window placement for the native shell.
//!
//! Problem: every layout pass called `MoveWindow(…, true)` for every child,
//! which invalidates that control even when nothing about it changed. Switching
//! sidebar tabs therefore re-moved every toolbar button and both trees, so the
//! whole top band was invalidated and repainted on each switch.
//!
//! Fix: remember the last rectangle and visibility of each control and skip the
//! placement when both are unchanged. When a control really moves, hides or
//! appears, Windows already invalidates the area it left behind, so the caller
//! only has to repaint the region this module reports back.

use std::{cell::RefCell, collections::HashMap};

use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::*,
};

#[derive(Clone, Copy, PartialEq)]
struct Slot {
    rect: RECT,
    visible: bool,
}

thread_local! {
    static PLACED: RefCell<HashMap<usize, Slot>> = RefCell::new(HashMap::new());
}

/// Moves and shows or hides `control`, skipping the work when it already sits
/// at exactly this rectangle with exactly this visibility.
///
/// Returns the region the parent has to repaint (the union of the previous and
/// the new rectangle) or `None` when nothing changed. `redraw` selects between
/// a chrome placement, which never copies bits because the control repaints
/// itself, and a pane placement, which keeps the bits so a live split drag does
/// not flash.
pub fn place(control: HWND, rect: RECT, visible: bool, redraw: bool) -> Option<RECT> {
    let key = control.0 as usize;
    let next = Slot { rect, visible };
    // `None` means "already exactly here"; both a first placement and a real
    // move report the region the parent has to repaint.
    let dirty = PLACED.with_borrow_mut(|map| match map.get(&key) {
        Some(slot) if *slot == next => None,
        Some(slot) => {
            let previous = slot.rect;
            map.insert(key, next);
            Some(union(previous, rect))
        }
        None => {
            map.insert(key, next);
            Some(rect)
        }
    });
    let dirty = dirty?;
    unsafe {
        if redraw {
            let _ = MoveWindow(
                control,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                true,
            );
            let _ = ShowWindow(control, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        } else {
            // Keep SWP_NOZORDER. `SetWindowPos` treats a null `hWndInsertAfter`
            // as HWND_TOP, so dropping the flag would lift every control to the
            // top of the z-order on each placement and silently scramble the
            // sidebar stack.
            let _ = SetWindowPos(
                control,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE
                    | SWP_NOZORDER
                    | SWP_NOCOPYBITS
                    | if visible {
                        SWP_SHOWWINDOW
                    } else {
                        SWP_HIDEWINDOW
                    },
            );
        }
    }
    Some(dirty)
}

/// Records that `control` already sits at `rect` without moving it.
///
/// The split drag commits pane geometry through one deferred batch instead of
/// [`place`], so the cache has to be told afterwards. Without this a later
/// layout that computes the same rectangle would skip the move and leave the
/// pane where the drag left it, overlapping its neighbour.
pub fn adopt(control: HWND, rect: RECT, visible: bool) {
    PLACED.with_borrow_mut(|map| {
        map.insert(control.0 as usize, Slot { rect, visible });
    });
}

/// Commits changed child placements and reports the exposed or covered area.
pub fn batch(placements: &[(HWND, RECT, bool)]) -> Option<RECT> {
    let mut dirty = None;
    let changed = PLACED.with_borrow(|map| {
        placements
            .iter()
            .copied()
            .filter_map(|(control, rect, visible)| {
                let old = map.get(&(control.0 as usize));
                if old.is_some_and(|old| old.visible == visible && (!visible || old.rect == rect)) {
                    return None;
                }
                if let Some(old) = old.filter(|old| old.visible) {
                    include(&mut dirty, old.rect);
                }
                if visible {
                    include(&mut dirty, rect);
                }
                Some((control, rect, visible))
            })
            .collect::<Vec<_>>()
    });
    if changed.is_empty() {
        return None;
    }
    // MoveWindow with repaint set can paint the outgoing page while only
    // some of the new children have been moved or shown.
    let flags = |visible| {
        SWP_NOACTIVATE
            | SWP_NOZORDER
            | SWP_NOCOPYBITS
            | if visible {
                SWP_SHOWWINDOW
            } else {
                SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE
            }
    };
    let commit = || unsafe {
        let mut batch = BeginDeferWindowPos(changed.len() as i32)?;
        for &(control, rect, visible) in &changed {
            batch = DeferWindowPos(
                batch,
                control,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                flags(visible),
            )?;
        }
        EndDeferWindowPos(batch)
    };
    let result = commit();
    if let Err(error) = &result {
        crate::app::log_event(
            "child_placement_batch_failed",
            serde_json::json!({"hresult": error.code().0}),
        );
    }
    for (control, rect, visible) in changed {
        if result.is_ok()
            || unsafe {
                SetWindowPos(
                    control,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    flags(visible),
                )
                .is_ok()
            }
        {
            adopt(control, rect, visible);
        } else {
            forget_control(control);
        }
    }
    dirty
}

/// Drops the remembered rectangle so the next layout always moves the control.
/// Used when a move failed and the final position is unknown.
pub fn forget_control(control: HWND) {
    PLACED.with_borrow_mut(|map| {
        map.remove(&(control.0 as usize));
    });
}

/// Descendant handles may be reused after a modeless window is closed.
pub fn forget_children(parent: HWND) {
    unsafe {
        let mut child = GetWindow(parent, GW_CHILD).ok();
        while let Some(control) = child {
            forget_control(control);
            child = GetWindow(control, GW_HWNDNEXT).ok();
        }
    }
}

/// Drops every remembered slot. A host window's child handles can be recycled
/// by a later window, so the cache must not outlive the window that filled it.
pub fn forget() {
    PLACED.with_borrow_mut(HashMap::clear);
}

/// Grows `target` to include `rect`.
pub fn include(target: &mut Option<RECT>, rect: RECT) {
    *target = Some(match *target {
        Some(current) => union(current, rect),
        None => rect,
    });
}

fn union(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

/// What the last layout pass actually had to move in the toolbar band.
///
/// A sidebar tab switch must report `moved == 0` and `band == false`: that is
/// the observable form of "no extra whole-band invalidation".
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct LayoutReport {
    pub moved: u32,
    pub band: bool,
}

thread_local! {
    static LAST: std::cell::Cell<LayoutReport> = const { std::cell::Cell::new(LayoutReport { moved: 0, band: false }) };
}

pub fn report(moved: u32, band: bool) {
    LAST.with(|last| last.set(LayoutReport { moved, band }));
}

pub fn last() -> LayoutReport {
    LAST.with(std::cell::Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_covers_both_rectangles() {
        let a = RECT {
            left: 10,
            top: 4,
            right: 40,
            bottom: 30,
        };
        let b = RECT {
            left: 25,
            top: 20,
            right: 60,
            bottom: 50,
        };
        let merged = union(a, b);
        assert_eq!((merged.left, merged.top), (10, 4));
        assert_eq!((merged.right, merged.bottom), (60, 50));
    }

    #[test]
    fn include_starts_from_the_first_rectangle() {
        let mut dirty = None;
        let rect = RECT {
            left: 1,
            top: 2,
            right: 3,
            bottom: 4,
        };
        include(&mut dirty, rect);
        assert_eq!(dirty, Some(rect));
    }
}
