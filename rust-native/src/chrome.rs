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
    strong: HFONT,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.normal.into());
            let _ = DeleteObject(self.strong.into());
        }
    }
}

thread_local! {
    static FONTS: RefCell<Vec<Fonts>> = const { RefCell::new(Vec::new()) };
}

fn dpi(window: HWND) -> i32 {
    unsafe { GetDpiForWindow(window) }.max(96) as i32
}

pub fn font(window: HWND, strong: bool) -> HGDIOBJ {
    let dpi = dpi(window);
    FONTS.with_borrow_mut(|fonts| {
        if !fonts.iter().any(|entry| entry.dpi == dpi) {
            fonts.push(Fonts {
                dpi,
                normal: appearance::ui_font(dpi, false),
                strong: appearance::ui_font(dpi, true),
            });
        }
        let entry = fonts
            .iter()
            .find(|entry| entry.dpi == dpi)
            .expect("DPI font initialized");
        let font = if strong { entry.strong } else { entry.normal };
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
    appearance::fill(dc, &edge, appearance::current().border);
}
