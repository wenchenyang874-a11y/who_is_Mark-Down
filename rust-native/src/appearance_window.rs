//! The modeless native appearance window and its unapplied choices.

use std::{cell::RefCell, collections::HashSet, ffi::OsStr};

use windows::{
    Win32::{
        Foundation::{ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
                IDWriteLocalizedStrings,
            },
            Gdi::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{
                COMBOBOXINFO, DRAWITEMSTRUCT, EM_SETLIMITTEXT, GetComboBoxInfo, SetScrollInfo,
            },
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, Error, PCWSTR, Result, w},
};

use crate::{
    app,
    appearance::{self, Appearance, Font, Theme},
    chrome, fonts, wide,
};

const CLASS: PCWSTR = w!("WimdAppearance");
const EDITOR_FONT: usize = 402;
const PREVIEW_FONT: usize = 403;
const EDITOR_SIZE: usize = 404;
const PREVIEW_SIZE: usize = 405;
const STATUS: usize = 406;
const APPLY: usize = 407;
const SAVE: usize = 1;
const CANCEL: usize = 2;
const THEME_TITLE: usize = 410;
const FONT_TITLE: usize = 411;
const EDITOR_LABEL: usize = 412;
const PREVIEW_LABEL: usize = 413;
const EDITOR_UNIT: usize = 414;
const PREVIEW_UNIT: usize = 415;
const LICENSE: usize = 416;
const FIRST_CARD: usize = 450;
const FIELDS: [usize; 8] = [
    EDITOR_FONT,
    PREVIEW_FONT,
    EDITOR_SIZE,
    PREVIEW_SIZE,
    APPLY,
    SAVE,
    CANCEL,
    LICENSE,
];

#[derive(Clone)]
struct FontChoice {
    key: String,
    label: String,
    search: String,
}

impl FontChoice {
    fn new(key: &str, label: String, aliases: &str) -> Self {
        let search = format!("{label} {key} {aliases}").to_lowercase();
        Self {
            key: key.into(),
            label,
            search,
        }
    }
}

struct State {
    window: HWND,
    theme: Theme,
    fonts: Vec<FontChoice>,
    pending: bool,
    scroll: i32,
    syncing: bool,
}

thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

