//! The native command menu and shared per-monitor UI fonts.

use std::cell::RefCell;

use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::*,
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

use crate::appearance;

struct Fonts {
    dpi: i32,
    normal: HFONT,
    theme_label: HFONT,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.normal.into());
            let _ = DeleteObject(self.theme_label.into());
        }
    }
}

thread_local! {
    static FONTS: RefCell<Vec<Fonts>> = const { RefCell::new(Vec::new()) };
}

fn dpi(window: HWND) -> i32 {
    unsafe { GetDpiForWindow(window) }.max(96) as i32
}

pub fn font(window: HWND) -> HGDIOBJ {
    cached_font(window, |entry| entry.normal)
}

pub fn theme_label_font(window: HWND) -> HGDIOBJ {
    cached_font(window, |entry| entry.theme_label)
}

fn cached_font(window: HWND, select: impl FnOnce(&Fonts) -> HFONT) -> HGDIOBJ {
    let dpi = dpi(window);
    FONTS.with_borrow_mut(|fonts| {
        if !fonts.iter().any(|entry| entry.dpi == dpi) {
            fonts.push(Fonts {
                dpi,
                normal: appearance::interface_font(dpi, 14),
                theme_label: appearance::interface_font(dpi, 16),
            });
        }
        let entry = fonts
            .iter()
            .find(|entry| entry.dpi == dpi)
            .expect("DPI font initialized");
        let font = select(entry);
        if font.is_invalid() {
            unsafe { GetStockObject(DEFAULT_GUI_FONT) }
        } else {
            font.into()
        }
    })
}

pub fn show_menu(window: HWND, menu: HMENU, anchor: HWND, section: Option<i32>) -> Option<usize> {
    let mut bounds = RECT::default();
    unsafe {
        GetWindowRect(anchor, &mut bounds).ok()?;
        let active = section.map_or(menu, |section| GetSubMenu(menu, section));
        if active.0.is_null() {
            return None;
        }
        let command = TrackPopupMenu(
            active,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_TOPALIGN,
            bounds.left,
            bounds.bottom + 4,
            None,
            window,
            None,
        )
        .0;
        (command > 0).then_some(command as usize)
    }
}

pub fn footer_line(dc: HDC, area: RECT, footer_height: i32, inset: i32) {
    let edge = RECT {
        left: inset,
        right: area.right - inset,
        top: area.bottom - footer_height,
        bottom: area.bottom - footer_height + 1,
    };
    appearance::fill(dc, &edge, appearance::current().quiet_border());
}

pub fn style_tips(tips: HWND, owner: HWND, area: &crate::Geometry) {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::Controls::*,
    };
    let colors = crate::appearance::current();
    let margin = RECT {
        left: area.scale(7),
        right: area.scale(7),
        top: area.scale(4),
        bottom: area.scale(4),
    };
    unsafe {
        let font = crate::chrome::font(owner);
        SendMessageW(tips, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
        SendMessageW(
            tips,
            TTM_SETMARGIN,
            None,
            Some(LPARAM(&margin as *const _ as isize)),
        );
        for (msg, color) in [
            (TTM_SETTIPBKCOLOR, colors.chrome),
            (TTM_SETTIPTEXTCOLOR, colors.ink),
        ] {
            SendMessageW(tips, msg, Some(WPARAM(color.rgb().0 as usize)), None);
        }
        popup_border(tips);
    }
}

pub fn popup_border(window: HWND) {
    use windows::Win32::Graphics::Dwm::*;
    let colors = appearance::current();
    unsafe {
        for (attr, value) in [
            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL.0 as u32),
            (DWMWA_BORDER_COLOR, colors.border.rgb().0),
        ] {
            let _ = DwmSetWindowAttribute(window, attr, (&raw const value).cast(), 4);
        }
    }
}
