//! Native modeless appearance settings. The draft belongs to this window.

use std::{cell::RefCell, collections::BTreeSet, ffi::OsStr};

use windows::{
    Win32::{
        Foundation::{ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{
            DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory},
            Gdi::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::EM_SETLIMITTEXT, HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, Error, PCWSTR, Result, w},
};

use crate::{
    app,
    appearance::{self, Appearance, Font, Theme},
    wide,
};

const CLASS: PCWSTR = w!("WimdAppearance");
const THEME: usize = 401;
const EDITOR_FONT: usize = 402;
const PREVIEW_FONT: usize = 403;
const EDITOR_SIZE: usize = 404;
const PREVIEW_SIZE: usize = 405;
const STATUS: usize = 406;
const APPLY: usize = 407;
const SAVE: usize = 1;
const CANCEL: usize = 2;
const FIELDS: [usize; 8] = [
    THEME,
    EDITOR_FONT,
    PREVIEW_FONT,
    EDITOR_SIZE,
    PREVIEW_SIZE,
    APPLY,
    SAVE,
    CANCEL,
];

struct State {
    window: HWND,
    pending: bool,
    font: HFONT,
}

thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

pub fn show(owner: HWND, draft: Appearance) -> Result<()> {
    if let Some(window) = window() {
        unsafe {
            let _ = SetForegroundWindow(window);
        }
        return Ok(());
    }
    let fonts = match system_fonts() {
        Ok(fonts) => fonts,
        Err(error) => {
            app::log_event(
                "appearance_font_list_failed",
                serde_json::json!({"hresult": error.code().0}),
            );
            BTreeSet::new()
        }
    };
    unsafe {
        let instance = GetModuleHandleW(None)?;
        if RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        }) == 0
        {
            let error = Error::from_thread();
            if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(error);
            }
        }
        let dpi = GetDpiForWindow(owner).max(96) as i32;
        let window = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            CLASS,
            w!("WIMD 外观设置"),
            WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            528 * dpi / 96,
            314 * dpi / 96,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        )?;
        let create = |class, name, id, style| {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                name,
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                1,
                1,
                Some(window),
                Some(HMENU(id as *mut _)),
                Some(instance.into()),
                None,
            )
        };
        let controls = (|| {
            for (id, title) in [
                (410, w!("主题")),
                (411, w!("编辑区字体")),
                (412, w!("预览区字体")),
                (413, w!("字号 (pt)")),
                (414, w!("字号 (pt)")),
                (STATUS, PCWSTR::null()),
            ] {
                create(w!("STATIC"), title, id, WINDOW_STYLE(0))?;
            }
            let combo = create(
                w!("COMBOBOX"),
                w!("主题"),
                THEME,
                WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
            )?;
            for title in [w!("跟随 Windows"), w!("浅色"), w!("深色")] {
                SendMessageW(
                    combo,
                    CB_ADDSTRING,
                    None,
                    Some(LPARAM(title.as_ptr() as isize)),
                );
            }
            for (font, size) in [(EDITOR_FONT, EDITOR_SIZE), (PREVIEW_FONT, PREVIEW_SIZE)] {
                let combo = create(
                    w!("COMBOBOX"),
                    PCWSTR::null(),
                    font,
                    WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
                )?;
                for name in &fonts {
                    let name = wide(OsStr::new(name));
                    SendMessageW(
                        combo,
                        CB_ADDSTRING,
                        None,
                        Some(LPARAM(name.as_ptr() as isize)),
                    );
                }
                let edit = create(
                    w!("EDIT"),
                    PCWSTR::null(),
                    size,
                    WS_TABSTOP | WS_BORDER | WINDOW_STYLE((ES_NUMBER | ES_RIGHT) as u32),
                )?;
                SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(2)), None);
            }
            for (id, title) in [
                (APPLY, w!("应用")),
                (SAVE, w!("保存")),
                (CANCEL, w!("取消")),
            ] {
                create(w!("BUTTON"), title, id, appearance::BUTTON)?;
            }
            Ok(())
        })();
        if let Err(error) = controls {
            let _ = DestroyWindow(window);
            return Err(error);
        }
        STATE.with_borrow_mut(|slot| {
            *slot = Some(State {
                window,
                pending: false,
                font: HFONT::default(),
            })
        });
        sync(window, &draft);
        rearrange(window);
        appearance::window_frame(window);
        let _ = ShowWindow(window, SW_SHOW);
        if let Ok(combo) = item(window, THEME) {
            let _ = SetFocus(Some(combo));
        }
        Ok(())
    }
}

fn window() -> Option<HWND> {
    STATE.with_borrow(|slot| slot.as_ref().map(|state| state.window))
}

fn item(window: HWND, id: usize) -> Result<HWND> {
    unsafe { GetDlgItem(Some(window), id as i32) }
}