pub fn show(owner: HWND, draft: Appearance) -> Result<()> {
    if let Some(window) = window() {
        unsafe {
            let _ = SetForegroundWindow(window);
        }
        return Ok(());
    }
    let mut choices = fonts::BUNDLED
        .iter()
        .map(|font| FontChoice::new(font.id, format!("{}（内置）", font.label), font.family))
        .collect::<Vec<_>>();
    match system_fonts() {
        Ok(fonts) => choices.extend(fonts),
        Err(error) => app::log_event(
            "appearance_font_list_failed",
            serde_json::json!({"hresult": error.code().0}),
        ),
    }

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
        let dpi = dpi(owner);
        let monitor = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut anchor = RECT::default();
        let _ = GetWindowRect(owner, &mut anchor);
        let centered = GetMonitorInfoW(monitor, &mut info).as_bool();
        let mut width = px(744, dpi);
        let mut height = px(526, dpi);
        let (x, y) = if centered {
            let work = info.rcWork;
            width = width.min(work.right - work.left);
            height = height.min(work.bottom - work.top);
            (
                ((anchor.left + anchor.right - width) / 2).clamp(work.left, work.right - width),
                ((anchor.top + anchor.bottom - height) / 2).clamp(work.top, work.bottom - height),
            )
        } else {
            (CW_USEDEFAULT, CW_USEDEFAULT)
        };
        let window = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            CLASS,
            w!("WIMD 外观设置"),
            WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_CLIPCHILDREN | WS_VSCROLL,
            x,
            y,
            width,
            height,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        )?;
        let icon = GetClassLongPtrW(owner, GCLP_HICON);
        if icon != 0 {
            SendMessageW(
                window,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(icon as isize)),
            );
        }
        let child = |class, title, id, style| {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                title,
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
                (THEME_TITLE, w!("主题")),
                (FONT_TITLE, w!("字体")),
                (EDITOR_LABEL, w!("编辑区")),
                (PREVIEW_LABEL, w!("预览区")),
                (EDITOR_UNIT, w!("pt")),
                (PREVIEW_UNIT, w!("pt")),
                (STATUS, PCWSTR::null()),
            ] {
                child(w!("STATIC"), title, id, WINDOW_STYLE(0))?;
            }
            for (index, theme) in Theme::ALL.into_iter().enumerate() {
                let label = wide(OsStr::new(theme.label()));
                let item = child(
                    w!("BUTTON"),
                    PCWSTR(label.as_ptr()),
                    FIRST_CARD + index,
                    appearance::BUTTON,
                )?;
                appearance::watch_button(item);
            }
            for (face, size) in [(EDITOR_FONT, EDITOR_SIZE), (PREVIEW_FONT, PREVIEW_SIZE)] {
                let combo = child(
                    w!("COMBOBOX"),
                    PCWSTR::null(),
                    face,
                    WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE((CBS_DROPDOWN | CBS_AUTOHSCROLL) as u32),
                )?;
                SendMessageW(combo, CB_LIMITTEXT, Some(WPARAM(128)), None);
                let input = child(
                    w!("EDIT"),
                    PCWSTR::null(),
                    size,
                    WS_TABSTOP | WS_BORDER | WINDOW_STYLE((ES_NUMBER | ES_RIGHT) as u32),
                )?;
                SendMessageW(input, EM_SETLIMITTEXT, Some(WPARAM(2)), None);
            }
            for (id, title) in [
                (LICENSE, w!("字体许可")),
                (APPLY, w!("应用")),
                (SAVE, w!("保存")),
                (CANCEL, w!("取消")),
            ] {
                let button = child(w!("BUTTON"), title, id, appearance::BUTTON)?;
                appearance::watch_button(button);
            }
            Ok::<(), Error>(())
        })();
        if let Err(error) = controls {
            let _ = DestroyWindow(window);
            return Err(error);
        }
        STATE.with_borrow_mut(|slot| {
            *slot = Some(State {
                window,
                theme: draft.theme,
                fonts: choices,
                pending: false,
                scroll: 0,
                syncing: false,
            })
        });
        apply_fonts(window);
        sync(window, &draft);
        layout(window);
        appearance::window_frame(window);
        let _ = ShowWindow(window, SW_SHOW);
        if let Some(card) = card_id(draft.theme).and_then(|id| item(window, id)) {
            let _ = SetFocus(Some(card));
        }
        Ok(())
    }
}

fn window() -> Option<HWND> {
    STATE.with_borrow(|slot| slot.as_ref().map(|state| state.window))
}
fn dpi(window: HWND) -> i32 {
    unsafe { GetDpiForWindow(window) }.max(96) as i32
}
fn px(dips: i32, dpi: i32) -> i32 {
    dips * dpi / 96
}

fn item(window: HWND, id: usize) -> Option<HWND> {
    unsafe { GetDlgItem(Some(window), id as i32) }.ok()
}

fn text(control: HWND, value: &str) {
    let value = wide(OsStr::new(value));
    let _ = unsafe { SetWindowTextW(control, PCWSTR(value.as_ptr())) };
}

fn status(window: HWND, message: &str) {
    if let Some(control) = item(window, STATUS) {
        text(control, message);
    }
}

fn card_id(theme: Theme) -> Option<usize> {
    Theme::ALL
        .iter()
        .position(|value| *value == theme)
        .map(|index| FIRST_CARD + index)
}

fn card(id: usize) -> Option<Theme> {
    id.checked_sub(FIRST_CARD)
        .and_then(|index| Theme::ALL.get(index))
        .copied()
}

fn set_theme(window: HWND, theme: Theme) {
    let old = STATE.with_borrow_mut(|slot| {
        let state = slot.as_mut()?;
        Some(std::mem::replace(&mut state.theme, theme))
    });
    for id in old.into_iter().chain([theme]).filter_map(card_id) {
        if let Some(control) = item(window, id) {
            unsafe {
                let _ = InvalidateRect(Some(control), None, false);
            }
        }
    }
}

