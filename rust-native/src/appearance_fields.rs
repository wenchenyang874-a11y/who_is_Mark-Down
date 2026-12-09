//! Themed drawing for editable native combo boxes and font samples.

use std::ffi::OsStr;

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::*,
        UI::{
            Controls::{
                COMBOBOXINFO, DRAWITEMSTRUCT, GetComboBoxInfo, ODS_DISABLED, ODS_SELECTED,
                WM_MOUSELEAVE,
            },
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::PCWSTR,
};

use crate::{
    appearance::{self, Font},
    chrome, chrome_paint, fonts, wide,
};

fn dpi(window: HWND) -> i32 {
    unsafe { GetDpiForWindow(window) }.max(96) as i32
}

fn info(combo: HWND) -> Option<COMBOBOXINFO> {
    let mut info = COMBOBOXINFO {
        cbSize: size_of::<COMBOBOXINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetComboBoxInfo(combo, &mut info) }.ok()?;
    Some(info)
}

pub fn style(combo: HWND, numeric: bool) {
    unsafe {
        let _ = SetWindowSubclass(combo, Some(procedure), 1, 0);
        SendMessageW(
            combo,
            CB_LIMITTEXT,
            Some(WPARAM(if numeric { 2 } else { 128 })),
            None,
        );
        if let Some(info) = info(combo) {
            let style = GetWindowLongW(info.hwndItem, GWL_STYLE) & !ES_NOHIDESEL;
            SetWindowLongW(
                info.hwndItem,
                GWL_STYLE,
                style | if numeric { ES_NUMBER } else { 0 },
            );
        }
    }
}

pub fn set_heights(combo: HWND) {
    let dpi = dpi(combo);
    unsafe {
        for (item, height) in [(usize::MAX, 29), (0, 29)] {
            SendMessageW(
                combo,
                CB_SETITEMHEIGHT,
                Some(WPARAM(item)),
                Some(LPARAM((height * dpi / 96) as isize)),
            );
        }
    }
    fit_edit(combo);
}

pub fn reset_edit_selection(combo: HWND) {
    unsafe {
        if let Some(info) = info(combo) {
            let focus = GetFocus();
            if focus != combo
                && focus != info.hwndItem
                && SendMessageW(combo, CB_GETDROPPEDSTATE, None, None).0 == 0
            {
                SendMessageW(combo, CB_SETEDITSEL, None, None);
            }
        }
    }
}

pub fn fit_edit(combo: HWND) {
    let Some(info) = info(combo) else { return };
    let mut rect = RECT::default();
    unsafe {
        if GetClientRect(combo, &mut rect).is_err() {
            return;
        }
        let dpi = dpi(combo);
        let left = 10 * dpi / 96;
        let height = (20 * dpi / 96).min(rect.bottom);
        let _ = SetWindowPos(
            info.hwndItem,
            None,
            left,
            (rect.bottom - height) / 2 + dpi / 96,
            (info.rcButton.left - left - 3 * dpi / 96).max(1),
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn field(combo: HWND, dc: HDC) {
    let Some(info) = info(combo) else { return };
    let dpi = dpi(combo);
    let px = |n| n * dpi / 96;
    let palette = appearance::current();
    let mut rect = RECT::default();
    unsafe {
        if GetClientRect(combo, &mut rect).is_err() {
            return;
        }
        let focus = GetFocus();
        let active = focus == combo || focus == info.hwndItem;
        let expanded = SendMessageW(combo, CB_GETDROPPEDSTATE, None, None).0 != 0;
        let mut point = POINT::default();
        let hover = GetCursorPos(&mut point).is_ok()
            && ScreenToClient(combo, &mut point).as_bool()
            && PtInRect(&info.rcButton, point).as_bool();
        appearance::fill(dc, &rect, palette.chrome);
        chrome_paint::rounded(
            dc,
            &rect,
            appearance::BUTTON_RADIUS,
            dpi,
            palette.editor,
            Some(if active || expanded || hover {
                palette.accent
            } else {
                palette.border
            }),
        );
        let x = (info.rcButton.left + info.rcButton.right) / 2;
        let y = (rect.top + rect.bottom) / 2;
        let direction = if expanded { -1 } else { 1 };
        let pen = CreatePen(
            PS_SOLID,
            px(1).max(1),
            if active || hover {
                palette.ink
            } else {
                palette.muted
            }
            .rgb(),
        );
        let previous = SelectObject(dc, pen.into());
        let _ = MoveToEx(dc, x - px(4), y - direction * px(2), None);
        let _ = LineTo(dc, x, y + direction * px(2));
        let _ = LineTo(dc, x + px(5), y - direction * px(2) - direction);
        SelectObject(dc, previous);
        let _ = DeleteObject(pen.into());
    }
}

unsafe extern "system" fn procedure(
    combo: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match message {
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                field(combo, BeginPaint(combo, &mut paint));
                let _ = EndPaint(combo, &paint);
                return LRESULT(0);
            }
            WM_PRINTCLIENT => {
                field(combo, HDC(wparam.0 as *mut _));
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX => {
                return appearance::control_color(HDC(wparam.0 as *mut _), true);
            }
            WM_MOUSEMOVE => {
                let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: combo,
                    dwHoverTime: 0,
                });
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(combo, Some(procedure), id);
            }
            _ => (),
        }
        let result = DefSubclassProc(combo, message, wparam, lparam);
        if matches!(
            message,
            WM_MOUSEMOVE
                | WM_MOUSELEAVE
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | CB_SHOWDROPDOWN
                | WM_COMMAND
                | WM_ENABLE
        ) {
            let _ = InvalidateRect(Some(combo), None, false);
        }
        result
    }
}