fn text(window: HWND, id: usize, text: &str) {
    if let Ok(control) = item(window, id) {
        let value = wide(OsStr::new(text));
        let _ = unsafe { SetWindowTextW(control, PCWSTR(value.as_ptr())) };
    }
}

fn rearrange(window: HWND) {
    let dpi = unsafe { GetDpiForWindow(window) }.max(96) as i32;
    let px = |n| n * dpi / 96;
    let font = unsafe {
        CreateFontW(
            -px(15),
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
            w!("Microsoft YaHei UI"),
        )
    };
    for (id, x, y, width, height) in [
        (410, 22, 28, 110, 22),
        (THEME, 142, 23, 336, 125),
        (411, 22, 76, 110, 22),
        (EDITOR_FONT, 142, 70, 224, 200),
        (413, 380, 76, 57, 22),
        (EDITOR_SIZE, 437, 72, 41, 28),
        (412, 22, 124, 110, 22),
        (PREVIEW_FONT, 142, 118, 224, 200),
        (414, 380, 124, 57, 22),
        (PREVIEW_SIZE, 437, 120, 41, 28),
        (STATUS, 22, 166, 456, 32),
        (APPLY, 214, 221, 82, 34),
        (SAVE, 305, 221, 82, 34),
        (CANCEL, 396, 221, 82, 34),
    ] {
        if let Ok(control) = item(window, id) {
            unsafe {
                if !font.is_invalid() {
                    SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
                }
                let _ = MoveWindow(control, px(x), px(y), px(width), px(height), true);
            }
        }
    }
    let old = STATE.with_borrow_mut(|slot| {
        slot.as_mut()
            .map(|state| std::mem::replace(&mut state.font, font))
    });
    if let Some(old) = old.filter(|font| !font.is_invalid()) {
        let _ = unsafe { DeleteObject(old.into()) };
    }
}

fn sync(window: HWND, draft: &Appearance) {
    if let Ok(combo) = item(window, THEME) {
        let selected = match draft.theme {
            Theme::System => 0,
            Theme::Light => 1,
            Theme::Dark => 2,
        };
        unsafe {
            SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(selected)), None);
        }
    }
    for (id, family) in [
        (EDITOR_FONT, &draft.editor.family),
        (PREVIEW_FONT, &draft.preview.family),
    ] {
        if let Ok(combo) = item(window, id) {
            let label = wide(OsStr::new(family));
            let value = LPARAM(label.as_ptr() as isize);
            unsafe {
                let entry = SendMessageW(
                    combo,
                    CB_FINDSTRINGEXACT,
                    Some(WPARAM(usize::MAX)),
                    Some(value),
                );
                let index = if entry.0 < 0 {
                    SendMessageW(combo, CB_ADDSTRING, None, Some(value))
                } else {
                    entry
                };
                SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(index.0 as usize)), None);
            }
        }
    }
    text(window, EDITOR_SIZE, &draft.editor.points.to_string());
    text(window, PREVIEW_SIZE, &draft.preview.points.to_string());
}

fn system_fonts() -> Result<BTreeSet<String>> {
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut collection = None;
        factory.GetSystemFontCollection(&mut collection, true)?;
        let mut faces = BTreeSet::new();
        if let Some(collection) = collection {
            for family in 0..collection.GetFontFamilyCount() {
                let strings = collection.GetFontFamily(family)?.GetFamilyNames()?;
                let mut found_locale = false;
                for locale in [w!("en-US"), w!("zh-CN")] {
                    let mut index = 0;
                    let mut found = BOOL::default();
                    strings.FindLocaleName(locale, &mut index, &mut found)?;
                    if found.as_bool() {
                        found_locale = true;
                        if let Some(name) = font_name(&strings, index)? {
                            faces.insert(name);
                        }
                    }
                }
                if !found_locale
                    && strings.GetCount() > 0
                    && let Some(name) = font_name(&strings, 0)?
                {
                    faces.insert(name);
                }
            }
        }
        Ok(faces)
    }
}

fn font_name(
    strings: &windows::Win32::Graphics::DirectWrite::IDWriteLocalizedStrings,
    index: u32,
) -> Result<Option<String>> {
    unsafe {
        let length = strings.GetStringLength(index)? as usize;
        if !(1..=31).contains(&length) {
            return Ok(None);
        }
        let mut buffer = [0_u16; 32];
        strings.GetString(index, &mut buffer)?;
        Ok(Some(String::from_utf16_lossy(&buffer[..length])))
    }
}

fn selected_font(window: HWND, id: usize) -> Option<String> {
    let combo = item(window, id).ok()?;
    unsafe {
        let index = SendMessageW(combo, CB_GETCURSEL, None, None).0;
        if index < 0 {
            return None;
        }
        let length = SendMessageW(combo, CB_GETLBTEXTLEN, Some(WPARAM(index as usize)), None).0;
        if !(1..=31).contains(&length) {
            return None;
        }
        let mut name = [0_u16; 32];
        let count = SendMessageW(
            combo,
            CB_GETLBTEXT,
            Some(WPARAM(index as usize)),
            Some(LPARAM(name.as_mut_ptr() as isize)),
        )
        .0;
        (count == length).then(|| String::from_utf16_lossy(&name[..length as usize]))
    }
}