fn apply_fonts(window: HWND) {
    let normal = chrome::font(window, false);
    let strong = chrome::font(window, true);
    for id in FIELDS
        .into_iter()
        .chain([
            THEME_TITLE,
            FONT_TITLE,
            EDITOR_LABEL,
            PREVIEW_LABEL,
            EDITOR_UNIT,
            PREVIEW_UNIT,
            STATUS,
        ])
        .chain(FIRST_CARD..FIRST_CARD + Theme::ALL.len())
    {
        if let Some(control) = item(window, id) {
            let font = if matches!(id, THEME_TITLE | FONT_TITLE) || card(id).is_some() {
                strong
            } else {
                normal
            };
            unsafe {
                SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
            }
        }
    }
}

fn client(window: HWND) -> RECT {
    let mut bounds = RECT::default();
    let _ = unsafe { GetClientRect(window, &mut bounds) };
    bounds
}

fn columns(width: i32, dpi: i32) -> usize {
    if width >= px(590, dpi) { 3 } else { 2 }
}

fn layout(window: HWND) {
    let dpi = dpi(window);
    let area = client(window);
    let width = area.right * 96 / dpi;
    let margin = 24;
    let gap = 10;
    let columns = columns(area.right, dpi) as i32;
    let card_width = ((width - 2 * margin - (columns - 1) * gap) / columns).max(100);
    let rows = (Theme::ALL.len() as i32 + columns - 1) / columns;
    let font_y = 54 + rows * 61 + 19;
    let footer = font_y + 157;
    let height = px(footer + 60, dpi);
    let offset = STATE.with_borrow_mut(|slot| {
        let state = slot.as_mut()?;
        state.scroll = state.scroll.clamp(0, (height - area.bottom).max(0));
        Some(state.scroll)
    });
    let Some(offset) = offset else {
        return;
    };
    let scroll = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
        nMin: 0,
        nMax: height - 1,
        nPage: area.bottom.max(0) as u32,
        nPos: offset,
        nTrackPos: 0,
    };
    unsafe {
        SetScrollInfo(window, SB_VERT, &scroll, true);
    }
    let put = |id, x, y, width, height| {
        if let Some(control) = item(window, id) {
            unsafe {
                let _ = MoveWindow(
                    control,
                    px(x, dpi),
                    px(y, dpi) - offset,
                    px(width, dpi),
                    px(height, dpi),
                    true,
                );
            }
        }
    };
    put(THEME_TITLE, margin, 21, 92, 22);
    for index in 0..Theme::ALL.len() as i32 {
        put(
            FIRST_CARD + index as usize,
            margin + (index % columns) * (card_width + gap),
            54 + (index / columns) * 61,
            card_width,
            51,
        );
    }
    put(FONT_TITLE, margin, font_y, 99, 24);
    put(LICENSE, width - margin - 84, font_y - 2, 84, 27);
    let size_x = width - margin - 72;
    for (row, label, combo, size, unit) in [
        (0, EDITOR_LABEL, EDITOR_FONT, EDITOR_SIZE, EDITOR_UNIT),
        (1, PREVIEW_LABEL, PREVIEW_FONT, PREVIEW_SIZE, PREVIEW_UNIT),
    ] {
        let y = font_y + 34 + row * 39;
        put(label, margin, y + 4, 61, 20);
        put(combo, margin + 64, y, (size_x - margin - 77).max(90), 218);
        if let Some(combo) = item(window, combo) {
            unsafe {
                SendMessageW(
                    combo,
                    CB_SETDROPPEDWIDTH,
                    Some(WPARAM(px((size_x - margin - 77).max(180), dpi) as usize)),
                    None,
                );
            }
        }
        put(size, size_x, y, 43, 24);
        put(unit, size_x + 51, y + 4, 20, 20);
    }
    put(
        STATUS,
        margin,
        footer - 34,
        (width - 2 * margin).max(80),
        27,
    );
    for (n, id) in [CANCEL, SAVE, APPLY].into_iter().enumerate() {
        put(id, width - margin - 82 - n as i32 * 91, footer, 82, 33);
    }
}

fn scroll_by(window: HWND, delta: i32) {
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.scroll = state.scroll.saturating_add(delta);
        }
    });
    layout(window);
}

