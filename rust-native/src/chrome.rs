//! The native menu bar and shared per-monitor fonts for the main window.

use std::cell::RefCell;

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM},
    Graphics::Gdi::*,
    UI::{
        Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_NOACCEL, ODS_SELECTED, ODT_MENU},
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::*,
    },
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
    static ITEMS: RefCell<Vec<Vec<u16>>> = const { RefCell::new(Vec::new()) };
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

/// Owner drawing applies to the app's top strip. Native popups retain their
/// standard checkmarks, keyboard handling and accessible menu item names.
pub fn prepare_menu(menu: HMENU) {
    let count = unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32;
    for position in 0..count {
        let mut text = [0_u16; 80];
        let length = unsafe { GetMenuStringW(menu, position, Some(&mut text), MF_BYPOSITION) };
        if length <= 0 {
            continue;
        }
        let data = ITEMS.with_borrow_mut(|entries| {
            entries.push(text[..length as usize].to_vec());
            entries.len()
        });
        let item = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_DATA,
            fType: MFT_OWNERDRAW,
            dwItemData: data,
            ..Default::default()
        };
        let _ = unsafe { SetMenuItemInfoW(menu, position, true, &item) };
    }
}

pub fn recolor_menu(window: HWND) {
    unsafe {
        let menu = GetMenu(window);
        let info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_BACKGROUND,
            hbrBack: appearance::brush(false),
            ..Default::default()
        };
        let _ = SetMenuInfo(menu, &info);
        let _ = DrawMenuBar(window);
    }
}

pub fn measure(window: HWND, parameter: LPARAM) -> bool {
    if parameter.0 == 0 {
        return false;
    }
    let item = unsafe { &mut *(parameter.0 as *mut MEASUREITEMSTRUCT) };
    if item.CtlType != ODT_MENU || item.itemData == 0 {
        return false;
    }
    ITEMS.with_borrow(|entries| {
        let Some(label) = entries.get(item.itemData - 1) else {
            return false;
        };
        let scale = dpi(window);
        let font = font(window, false);
        unsafe {
            let dc = GetDC(None);
            let old = SelectObject(dc, font);
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, label, &mut size);
            SelectObject(dc, old);
            ReleaseDC(None, dc);
            item.itemWidth = (size.cx + 16 * scale / 96).max(40 * scale / 96) as u32;
            item.itemHeight = (28 * scale / 96) as u32;
        }
        true
    })
}

pub fn draw(window: HWND, parameter: LPARAM) -> bool {
    if parameter.0 == 0 {
        return false;
    }
    let item = unsafe { &*(parameter.0 as *const DRAWITEMSTRUCT) };
    if item.CtlType != ODT_MENU || item.itemData == 0 {
        return false;
    }
    ITEMS.with_borrow(|entries| {
        let Some(text) = entries.get(item.itemData - 1) else {
            return false;
        };
        let mut text = text.clone();
        let palette = appearance::current();
        let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
        let flags = if item.itemState.0 & ODS_NOACCEL.0 != 0 {
            DT_HIDEPREFIX
        } else {
            DRAW_TEXT_FORMAT(0)
        };
        let mut rect = item.rcItem;
        appearance::fill(
            item.hDC,
            &rect,
            if selected {
                palette.selection
            } else {
                palette.chrome
            },
        );
        unsafe {
            let saved = SaveDC(item.hDC);
            SelectObject(item.hDC, font(window, false));
            SetBkMode(item.hDC, TRANSPARENT);
            SetTextColor(
                item.hDC,
                if selected {
                    palette.selected_ink
                } else {
                    palette.ink
                }
                .rgb(),
            );
            DrawTextW(
                item.hDC,
                &mut text,
                &mut rect,
                DT_SINGLELINE | DT_CENTER | DT_VCENTER | flags,
            );
            let _ = RestoreDC(item.hDC, saved);
        }
        true
    })
}

pub fn mnemonic(wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let menu = HMENU(lparam.0 as *mut _);
    let letter = (wparam.0 as u16 as u8).to_ascii_uppercase();
    let count = unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32;
    ITEMS.with_borrow(|entries| {
        for position in 0..count {
            let mut item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_DATA,
                ..Default::default()
            };
            if unsafe { GetMenuItemInfoW(menu, position, true, &mut item) }.is_ok()
                && let Some(label) = item
                    .dwItemData
                    .checked_sub(1)
                    .and_then(|index| entries.get(index))
                && label.windows(2).any(|part| {
                    part[0] == u16::from(b'&') && (part[1] as u8).to_ascii_uppercase() == letter
                })
            {
                return Some(LRESULT(
                    ((MNC_EXECUTE as usize) << 16 | position as usize) as isize,
                ));
            }
        }
        None
    })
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
