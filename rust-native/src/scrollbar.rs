use std::cell::Cell;

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    UI::{
        Input::KeyboardAndMouse::{GetCapture, GetFocus, ReleaseCapture, SetCapture, SetFocus},
        WindowsAndMessaging::*,
    },
};

use crate::{
    Geometry,
    app::{self, APP},
    appearance, editor,
};

pub const EDITOR: usize = 185;
pub const PREVIEW: usize = 186;
pub const WIDTH: i32 = 12;

thread_local! {
    static DRAG: Cell<Option<(HWND, i32, i32, usize)>> = const { Cell::new(None) };
}

#[derive(Default)]
struct Range {
    start: usize,
    max: usize,
    page: usize,
}

fn range(preview: bool) -> Range {
    APP.with(|slot| {
        let Ok(slot) = slot.try_borrow() else {
            return Range::default();
        };
        let Some(app) = slot.as_ref() else {
            return Range::default();
        };
        let (start, max, page) = if preview {
            let last = app.visible_rows.len().saturating_sub(1);
            let start = app
                .visible_rows
                .partition_point(|&row| row < app.preview_start)
                .min(last);
            let page = app.drawn_blocks.max(1);
            (
                start,
                if start == 0 && page > last { 0 } else { last },
                page,
            )
        } else {
            editor::scroll_state(app.window.editor)
        };
        Range { start, max, page }
    })
}

fn thumb(range: &Range, bounds: &Geometry) -> (i32, i32, i32) {
    let inset = bounds.scale(3);
    let extent = (bounds.height - inset * 2).max(0);
    let size = ((extent as u64 * range.page as u64 / (range.max + range.page).max(1) as u64)
        as i32)
        .max(bounds.scale(26))
        .min(extent);
    let travel = extent - size;
    let top = inset
        + (travel as u64 * range.start.min(range.max) as u64 / range.max.max(1) as u64) as i32;
    (top, size, travel)
}

fn set(preview: bool, position: usize) {
    if preview {
        app::scroll_preview(|_| position);
    } else {
        let editor = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window.editor));
        if let Some(editor) = editor {
            editor::scroll_display(editor, position);
            app::editor_scrolled();
        }
    }
}

pub fn refresh(rail: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(rail), None, false);
    }
}

pub fn key(preview: bool, key: usize) {
    let state = range(preview);
    let next = match key {
        0x21 => state.start.saturating_sub(state.page),
        0x22 => state.start.saturating_add(state.page),
        0x23 => state.max,
        0x24 => 0,
        0x26 => state.start.saturating_sub(1),
        _ => state.start.saturating_add(1),
    };
    set(preview, next.min(state.max));
}

pub unsafe extern "system" fn proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let preview = GetDlgCtrlID(window) == PREVIEW as i32;
        let y = i32::from((lparam.0 >> 16) as i16);
        match msg {
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                if let Some(bounds) = Geometry::of(window) {
                    let colors = appearance::current();
                    let surface = if preview {
                        colors.preview
                    } else {
                        colors.editor
                    };
                    appearance::fill(dc, &paint.rcPaint, surface);
                    let state = range(preview);
                    if state.max > 0 {
                        let (top, size, _) = thumb(&state, &bounds);
                        let hot = GetCapture() == window;
                        let focused = GetFocus() == window;
                        let color = if hot || focused || colors.high_contrast() {
                            colors.accent
                        } else {
                            colors.muted.mix(surface, 30)
                        };
                        let half = bounds.scale(if hot || focused { 4 } else { 3 });
                        let x = bounds.width / 2;
                        appearance::round(
                            dc,
                            &RECT {
                                left: x - half,
                                right: x + half,
                                top,
                                bottom: top + size,
                            },
                            bounds.scale(6),
                            color,
                            None,
                        );
                    }
                }
                let _ = EndPaint(window, &paint);
            }
            WM_LBUTTONDOWN => {
                let Some(bounds) = Geometry::of(window) else {
                    return LRESULT(0);
                };
                let state = range(preview);
                if state.max == 0 {
                    return LRESULT(0);
                }
                let (top, size, travel) = thumb(&state, &bounds);
                let _ = SetFocus(Some(window));
                if y >= top && y < top + size && travel > 0 {
                    DRAG.with(|drag| {
                        drag.set(Some((window, y - top + bounds.scale(3), travel, state.max)))
                    });
                    SetCapture(window);
                } else {
                    let next = if y < top {
                        state.start.saturating_sub(state.page)
                    } else {
                        state.start.saturating_add(state.page).min(state.max)
                    };
                    set(preview, next);
                }
                refresh(window);
            }
            WM_MOUSEMOVE if GetCapture() == window => {
                if let Some((_, grab, travel, max)) = DRAG.with(Cell::get) {
                    let location = (y - grab).clamp(0, travel) as u64;
                    set(
                        preview,
                        ((location * max as u64 + travel as u64 / 2) / travel as u64) as usize,
                    );
                    refresh(window);
                }
            }
            WM_LBUTTONUP | WM_CANCELMODE => {
                if GetCapture() == window {
                    let _ = ReleaseCapture();
                }
                refresh(window);
            }
            WM_CAPTURECHANGED => {
                DRAG.with(|drag| {
                    if drag.get().is_some_and(|entry| entry.0 == window) {
                        drag.set(None);
                    }
                });
                refresh(window);
            }
            WM_MOUSEWHEEL => {
                if preview {
                    app::wheel((wparam.0 >> 16) as i16);
                } else {
                    let host = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window.editor));
                    if let Some(editor) = host {
                        let _ = SendMessageW(editor, msg, Some(wparam), Some(lparam));
                    }
                }
            }
            WM_KEYDOWN if matches!(wparam.0, 0x21..=0x24 | 0x26 | 0x28) => {
                key(preview, wparam.0);
                refresh(window);
            }
            WM_SETFOCUS | WM_KILLFOCUS | WM_SIZE => refresh(window),
            WM_ERASEBKGND => return LRESULT(1),
            _ => return DefWindowProcW(window, msg, wparam, lparam),
        }
    }
    LRESULT(0)
}