fn sync(window: HWND, draft: &Appearance) {
    set_theme(window, draft.theme);
    for (id, value) in [
        (EDITOR_SIZE, draft.editor.points),
        (PREVIEW_SIZE, draft.preview.points),
    ] {
        if let Some(control) = item(window, id) {
            text(control, &value.to_string());
        }
    }
    for (id, font) in [(EDITOR_FONT, &draft.editor), (PREVIEW_FONT, &draft.preview)] {
        let selection = STATE.with_borrow_mut(|slot| {
            let state = slot.as_mut()?;
            if let Some(index) = state
                .fonts
                .iter()
                .position(|choice| choice.key == font.family)
            {
                return Some(index);
            }
            state
                .fonts
                .push(FontChoice::new(&font.family, font.family.clone(), ""));
            Some(state.fonts.len() - 1)
        });
        update_combo(window, id, "", selection);
    }
}

fn system_fonts() -> Result<Vec<FontChoice>> {
    let mut fonts = Vec::new();
    let mut seen = HashSet::new();
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut collection = None;
        factory.GetSystemFontCollection(&mut collection, true)?;
        if let Some(collection) = collection {
            for family in 0..collection.GetFontFamilyCount() {
                let names = collection.GetFontFamily(family)?.GetFamilyNames()?;
                let mut labels = Vec::new();
                for locale in [w!("en-US"), w!("zh-CN")] {
                    let mut index = 0;
                    let mut found = BOOL::default();
                    names.FindLocaleName(locale, &mut index, &mut found)?;
                    if found.as_bool()
                        && let Some(name) = font_name(&names, index)?
                        && !labels.contains(&name)
                    {
                        labels.push(name);
                    }
                }
                if labels.is_empty()
                    && names.GetCount() > 0
                    && let Some(name) = font_name(&names, 0)?
                {
                    labels.push(name);
                }
                if let Some(key) = labels.first()
                    && seen.insert(key.to_lowercase())
                {
                    let label = if labels.len() == 2 {
                        format!("{} · {}", labels[1], labels[0])
                    } else {
                        key.clone()
                    };
                    fonts.push(FontChoice::new(key, label, ""));
                }
            }
        }
    }
    fonts.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(fonts)
}

fn font_name(names: &IDWriteLocalizedStrings, index: u32) -> Result<Option<String>> {
    unsafe {
        let length = names.GetStringLength(index)? as usize;
        if !(1..=31).contains(&length) {
            return Ok(None);
        }
        let mut buffer = [0_u16; 32];
        names.GetString(index, &mut buffer)?;
        Ok(Some(String::from_utf16_lossy(&buffer[..length])))
    }
}

fn update_combo(window: HWND, id: usize, query: &str, choice: Option<usize>) {
    let Some(combo) = item(window, id) else {
        return;
    };
    let pattern = query.trim().to_lowercase();
    let list = STATE.with_borrow_mut(|slot| {
        let state = slot.as_mut()?;
        if state.syncing || state.pending {
            return None;
        }
        state.syncing = true;
        Some(
            state
                .fonts
                .iter()
                .enumerate()
                .filter(|(_, font)| font.search.contains(&pattern))
                .map(|(i, font)| (i, font.label.clone()))
                .collect::<Vec<_>>(),
        )
    });
    let Some(list) = list else {
        return;
    };
    unsafe {
        let selection = SendMessageW(combo, CB_GETEDITSEL, None, None);
        SendMessageW(combo, CB_RESETCONTENT, None, None);
        let mut selected = None;
        let open = choice.is_none() && !query.is_empty() && !list.is_empty();
        for (index, label) in list {
            let label = wide(OsStr::new(&label));
            let added = SendMessageW(
                combo,
                CB_ADDSTRING,
                None,
                Some(LPARAM(label.as_ptr() as isize)),
            )
            .0;
            if added >= 0 {
                SendMessageW(
                    combo,
                    CB_SETITEMDATA,
                    Some(WPARAM(added as usize)),
                    Some(LPARAM(index as isize)),
                );
                if Some(index) == choice {
                    selected = Some(added as usize);
                }
            }
        }
        if let Some(index) = selected {
            SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(index)), None);
        } else {
            if open {
                SendMessageW(combo, CB_SHOWDROPDOWN, Some(WPARAM(1)), None);
            }
            text(combo, query);
            if selection.0 >= 0 {
                SendMessageW(combo, CB_SETEDITSEL, None, Some(LPARAM(selection.0)));
            }
        }
    }
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.syncing = false;
        }
    });
}