fn size(window: HWND, id: usize) -> Option<u16> {
    let control = item(window, id).ok()?;
    let mut buffer = [0_u16; 4];
    let count = unsafe { GetWindowTextW(control, &mut buffer) }.max(0) as usize;
    String::from_utf16_lossy(&buffer[..count])
        .parse::<u16>()
        .ok()
        .filter(|n| (8..=48).contains(n))
}

fn submit(window: HWND, close: bool) {
    if STATE.with_borrow(|slot| slot.as_ref().is_none_or(|state| state.pending)) {
        return;
    }
    let mut draft = Appearance::default();
    for (font, faces, field) in [
        (&mut draft.editor, EDITOR_FONT, EDITOR_SIZE),
        (&mut draft.preview, PREVIEW_FONT, PREVIEW_SIZE),
    ] {
        let Some(family) = selected_font(window, faces) else {
            text(window, STATUS, "请从列表选择字体。");
            return;
        };
        let Some(points) = size(window, field) else {
            text(window, STATUS, "请输入 8 到 48 之间的整数字号。");
            if let Ok(control) = item(window, field) {
                let _ = unsafe { SetFocus(Some(control)) };
            }
            return;
        };
        *font = Font { family, points };
    }
    if let Ok(combo) = item(window, THEME) {
        draft.theme = match unsafe { SendMessageW(combo, CB_GETCURSEL, None, None).0 } {
            1 => Theme::Light,
            2 => Theme::Dark,
            _ => Theme::System,
        };
    }
    if app::request_appearance(draft, close) {
        STATE.with_borrow_mut(|slot| {
            if let Some(state) = slot.as_mut() {
                state.pending = true;
            }
        });
        enabled(window, false);
        text(window, STATUS, "正在应用外观…");
    } else {
        text(window, STATUS, "当前设置目录不可用。");
    }
}

fn enabled(window: HWND, enabled: bool) {
    for id in FIELDS {
        if let Ok(control) = item(window, id) {
            let _ = unsafe { EnableWindow(control, enabled) };
        }
    }
}

pub fn completed(value: Option<Appearance>, close: bool) {
    let Some(window) = window() else { return };
    if value.is_some() && close {
        let _ = unsafe { DestroyWindow(window) };
        return;
    }
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.pending = false;
        }
    });
    if let Some(value) = value {
        sync(window, &value);
        text(window, STATUS, "外观已应用。");
    } else {
        text(window, STATUS, "无法保存外观，请查看诊断日志后重试。");
    }
    enabled(window, true);
    if let Ok(button) = item(window, if close { SAVE } else { APPLY }) {
        let _ = unsafe { SetFocus(Some(button)) };
    }
}

pub fn recolor() {
    if let Some(window) = window() {
        appearance::window_frame(window);
        unsafe {
            let _ = RedrawWindow(
                Some(window),
                None,
                None,
                RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_ERASE,
            );
        }
    }
}

pub fn message(message: &MSG) -> bool {
    let Some(window) = window() else { return false };
    if message.hwnd != window && !unsafe { IsChild(window, message.hwnd).as_bool() } {
        return false;
    }
    unsafe { IsDialogMessageW(window, message).as_bool() }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_DRAWITEM => return appearance::paint_button(lparam),
            WM_ERASEBKGND => {
                let mut rect = RECT::default();
                if GetClientRect(window, &mut rect).is_ok() {
                    FillRect(HDC(wparam.0 as *mut _), &rect, appearance::brush(false));
                }
                return LRESULT(1);
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                return appearance::control_color(
                    HDC(wparam.0 as *mut _),
                    message != WM_CTLCOLORSTATIC,
                );
            }
            WM_DPICHANGED => {
                let area = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    window,
                    None,
                    area.left,
                    area.top,
                    area.right - area.left,
                    area.bottom - area.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                rearrange(window);
            }
            WM_COMMAND => match wparam.0 & 0xffff {
                APPLY => submit(window, false),
                SAVE => submit(window, true),
                CANCEL => {
                    let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                _ => (),
            },
            WM_CLOSE => {
                if !STATE.with_borrow(|slot| slot.as_ref().is_some_and(|state| state.pending)) {
                    let _ = DestroyWindow(window);
                }
            }
            WM_DESTROY => {
                if let Some(state) = STATE
                    .with_borrow_mut(Option::take)
                    .filter(|state| !state.font.is_invalid())
                {
                    let _ = DeleteObject(state.font.into());
                }
            }
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}
