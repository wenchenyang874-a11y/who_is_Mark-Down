//! Paint policy for the native shell. Windows owns the update region for
//! each HWND, so repeated requests coalesce and cannot outlive a window.
#![allow(clippy::disallowed_methods)]
use std::{cell::RefCell, collections::HashSet};

use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::*,
    UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
};

// WM_SETTEXT can synchronously paint and notify the parent. Compare one
// extra UTF-16 unit so a longer string with the same prefix is never skipped.
pub fn text(window: HWND, value: &str) {
    use windows::{
        Win32::UI::WindowsAndMessaging::{GetWindowTextW, SetWindowTextW},
        core::PCWSTR,
    };
    let units = crate::wide(value.as_ref());
    let mut current = vec![0; units.len() + 1];
    unsafe {
        let count = GetWindowTextW(window, &mut current).max(0) as usize;
        if current[..count] != units[..units.len() - 1] {
            let _ = SetWindowTextW(window, PCWSTR(units.as_ptr()));
        }
    }
}

pub fn control(window: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(window), None, false);
    }
}

pub fn row(window: HWND, area: &RECT) {
    unsafe {
        let _ = InvalidateRect(Some(window), Some(area), false);
    }
}

thread_local! {
    static HOT: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
}

pub fn hot(window: HWND) -> bool {
    HOT.with_borrow(|set| set.contains(&(window.0 as usize)))
}

pub fn forget(window: HWND) {
    HOT.with_borrow_mut(|set| set.remove(&(window.0 as usize)));
}

// Native controls can paint synchronously inside their default procedure.
// Record the transition before forwarding input. A late leave still needs
// a new subscription when the pointer has already re-entered the control.
pub fn hover(window: HWND, inside: bool, renew: bool) {
    let previous = hot(window);
    if inside && (renew || !previous) {
        let mut tracking = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: window,
            ..Default::default()
        };
        if unsafe { TrackMouseEvent(&mut tracking) }.is_err() {
            forget(window);
            if previous {
                control(window);
            }
            return;
        }
    }
    if previous != inside {
        if inside {
            HOT.with_borrow_mut(|set| set.insert(window.0 as usize));
        } else {
            forget(window);
        }
        control(window);
    }
}

pub fn exposed(host: HWND, area: &RECT, immediate: bool) {
    let mut flags = RDW_INVALIDATE | RDW_ERASE | RDW_NOCHILDREN;
    if immediate {
        flags |= RDW_UPDATENOW;
    }
    unsafe {
        let _ = RedrawWindow(Some(host), Some(area), None, flags);
    }
}

pub fn sidebar_drag(host: HWND, band: RECT) {
    unsafe {
        let _ = RedrawWindow(
            Some(host),
            Some(&band),
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
        );
    }
}

pub fn moved_pane(window: HWND) {
    unsafe {
        let _ = RedrawWindow(
            Some(window),
            None,
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_UPDATENOW,
        );
    }
}

// Finish pending paints for a newly shown composite dialog without
// invalidating controls that already painted during ShowWindow.
pub fn flush_children(window: HWND) {
    unsafe {
        let _ = RedrawWindow(Some(window), None, None, RDW_ALLCHILDREN | RDW_UPDATENOW);
    }
}

pub fn flush(window: HWND) {
    unsafe {
        let _ = UpdateWindow(window);
    }
}

// Only palette changes require invalidating all descendants. A retained
// client must be fully redrawn before release, including Direct2D children.
pub fn palette(window: HWND, immediate: bool) -> windows::core::Result<()> {
    let mut flags = RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN;
    if immediate {
        flags |= RDW_UPDATENOW;
    }
    unsafe { RedrawWindow(Some(window), None, None, flags).ok() }
}

// The settings window already composites its GDI children. Invalidate the
// tabs and exchanged controls together so a single paint presents both.
// Capturing the entire client and waiting for DWM twice stalled every click.
pub fn page(window: HWND, layout: impl FnOnce() -> Option<RECT>) {
    use windows::Win32::{
        Foundation::WPARAM,
        UI::WindowsAndMessaging::{SendMessageW, WM_SETREDRAW},
    };
    // A combo initially occupies its expanded height during WM_WINDOWPOSCHANGED.
    // Suppress those intermediate paints until all embedded edits are fitted.
    unsafe {
        SendMessageW(window, WM_SETREDRAW, Some(WPARAM(0)), None);
    }
    let dirty = layout();
    unsafe {
        SendMessageW(window, WM_SETREDRAW, Some(WPARAM(1)), None);
    }
    if let Some(mut area) = dirty {
        area.top = 0;
        unsafe {
            let _ = RedrawWindow(
                Some(window),
                Some(&area),
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{Win32::UI::WindowsAndMessaging::*, core::w};

    #[test]
    fn repeated_hover_and_row_updates_stay_local() {
        unsafe {
            let host = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN,
                -30000,
                -30000,
                220,
                200,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let child = |x| {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    None,
                    WS_CHILD | WS_VISIBLE,
                    x,
                    0,
                    100,
                    180,
                    Some(host),
                    None,
                    None,
                    None,
                )
                .unwrap()
            };
            let target = child(0);
            let sibling = child(110);
            for window in [host, target, sibling] {
                let _ = ValidateRect(Some(window), None);
            }
            let dirty = |hwnd| GetUpdateRect(hwnd, None, false).as_bool();
            // Seed an established hover without moving the desktop pointer.
            HOT.with_borrow_mut(|set| set.insert(target.0 as usize));
            for _ in 0..100 {
                hover(target, true, false);
            }
            assert!(!dirty(target));
            hover(target, false, false);
            assert!(dirty(target));
            let _ = ValidateRect(Some(target), None);
            for top in [10, 10, 60] {
                row(
                    target,
                    &RECT {
                        left: 2,
                        top,
                        right: 80,
                        bottom: top + 12,
                    },
                );
            }
            let mut area = RECT::default();
            assert!(GetUpdateRect(target, Some(&mut area), false).as_bool());
            assert_eq!(
                (area.left, area.top, area.right, area.bottom),
                (2, 10, 80, 72)
            );
            assert!(!dirty(sibling) && !dirty(host));
            DestroyWindow(host).unwrap();
        }
    }

    #[test]
    fn identical_text_preserves_edit_selection_and_shorter_prefix_replaces_it() {
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            UI::Controls::{EM_GETSEL, EM_SETSEL},
        };
        unsafe {
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!("中文 ABC"),
                WS_POPUP,
                0,
                0,
                160,
                40,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(1)), Some(LPARAM(4)));
            text(edit, "中文 ABC");
            assert_eq!(SendMessageW(edit, EM_GETSEL, None, None).0, 1 | (4 << 16));
            text(edit, "中文");
            assert_eq!(GetWindowTextLengthW(edit), 2);
            DestroyWindow(edit).unwrap();
        }
    }
}