fn selected_font(window: HWND, id: usize) -> Option<String> {
    let combo = item(window, id)?;
    unsafe {
        let index = SendMessageW(combo, CB_GETCURSEL, None, None).0;
        if index < 0 {
            return None;
        }
        let key = SendMessageW(combo, CB_GETITEMDATA, Some(WPARAM(index as usize)), None).0;
        if key < 0 {
            return None;
        }
        STATE.with_borrow(|slot| Some(slot.as_ref()?.fonts.get(key as usize)?.key.clone()))
    }
}

fn read_text(control: HWND) -> String {
    let mut buffer = [0_u16; 129];
    let count = unsafe { GetWindowTextW(control, &mut buffer) }.max(0) as usize;
    String::from_utf16_lossy(&buffer[..count])
}

fn submit(window: HWND, close: bool) {
    let theme = STATE.with_borrow(|slot| {
        slot.as_ref()
            .filter(|state| !state.pending)
            .map(|state| state.theme)
    });
    let Some(theme) = theme else {
        return;
    };
    let mut draft = Appearance {
        theme,
        ..Default::default()
    };
    for (font, faces, size) in [
        (&mut draft.editor, EDITOR_FONT, EDITOR_SIZE),
        (&mut draft.preview, PREVIEW_FONT, PREVIEW_SIZE),
    ] {
        let Some(family) = selected_font(window, faces) else {
            status(window, "请从匹配列表选择字体。");
            if let Some(combo) = item(window, faces) {
                let _ = unsafe { SetFocus(Some(combo)) };
            }
            return;
        };
        let Some(control) = item(window, size) else {
            return;
        };
        let points = read_text(control)
            .parse::<u16>()
            .ok()
            .filter(|pt| (8..=48).contains(pt));
        let Some(points) = points else {
            status(window, "请输入 8 到 48 之间的整数字号。");
            let _ = unsafe { SetFocus(Some(control)) };
            return;
        };
        *font = Font { family, points };
    }
    if app::request_appearance(draft, close) {
        STATE.with_borrow_mut(|slot| {
            if let Some(state) = slot.as_mut() {
                state.pending = true;
            }
        });
        enabled(window, false);
        status(window, "正在应用外观…");
    } else {
        status(window, "当前设置目录不可用。");
    }
}

fn enabled(window: HWND, enabled: bool) {
    for id in FIELDS
        .into_iter()
        .chain(FIRST_CARD..FIRST_CARD + Theme::ALL.len())
    {
        if let Some(control) = item(window, id) {
            let _ = unsafe { EnableWindow(control, enabled) };
        }
    }
}

pub fn completed(value: Option<Appearance>, close: bool) {
    let Some(window) = window() else {
        return;
    };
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
        status(window, "外观已应用。");
    } else {
        status(window, "无法保存外观，请查看诊断日志后重试。");
    }
    enabled(window, true);
    if let Some(button) = item(window, if close { SAVE } else { APPLY }) {
        let _ = unsafe { SetFocus(Some(button)) };
    }
}