pub fn list_item(draw: &DRAWITEMSTRUCT) -> LRESULT {
    let palette = appearance::current();
    let window = draw.hwndItem;
    let selected = draw.itemState.0 & ODS_SELECTED.0 != 0;
    let disabled = draw.itemState.0 & ODS_DISABLED.0 != 0;
    unsafe {
        appearance::fill(
            draw.hDC,
            &draw.rcItem,
            if selected {
                palette.selection
            } else {
                palette.editor
            },
        );
        if draw.itemID != u32::MAX {
            let index = Some(WPARAM(draw.itemID as usize));
            let length = SendMessageW(window, CB_GETLBTEXTLEN, index, None).0;
            if length > 0 {
                let mut label = vec![0; length as usize + 1];
                SendMessageW(
                    window,
                    CB_GETLBTEXT,
                    index,
                    Some(LPARAM(label.as_mut_ptr() as isize)),
                );
                let saved = SaveDC(draw.hDC);
                SelectObject(draw.hDC, chrome::font(window, false));
                SetBkMode(draw.hDC, TRANSPARENT);
                SetTextColor(
                    draw.hDC,
                    (if disabled {
                        palette.muted
                    } else if selected {
                        palette.selected_ink
                    } else {
                        palette.ink
                    })
                    .rgb(),
                );
                let inset = 10 * dpi(window) / 96;
                let mut rect = RECT {
                    left: draw.rcItem.left + inset,
                    right: draw.rcItem.right - inset,
                    ..draw.rcItem
                };
                DrawTextW(
                    draw.hDC,
                    &mut label[..length as usize],
                    &mut rect,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                let _ = RestoreDC(draw.hDC, saved);
            }
        }
    }
    LRESULT(1)
}

pub fn sample(draw: &DRAWITEMSTRUCT, font: &Font, editor: bool) -> LRESULT {
    let palette = appearance::current();
    let dpi = dpi(draw.hwndItem);
    let px = |n| n * dpi / 96;
    let rc = draw.rcItem;
    let family = fonts::bundled(&font.family).map_or(font.family.as_str(), |font| {
        let _ = font.register_editor();
        font.family
    });
    let family = wide(OsStr::new(family));
    unsafe {
        let memory = CreateCompatibleDC(Some(draw.hDC));
        let width = rc.right - rc.left;
        let height = rc.bottom - rc.top;
        let bitmap = CreateCompatibleBitmap(draw.hDC, width, height);
        let buffered = !memory.is_invalid() && !bitmap.is_invalid();
        let dc = if buffered { memory } else { draw.hDC };
        let buffer_saved = SaveDC(dc);
        if buffered {
            SelectObject(dc, bitmap.into());
            let _ = SetViewportOrgEx(dc, -rc.left, -rc.top, None);
        }
        appearance::fill(dc, &rc, palette.chrome);
        chrome_paint::rounded(
            dc,
            &rc,
            appearance::CARD_RADIUS,
            dpi,
            if editor {
                palette.editor
            } else {
                palette.preview
            },
            Some(palette.border),
        );
        let saved = SaveDC(dc);
        let render = |text: &str, top, bottom, flags| {
            let mut rect = RECT {
                left: rc.left + px(14),
                right: rc.right - px(14),
                top: rc.top + px(top),
                bottom: rc.top + px(bottom),
            };
            DrawTextW(
                dc,
                &mut text.encode_utf16().collect::<Vec<_>>(),
                &mut rect,
                flags | DT_SINGLELINE | DT_NOPREFIX,
            );
        };
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, palette.muted.rgb());
        SelectObject(dc, chrome::font(draw.hwndItem, false));
        render(
            if editor {
                "编辑区示例"
            } else {
                "预览区示例"
            },
            10,
            32,
            DT_END_ELLIPSIS,
        );
        let sample = CreateFontW(
            -(i32::from(font.points) * dpi + 36) / 72,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            PCWSTR(family.as_ptr()),
        );
        if !sample.is_invalid() {
            SelectObject(dc, sample.into());
        }
        SetTextColor(dc, palette.ink.rgb());
        render(
            if editor {
                "中文 Aa 0123"
            } else {
                "阅读 Aa 0123"
            },
            32,
            121,
            DT_VCENTER | DT_END_ELLIPSIS,
        );
        let _ = RestoreDC(dc, saved);
        if !sample.is_invalid() {
            let _ = DeleteObject(sample.into());
        }
        if buffered {
            let _ = BitBlt(
                draw.hDC,
                rc.left,
                rc.top,
                width,
                height,
                Some(dc),
                rc.left,
                rc.top,
                SRCCOPY,
            );
        }
        let _ = RestoreDC(dc, buffer_saved);
        if !bitmap.is_invalid() {
            let _ = DeleteObject(bitmap.into());
        }
        if !memory.is_invalid() {
            let _ = DeleteDC(memory);
        }
    }
    LRESULT(1)
}