fn license(window: HWND) {
    let file = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("fonts").join("README.md")));
    if let Some(file) = file.filter(|file| file.is_file()) {
        let target = wide(file.as_os_str());
        let result = unsafe {
            windows::Win32::UI::Shell::ShellExecuteW(
                Some(window),
                w!("open"),
                PCWSTR(target.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as usize > 32 {
            return;
        }
    }
    status(window, "无法打开随包字体许可说明。");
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

fn reveal(window: HWND) {
    let control = unsafe { GetFocus() };
    if !unsafe { IsChild(window, control).as_bool() } {
        return;
    }
    let client = client(window);
    let mut target = RECT::default();
    let mut origin = windows::Win32::Foundation::POINT::default();
    unsafe {
        if GetWindowRect(control, &mut target).is_err()
            || !ClientToScreen(window, &mut origin).as_bool()
        {
            return;
        }
    }
    if target.top < origin.y {
        scroll_by(window, target.top - origin.y - 6);
    }
    if target.bottom > origin.y + client.bottom {
        scroll_by(window, target.bottom - origin.y - client.bottom + 6);
    }
}

pub fn message(message: &MSG) -> bool {
    let Some(window) = window() else {
        return false;
    };
    if message.hwnd != window && !unsafe { IsChild(window, message.hwnd).as_bool() } {
        return false;
    }
    let id = unsafe { GetDlgCtrlID(message.hwnd) };
    if message.message == WM_KEYDOWN && card(id as usize).is_some() {
        let columns = columns(client(window).right, dpi(window)) as isize;
        let delta = match message.wParam.0 {
            0x25 => -1,
            0x26 => -columns,
            0x27 => 1,
            0x28 => columns,
            _ => 0,
        };
        if delta != 0 {
            let index = (id as isize - FIRST_CARD as isize + delta)
                .rem_euclid(Theme::ALL.len() as isize) as usize;
            set_theme(window, Theme::ALL[index]);
            if let Some(button) = item(window, FIRST_CARD + index) {
                let _ = unsafe { SetFocus(Some(button)) };
            }
            reveal(window);
            return true;
        }
    }
    let handled = unsafe { IsDialogMessageW(window, message).as_bool() };
    if handled && message.message == WM_KEYDOWN && message.wParam.0 == 9 {
        reveal(window);
    }
    handled
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_DRAWITEM => {
                if lparam.0 == 0 {
                    return LRESULT(0);
                }
                let draw = &*(lparam.0 as *const DRAWITEMSTRUCT);
                if let Some(theme) = card(draw.CtlID as usize) {
                    let selected = STATE.with_borrow(|slot| {
                        slot.as_ref().is_some_and(|state| state.theme == theme)
                    });
                    return appearance::paint_theme_card(lparam, theme, selected);
                }
                return appearance::paint_button(lparam);
            }
            WM_ERASEBKGND => {
                FillRect(
                    HDC(wparam.0 as *mut _),
                    &client(window),
                    appearance::brush(false),
                );
                return LRESULT(1);
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                return appearance::control_color(
                    HDC(wparam.0 as *mut _),
                    message != WM_CTLCOLORSTATIC,
                );
            }
            WM_SIZE => layout(window),
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                info.ptMinTrackSize.x = px(420, dpi(window));
                info.ptMinTrackSize.y = px(300, dpi(window));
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
                apply_fonts(window);
                layout(window);
            }
            WM_VSCROLL if lparam.0 == 0 => {
                let step = px(38, dpi(window));
                let advance = match SCROLLBAR_COMMAND(wparam.0 as u16 as i32) {
                    SB_LINEUP => -step,
                    SB_LINEDOWN => step,
                    SB_PAGEUP => -client(window).bottom,
                    SB_PAGEDOWN => client(window).bottom,
                    SB_THUMBTRACK | SB_THUMBPOSITION => {
                        let mut info = SCROLLINFO {
                            cbSize: size_of::<SCROLLINFO>() as u32,
                            fMask: SIF_TRACKPOS | SIF_POS,
                            ..Default::default()
                        };
                        let _ = GetScrollInfo(window, SB_VERT, &mut info);
                        info.nTrackPos - info.nPos
                    }
                    _ => 0,
                };
                scroll_by(window, advance);
            }
            WM_MOUSEWHEEL => scroll_by(
                window,
                -i32::from((wparam.0 >> 16) as i16) * px(42, dpi(window)) / 120,
            ),
            WM_COMMAND => {
                let id = wparam.0 & 0xffff;
                if matches!(id, EDITOR_FONT | PREVIEW_FONT)
                    && (wparam.0 >> 16) as u32 == CBN_EDITCHANGE
                    && let Some(combo) = item(window, id)
                {
                    let mut info = COMBOBOXINFO {
                        cbSize: size_of::<COMBOBOXINFO>() as u32,
                        ..Default::default()
                    };
                    if GetComboBoxInfo(combo, &mut info).is_err()
                        || !crate::editor::composing(info.hwndItem)
                    {
                        update_combo(window, id, &read_text(combo), None);
                    }
                } else if let Some(theme) = card(id) {
                    set_theme(window, theme);
                } else {
                    match id {
                        APPLY => submit(window, false),
                        SAVE => submit(window, true),
                        LICENSE => license(window),
                        CANCEL => {
                            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                        _ => (),
                    }
                }
            }
            WM_CLOSE => {
                if !STATE.with_borrow(|slot| slot.as_ref().is_some_and(|state| state.pending)) {
                    let _ = DestroyWindow(window);
                }
            }
            WM_DESTROY => {
                STATE.with_borrow_mut(Option::take);
            }
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}
