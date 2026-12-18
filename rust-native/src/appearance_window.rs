//! The modeless native appearance window and its unapplied choices.

use std::{
    cell::RefCell,
    collections::HashSet,
    ffi::OsStr,
    time::{Duration, Instant},
};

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
                COMBOBOXINFO, DRAWITEMSTRUCT, EM_SETLIMITTEXT, GetComboBoxInfo, ODT_COMBOBOX,
                SetScrollInfo,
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
    appearance_fields, background, chrome, dialog, fonts, placement,
    repaint::text,
    wide,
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
const EDITOR_LABEL: usize = 412;
const PREVIEW_LABEL: usize = 413;
const EDITOR_UNIT: usize = 414;
const PREVIEW_UNIT: usize = 415;
const LICENSE: usize = 416;
mod backdrop;
const BG_SAMPLE: usize = 433;
const BG_SLIDER: usize = 434;
const BG_CHOOSE: usize = 417;
const BG_SCOPE: usize = 439;
const BG_CLEAR: usize = 418;
const BG_OPACITY: usize = 419;
const BG_NAME: usize = 420;
const BG_AMOUNT: usize = 421;
const BG_UNIT: usize = 422;
const EDITOR_SAMPLE: usize = 423;
const PREVIEW_SAMPLE: usize = 424;
const CODE_FONT: usize = 425;
const CODE_SIZE: usize = 426;
const CODE_LABEL: usize = 427;
const CODE_UNIT: usize = 428;
const CODE_SAMPLE: usize = 429;
const FIRST_PAGE: usize = 430;
const SAVE_PROGRESS_TIMER: usize = 1;
const SAVE_PROGRESS_DELAY: Duration = Duration::from_millis(200);
const PAGES: [PCWSTR; 3] = [w!("主题"), w!("字体"), w!("背景图片")];
const FIRST_CARD: usize = 450;
const FIELDS: [usize; 14] = [
    EDITOR_FONT,
    PREVIEW_FONT,
    EDITOR_SIZE,
    PREVIEW_SIZE,
    CODE_FONT,
    CODE_SIZE,
    APPLY,
    SAVE,
    CANCEL,
    LICENSE,
    BG_CHOOSE,
    BG_CLEAR,
    BG_SCOPE,
    BG_OPACITY,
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
    pending: Option<Instant>,
    page: usize,
    scroll: [i32; 3],
    background: background::Edit,
    global: bool,
    sample_op: Option<u64>,
    sample_image: Option<crate::images::Pixels>,
    syncing: bool,
    samples: [Font; 3],
}

thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

pub fn show(owner: HWND, draft: Appearance) -> Result<()> {
    if let Some(window) = window() {
        unsafe {
            let _ = SetForegroundWindow(window);
        }
        return Ok(());
    }
    let window = create(owner, &draft)?;
    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        if let Some(card) = card_id(draft.theme).and_then(|id| item(window, id)) {
            let _ = SetFocus(Some(card));
        }
    }
    Ok(())
}

fn create(owner: HWND, draft: &Appearance) -> Result<HWND> {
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
        let mut width = px(728, dpi);
        let mut height = px(466, dpi);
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
            // The settings pages are native GDI children. Present their
            // redraws together when a placement batch exchanges the pages.
            WS_EX_CONTROLPARENT | WS_EX_COMPOSITED,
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
            .inspect(|&child| appearance::initialize_child(child, style))
        };
        let controls = (|| {
            for (id, title) in [
                (EDITOR_LABEL, w!("编辑区")),
                (PREVIEW_LABEL, w!("预览区")),
                (CODE_LABEL, w!("预览代码")),
                (CODE_UNIT, w!("pt")),
                (EDITOR_UNIT, w!("pt")),
                (PREVIEW_UNIT, w!("pt")),
                (STATUS, PCWSTR::null()),
                (BG_NAME, PCWSTR::null()),
                (BG_AMOUNT, w!("背景强度")),
                (BG_UNIT, w!("%")),
            ] {
                child(
                    w!("STATIC"),
                    title,
                    id,
                    if id == BG_NAME {
                        WINDOW_STYLE(0x4000) // SS_ENDELLIPSIS
                    } else {
                        WINDOW_STYLE(0)
                    },
                )?;
            }
            for (index, title) in PAGES.into_iter().enumerate() {
                child(w!("BUTTON"), title, FIRST_PAGE + index, appearance::BUTTON)?;
            }
            for (index, theme) in Theme::ALL.into_iter().enumerate() {
                let label = wide(OsStr::new(theme.label()));
                child(
                    w!("BUTTON"),
                    PCWSTR(label.as_ptr()),
                    FIRST_CARD + index,
                    appearance::BUTTON,
                )?;
            }
            for id in [
                EDITOR_FONT,
                PREVIEW_FONT,
                CODE_FONT,
                EDITOR_SIZE,
                PREVIEW_SIZE,
                CODE_SIZE,
            ] {
                let numeric = matches!(id, EDITOR_SIZE | PREVIEW_SIZE | CODE_SIZE);
                let combo = child(
                    w!("COMBOBOX"),
                    PCWSTR::null(),
                    id,
                    WS_TABSTOP
                        | WS_CLIPCHILDREN
                        | WINDOW_STYLE(
                            (CBS_DROPDOWN | CBS_AUTOHSCROLL | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS)
                                as u32,
                        ),
                )?;
                appearance_fields::style(combo, numeric);
                if numeric {
                    for points in 8..=48 {
                        let value = wide(OsStr::new(&points.to_string()));
                        SendMessageW(
                            combo,
                            CB_ADDSTRING,
                            None,
                            Some(LPARAM(value.as_ptr() as isize)),
                        );
                    }
                }
            }
            for id in [EDITOR_SAMPLE, PREVIEW_SAMPLE, CODE_SAMPLE] {
                child(w!("STATIC"), PCWSTR::null(), id, crate::SS_OWNERDRAW)?;
            }
            for (id, title) in [
                (LICENSE, w!("字体许可")),
                (BG_CHOOSE, w!("选择图片…")),
                (BG_CLEAR, w!("移除")),
                (BG_SCOPE, w!("范围 · 仅预览")),
                (APPLY, w!("应用")),
                (SAVE, w!("保存")),
                (CANCEL, w!("取消")),
            ] {
                let button = child(w!("BUTTON"), title, id, appearance::BUTTON)?;
                appearance::set_button_role(
                    button,
                    if id == SAVE {
                        appearance::ButtonRole::Primary
                    } else {
                        appearance::ButtonRole::Quiet
                    },
                );
            }
            child(
                w!("STATIC"),
                w!("背景效果示意"),
                BG_SAMPLE,
                crate::SS_OWNERDRAW,
            )?;
            let slider = child(
                w!("STATIC"),
                w!("背景强度"),
                BG_SLIDER,
                crate::SS_OWNERDRAW | WINDOW_STYLE(0x100),
            )?;
            backdrop::attach(slider);
            let opacity = child(
                w!("EDIT"),
                PCWSTR::null(),
                BG_OPACITY,
                WS_TABSTOP | WINDOW_STYLE((ES_NUMBER | ES_CENTER) as u32),
            )?;
            SendMessageW(opacity, EM_SETLIMITTEXT, Some(WPARAM(3)), None);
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
                pending: None,
                page: 0,
                scroll: [0; 3],
                background: background::Edit::Keep,
                global: draft.background.global,
                sample_op: None,
                sample_image: None,
                syncing: false,
                samples: [
                    draft.editor.clone(),
                    draft.preview.clone(),
                    draft.code.clone(),
                ],
            })
        });
        apply_fonts(window);
        sync(window, draft);
        layout(window);
        appearance::window_frame(window);
        Ok(window)
    }
}

pub(crate) fn window() -> Option<HWND> {
    STATE.with_borrow(|slot| slot.as_ref().map(|state| state.window))
}

fn saving() -> bool {
    STATE.with_borrow(|slot| slot.as_ref().is_some_and(|state| state.pending.is_some()))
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
        let state = slot.as_mut().filter(|state| state.theme != theme)?;
        Some(std::mem::replace(&mut state.theme, theme))
    });
    let Some(old) = old else { return };
    for id in [old, theme].into_iter().filter_map(card_id) {
        if let Some(control) = item(window, id) {
            crate::repaint::control(control);
        }
    }
}

fn apply_fonts(window: HWND) {
    let normal = chrome::font(window);
    let theme_label = chrome::theme_label_font(window);
    for id in FIELDS
        .into_iter()
        .chain([
            EDITOR_LABEL,
            PREVIEW_LABEL,
            EDITOR_UNIT,
            PREVIEW_UNIT,
            CODE_LABEL,
            CODE_UNIT,
            STATUS,
            BG_NAME,
            BG_AMOUNT,
            BG_UNIT,
        ])
        .chain(FIRST_PAGE..FIRST_PAGE + PAGES.len())
        .chain(FIRST_CARD..FIRST_CARD + Theme::ALL.len())
    {
        if let Some(control) = item(window, id) {
            let font = if card(id).is_some() {
                theme_label
            } else {
                normal
            };
            unsafe {
                SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
            }
            if matches!(
                id,
                EDITOR_FONT | PREVIEW_FONT | CODE_FONT | EDITOR_SIZE | PREVIEW_SIZE | CODE_SIZE
            ) {
                appearance_fields::set_heights(control);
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

fn layout(window: HWND) -> Option<RECT> {
    let dpi = dpi(window);
    let area = client(window);
    let width = area.right * 96 / dpi;
    let margin = 22;
    let gap = 11;
    let columns = columns(area.right, dpi) as i32;
    let card_width = ((width - 2 * margin - (columns - 1) * gap) / columns).max(100);
    let rows = (Theme::ALL.len() as i32 + columns - 1) / columns;
    let samples_stacked = width < 540;
    // Keep the footer visible at the default size after adding the code row.
    let sample_height = 82;
    let sample_step = sample_height + 10;
    let license_y = 223 + sample_height + 6 + if samples_stacked { 2 * sample_step } else { 0 };
    let (page, offset, footer, height) = STATE.with_borrow_mut(|slot| {
        let state = slot.as_mut()?;
        let minimum = match state.page {
            0 => 84 + rows * 66,
            1 => license_y + 32,
            _ => 308,
        };
        let footer = (area.bottom * 96 / dpi - 48).max(minimum + 28);
        let height = px(footer + 48, dpi);
        let scroll = &mut state.scroll[state.page];
        *scroll = (*scroll).clamp(0, (height - area.bottom).max(0));
        Some((state.page, *scroll, footer, height))
    })?;
    let scroll = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
        nMin: 0,
        nMax: (height - 1).max(0),
        nPage: area.bottom.max(0) as u32,
        nPos: offset,
        nTrackPos: 0,
    };
    unsafe {
        let mut current = scroll;
        if GetScrollInfo(window, SB_VERT, &mut current).is_err()
            || (current.nMin, current.nMax, current.nPage, current.nPos)
                != (scroll.nMin, scroll.nMax, scroll.nPage, scroll.nPos)
        {
            SetScrollInfo(window, SB_VERT, &scroll, true);
        }
    }
    let mut placements = Vec::new();
    let mut put = |id, x, y, width, height, visible| {
        if let Some(control) = item(window, id) {
            let left = px(x, dpi);
            let top = px(y, dpi) - offset;
            placements.push((
                control,
                RECT {
                    left,
                    top,
                    right: left + px(width, dpi),
                    bottom: top + px(height, dpi),
                },
                visible,
            ));
        }
    };
    let mut x = margin;
    for (pos, w) in [72, 72, 102].into_iter().enumerate() {
        put(FIRST_PAGE + pos, x, 15, w, 33, true);
        if let Some(button) = item(window, FIRST_PAGE + pos) {
            appearance::set_tab(button, pos == page);
        }
        x += w + 6;
    }
    for index in 0..Theme::ALL.len() as i32 {
        put(
            FIRST_CARD + index as usize,
            margin + (index % columns) * (card_width + gap),
            64 + (index / columns) * 66,
            card_width,
            56,
            page == 0,
        );
    }
    let size_x = width - margin - 94;
    for (row, label, combo, size, unit) in [
        (0, EDITOR_LABEL, EDITOR_FONT, EDITOR_SIZE, EDITOR_UNIT),
        (1, PREVIEW_LABEL, PREVIEW_FONT, PREVIEW_SIZE, PREVIEW_UNIT),
        (2, CODE_LABEL, CODE_FONT, CODE_SIZE, CODE_UNIT),
    ] {
        let y = 76 + row * 50;
        put(label, margin, y + 8, 62, 24, page == 1);
        put(
            combo,
            margin + 67,
            y,
            (size_x - margin - 81).max(90),
            218,
            page == 1,
        );
        put(size, size_x, y, 69, 213, page == 1);
        put(unit, size_x + 76, y + 8, 20, 23, page == 1);
    }
    let sample_width = if samples_stacked {
        width - 2 * margin
    } else {
        (width - 2 * margin - 2 * gap) / 3
    };
    for (index, id) in [EDITOR_SAMPLE, PREVIEW_SAMPLE, CODE_SAMPLE]
        .into_iter()
        .enumerate()
    {
        let index = index as i32;
        put(
            id,
            margin
                + if samples_stacked {
                    0
                } else {
                    index * (sample_width + gap)
                },
            223 + if samples_stacked {
                index * sample_step
            } else {
                0
            },
            sample_width,
            sample_height,
            page == 1,
        );
    }
    put(LICENSE, margin, license_y, 92, 32, page == 1);
    let right = width - margin;
    let sample_height = (footer - 64 - 144).clamp(100, 340);
    let controls = 64 + sample_height + 12;
    put(
        BG_SAMPLE,
        margin,
        64,
        width - 2 * margin,
        sample_height,
        page == 2,
    );
    put(
        BG_NAME,
        margin,
        controls + 7,
        (width - 2 * margin - 330).max(20),
        24,
        page == 2,
    );
    put(BG_SCOPE, right - 316, controls, 134, 32, page == 2);
    put(BG_CHOOSE, right - 174, controls, 108, 32, page == 2);
    put(BG_CLEAR, right - 59, controls, 59, 32, page == 2);
    put(BG_AMOUNT, margin, controls + 55, 74, 24, page == 2);
    put(
        BG_SLIDER,
        margin + 81,
        controls + 49,
        (width - 2 * margin - 170).max(48),
        30,
        page == 2,
    );
    put(BG_OPACITY, right - 66, controls + 55, 36, 19, page == 2);
    put(BG_UNIT, right - 18, controls + 54, 18, 24, page == 2);
    put(
        STATUS,
        margin,
        footer - 35,
        (width - 2 * margin).max(80),
        27,
        true,
    );
    for (n, id) in [CANCEL, SAVE, APPLY].into_iter().enumerate() {
        put(
            id,
            width - margin - 82 - n as i32 * 91,
            footer,
            82,
            33,
            true,
        );
    }
    let dirty = placement::batch(&placements);
    if page == 1 {
        for id in [
            EDITOR_FONT,
            PREVIEW_FONT,
            CODE_FONT,
            EDITOR_SIZE,
            PREVIEW_SIZE,
            CODE_SIZE,
        ] {
            if let Some(control) = item(window, id) {
                if matches!(id, EDITOR_FONT | PREVIEW_FONT | CODE_FONT) {
                    unsafe {
                        SendMessageW(
                            control,
                            CB_SETDROPPEDWIDTH,
                            Some(WPARAM(px((size_x - margin - 81).max(180), dpi) as usize)),
                            None,
                        );
                    }
                }
                appearance_fields::fit_edit(control);
                appearance_fields::reset_edit_selection(control);
            }
        }
    }
    dirty
}

fn select_page(window: HWND, page: usize) {
    if !STATE.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|s| s.page != page && s.pending.is_none())
    }) {
        return;
    }
    crate::repaint::page(window, || {
        STATE.with_borrow_mut(|slot| {
            if let Some(state) = slot.as_mut() {
                state.page = page;
            }
        });
        layout(window)
    });
}

fn choose_background(window: HWND) {
    match dialog::file(window, false, dialog::FileKind::Background) {
        Ok(Some(path)) => {
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            let message = format!("待导入 · {name}");
            set_background(window, background::Edit::Import(path), &message);
        }
        Err(code) => {
            app::log_event(
                "appearance_background_picker_failed",
                serde_json::json!({"code": code}),
            );
            status(window, "无法打开图片选择窗口。");
        }
        Ok(None) => (),
    }
}

fn set_background(window: HWND, edit: background::Edit, label: &str) {
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut().filter(|state| state.pending.is_none()) {
            state.sample_op = None;
            state.sample_image = None;
            if let background::Edit::Import(path) = &edit {
                state.sample_op = app::APP.with_borrow_mut(|slot| {
                    let app = slot.as_mut()?;
                    let op = app.operation();
                    app.worker.background_sample(op, path.clone());
                    Some(op)
                });
            }
            state.background = edit;
        }
    });
    if let Some(control) = item(window, BG_NAME) {
        text(control, label);
    }
    backdrop::invalidate(window);
}

// A replacement, removal, Apply or reopened dialog invalidates the old request.
pub fn sample_ready(op: u64, image: Option<crate::images::Pixels>) {
    let window = STATE.with_borrow_mut(|slot| {
        let state = slot.as_mut().filter(|s| s.sample_op == Some(op))?;
        state.sample_op = None;
        state.sample_image = image;
        Some(state.window)
    });
    if let Some(h) = window {
        backdrop::invalidate(h);
    }
}

fn scroll_by(window: HWND, delta: i32) {
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.scroll[state.page] = state.scroll[state.page].saturating_add(delta);
        }
    });
    layout(window);
}

fn scope_label(window: HWND, global: bool) {
    if let Some(h) = item(window, BG_SCOPE) {
        text(
            h,
            if global {
                "范围 · 整个窗口"
            } else {
                "范围 · 仅预览"
            },
        );
        appearance::set_tab(h, global);
    }
}
fn sync(window: HWND, draft: &Appearance) {
    set_theme(window, draft.theme);
    let old_samples = STATE.with_borrow_mut(|slot| {
        let state = slot.as_mut()?;
        state.background = background::Edit::Keep;
        state.global = draft.background.global;
        state.sample_op = None;
        state.sample_image = None;
        Some(std::mem::replace(
            &mut state.samples,
            [
                draft.editor.clone(),
                draft.preview.clone(),
                draft.code.clone(),
            ],
        ))
    });
    scope_label(window, draft.background.global);
    if let Some(label) = item(window, BG_NAME) {
        text(
            label,
            if draft.background.asset.is_some() {
                "已导入图片"
            } else {
                "未选择背景图片"
            },
        );
    }
    if let Some(control) = item(window, BG_OPACITY) {
        text(control, &draft.background.opacity.to_string());
    }
    for (id, value) in [
        (EDITOR_SIZE, draft.editor.points),
        (PREVIEW_SIZE, draft.preview.points),
        (CODE_SIZE, draft.code.points),
    ] {
        if let Some(control) = item(window, id)
            && font_points(control) != Some(value)
        {
            unsafe {
                SendMessageW(
                    control,
                    CB_SETCURSEL,
                    Some(WPARAM(value.clamp(8, 48) as usize - 8)),
                    None,
                )
            };
            appearance_fields::reset_edit_selection(control);
        }
    }
    for (id, font) in [
        (EDITOR_FONT, &draft.editor),
        (PREVIEW_FONT, &draft.preview),
        (CODE_FONT, &draft.code),
    ] {
        let Some(combo) = item(window, id) else {
            continue;
        };
        let list_count = unsafe { SendMessageW(combo, CB_GETCOUNT, None, None).0 };
        let full_count =
            STATE.with_borrow(|slot| slot.as_ref().map_or(0, |state| state.fonts.len()));
        // Restore filtered lists after applying, but keep an already correct
        // selection and full list so an unchanged Apply only paints the footer.
        if list_count == full_count as isize
            && selected_font(window, id).as_deref() == Some(font.family.as_str())
        {
            continue;
        }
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
    backdrop::invalidate(window);
    if let Some([editor, preview, code]) = old_samples {
        if code != draft.code {
            refresh_sample(window, CODE_SAMPLE);
        }
        if editor != draft.editor {
            refresh_sample(window, EDITOR_SAMPLE);
        }
        if preview != draft.preview {
            refresh_sample(window, PREVIEW_SAMPLE);
        }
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
        if state.syncing || state.pending.is_some() {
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
            appearance_fields::reset_edit_selection(combo);
        } else {
            SendMessageW(combo, CB_SHOWDROPDOWN, Some(WPARAM(open as usize)), None);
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

fn font_points(control: HWND) -> Option<u16> {
    read_text(control)
        .parse::<u16>()
        .ok()
        .filter(|pt| (8..=48).contains(pt))
}

fn refresh_sample(window: HWND, id: usize) {
    if let Some(control) = item(window, id) {
        crate::repaint::control(control);
    }
}

fn paint_sample(window: HWND, draw: &DRAWITEMSTRUCT) -> LRESULT {
    let (index, family, points) = match draw.CtlID as usize {
        EDITOR_SAMPLE => (0, EDITOR_FONT, EDITOR_SIZE),
        PREVIEW_SAMPLE => (1, PREVIEW_FONT, PREVIEW_SIZE),
        _ => (2, CODE_FONT, CODE_SIZE),
    };
    let family = selected_font(window, family);
    let points = item(window, points).and_then(font_points);
    let font = STATE.with_borrow_mut(|slot| {
        let sample = &mut slot.as_mut()?.samples[index];
        if let Some(family) = family {
            sample.family = family;
        }
        if let Some(points) = points {
            sample.points = points;
        }
        Some(sample.clone())
    });
    font.map_or(LRESULT(0), |font| {
        appearance_fields::sample(draw, &font, index)
    })
}

fn submit(window: HWND, close: bool) {
    let theme = STATE.with_borrow(|slot| {
        slot.as_ref()
            .filter(|state| state.pending.is_none())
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
        (&mut draft.code, CODE_FONT, CODE_SIZE),
    ] {
        let Some(family) = selected_font(window, faces) else {
            select_page(window, 1);
            status(window, "请从匹配列表选择字体。");
            if let Some(combo) = item(window, faces) {
                let _ = unsafe { SetFocus(Some(combo)) };
            }
            return;
        };
        let Some(control) = item(window, size) else {
            return;
        };
        let Some(points) = font_points(control) else {
            select_page(window, 1);
            status(window, "请输入 8 到 48 之间的整数字号。");
            let _ = unsafe { SetFocus(Some(control)) };
            return;
        };
        *font = Font { family, points };
    }
    let Some(control) = item(window, BG_OPACITY) else {
        return;
    };
    let Some(opacity) = read_text(control)
        .parse::<u8>()
        .ok()
        .filter(|value| *value <= 100)
    else {
        select_page(window, 2);
        status(window, "请输入 0 到 100 之间的背景强度。");
        let _ = unsafe { SetFocus(Some(control)) };
        return;
    };
    draft.background.opacity = opacity;
    draft.background.global = STATE.with_borrow(|s| s.as_ref().is_some_and(|a| a.global));
    let background = STATE
        .with_borrow(|slot| slot.as_ref().map(|state| state.background.clone()))
        .unwrap_or_default();
    if app::request_appearance(draft, background, close) {
        begin_save(window);
    } else {
        status(window, "当前设置目录不可用。");
    }
}

fn begin_save(window: HWND) {
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.pending = Some(Instant::now());
        }
    });
    // Disabling every footer button on each save published a neutral Save
    // button between two identical accent frames. The pending operation
    // guards the draft; only a perceptibly slow write needs progress text.
    if unsafe {
        SetTimer(
            Some(window),
            SAVE_PROGRESS_TIMER,
            SAVE_PROGRESS_DELAY.as_millis() as u32,
            None,
        )
    } == 0
    {
        status(window, "正在应用外观…");
    }
}

pub fn completed(value: std::result::Result<Appearance, &crate::document::Failure>, close: bool) {
    let Some(window) = window() else {
        return;
    };
    let _ = unsafe { KillTimer(Some(window), SAVE_PROGRESS_TIMER) };
    if value.is_ok() && close {
        let _ = unsafe { DestroyWindow(window) };
        return;
    }
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.pending = None;
        }
    });
    match value {
        Ok(value) => {
            sync(window, &value);
            status(window, "外观已应用。");
        }
        Err(error) if error.phase.starts_with("background_") => {
            select_page(window, 2);
            status(window, "无法导入背景。请检查图片格式、文件大小和读取权限。");
        }
        Err(_) => status(window, "无法保存外观，请查看诊断日志后重试。"),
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
    if !saving() && appearance_fields::dropdown::message(window, message) {
        return true;
    }
    if message.hwnd != window && !unsafe { IsChild(window, message.hwnd).as_bool() } {
        return false;
    }
    let id = unsafe { GetDlgCtrlID(message.hwnd) } as usize;
    // Keep editing frozen, but let the actual buttons track hover, release
    // capture and accept a close request while the worker owns the draft.
    if saving() {
        if message.message == WM_KEYDOWN && message.wParam.0 == 0x1b {
            app::close_after_appearance_save();
            return true;
        }
        if !matches!(id, APPLY | SAVE | CANCEL)
            && message.message != WM_MOUSEMOVE
            && matches!(message.message, WM_KEYFIRST..=WM_KEYLAST | WM_MOUSEFIRST..=WM_MOUSELAST)
        {
            return true;
        }
    }
    if message.message == WM_KEYDOWN && card(id).is_some() {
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
            WM_MOVE | WM_ACTIVATE if message == WM_MOVE || wparam.0 & 0xffff == 0 => {
                appearance_fields::dropdown::close();
                return DefWindowProcW(window, message, wparam, lparam);
            }
            WM_TIMER if wparam.0 == SAVE_PROGRESS_TIMER => {
                // KillTimer does not remove an already queued WM_TIMER. Check
                // the start of this save before displaying a previous timer's progress.
                if STATE.with_borrow(|slot| {
                    slot.as_ref()
                        .and_then(|s| s.pending)
                        .is_some_and(|start| start.elapsed() >= SAVE_PROGRESS_DELAY)
                }) {
                    let _ = KillTimer(Some(window), SAVE_PROGRESS_TIMER);
                    status(window, "正在应用外观…");
                }
            }
            WM_DRAWITEM => {
                if lparam.0 == 0 {
                    return LRESULT(0);
                }
                let draw = &*(lparam.0 as *const DRAWITEMSTRUCT);
                if matches!(draw.CtlID as usize, BG_SAMPLE | BG_SLIDER) {
                    return backdrop::paint(window, draw);
                }
                if draw.CtlType == ODT_COMBOBOX {
                    return appearance_fields::list_item(draw);
                }
                if matches!(
                    draw.CtlID as usize,
                    EDITOR_SAMPLE | PREVIEW_SAMPLE | CODE_SAMPLE
                ) {
                    return paint_sample(window, draw);
                }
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
                if let Some((rect, focus)) = backdrop::field(window) {
                    let colors = appearance::current();
                    crate::chrome_paint::rounded(
                        HDC(wparam.0 as *mut _),
                        &rect,
                        6.,
                        dpi(window),
                        colors.editor,
                        Some(if focus { colors.accent } else { colors.border }),
                    );
                }
                return LRESULT(1);
            }
            WM_CTLCOLORBTN => return appearance::button_background(),
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                return appearance::control_color(
                    HDC(wparam.0 as *mut _),
                    message != WM_CTLCOLORSTATIC,
                );
            }
            WM_SIZE => {
                appearance_fields::dropdown::close();
                layout(window);
            }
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
                let notification = (wparam.0 >> 16) as u32;
                if id == BG_OPACITY
                    && matches!(notification, EN_SETFOCUS | EN_KILLFOCUS)
                    && let Some((rect, _)) = backdrop::field(window)
                {
                    crate::repaint::exposed(window, &rect, false);
                }
                if id == BG_OPACITY && notification == EN_CHANGE {
                    backdrop::invalidate(window);
                    return LRESULT(0);
                }
                // Owner-drawn buttons can also notify on double-click (down).
                // Only activation may persist the draft or destroy the window.
                if matches!(id, APPLY | SAVE | CANCEL) && notification != BN_CLICKED {
                    return LRESULT(0);
                }
                if saving() {
                    if matches!(id, SAVE | CANCEL) {
                        app::close_after_appearance_save();
                    }
                    return LRESULT(0);
                }
                if matches!(id, EDITOR_FONT | PREVIEW_FONT | CODE_FONT)
                    && notification == CBN_EDITCHANGE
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
                } else if matches!(
                    id,
                    EDITOR_FONT | PREVIEW_FONT | CODE_FONT | EDITOR_SIZE | PREVIEW_SIZE | CODE_SIZE
                ) {
                    if matches!(
                        notification,
                        CBN_SELCHANGE | CBN_SELENDOK | CBN_EDITCHANGE | CBN_CLOSEUP
                    ) {
                        refresh_sample(
                            window,
                            if matches!(id, CODE_FONT | CODE_SIZE) {
                                CODE_SAMPLE
                            } else if matches!(id, EDITOR_FONT | EDITOR_SIZE) {
                                EDITOR_SAMPLE
                            } else {
                                PREVIEW_SAMPLE
                            },
                        );
                    }
                    if let Some(control) = item(window, id) {
                        if notification == CBN_KILLFOCUS {
                            appearance_fields::dropdown::show(control, false);
                        }
                        if matches!(notification, CBN_KILLFOCUS | CBN_CLOSEUP) {
                            appearance_fields::reset_edit_selection(control);
                        }
                        crate::repaint::control(control);
                    }
                } else if let Some(theme) = card(id) {
                    set_theme(window, theme);
                } else {
                    match id {
                        FIRST_PAGE..=432 => select_page(window, id - FIRST_PAGE),
                        BG_CHOOSE => choose_background(window),
                        BG_SCOPE => {
                            let global = STATE.with_borrow_mut(|s| {
                                s.as_mut().is_some_and(|a| {
                                    a.global = !a.global;
                                    a.global
                                })
                            });
                            scope_label(window, global);
                        }
                        BG_CLEAR => set_background(window, background::Edit::Clear, "待移除背景"),
                        APPLY => submit(window, false),
                        SAVE => submit(window, true),
                        LICENSE => license(window),
                        CANCEL => {
                            let _ = DestroyWindow(window);
                        }
                        _ => (),
                    }
                }
            }
            WM_CLOSE => {
                if saving() {
                    app::close_after_appearance_save();
                } else {
                    let _ = DestroyWindow(window);
                }
            }
            WM_DESTROY => {
                placement::forget_children(window);
                STATE.with_borrow_mut(Option::take);
            }
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapid_second_press_only_activates_on_release() {
        let dialog = create(HWND::default(), &Appearance::default()).unwrap();
        let apply = item(dialog, APPLY).unwrap();
        let status = item(dialog, STATUS).unwrap();
        let previous = read_text(status);
        let point = LPARAM((10 << 16) | 10);
        unsafe {
            SendMessageW(apply, WM_LBUTTONDBLCLK, Some(WPARAM(1)), Some(point));
            let pressed = SendMessageW(apply, BM_GETSTATE, None, None).0 & 4 != 0;
            let on_down = read_text(status);
            SendMessageW(apply, WM_LBUTTONUP, None, Some(point));
            // Without an App profile the submit handler reports this error,
            // which lets us observe activation without touching any files.
            let on_up = read_text(status);
            DestroyWindow(dialog).unwrap();
            assert!(pressed);
            assert_eq!(on_down, previous);
            assert_eq!(on_up, "当前设置目录不可用。");
        }
    }

    #[test]
    fn footer_stays_stable_during_fast_saves_and_recovers_from_failure() {
        let draft = Appearance::default();
        let dialog = create(HWND::default(), &draft).unwrap();
        let status = item(dialog, STATUS).unwrap();
        let buttons = [APPLY, SAVE, CANCEL].map(|id| item(dialog, id).unwrap());
        for _ in 0..16 {
            let previous = read_text(status);
            begin_save(dialog);
            assert!(saving());
            assert!(
                buttons
                    .iter()
                    .all(|button| unsafe { IsWindowEnabled(*button).as_bool() })
            );
            unsafe {
                SendMessageW(dialog, WM_TIMER, Some(WPARAM(SAVE_PROGRESS_TIMER)), None);
            }
            assert_eq!(read_text(status), previous);
            completed(Ok(draft.clone()), false);
            assert!(!saving());
        }
        begin_save(dialog);
        STATE.with_borrow_mut(|slot| {
            slot.as_mut().unwrap().pending = Some(Instant::now() - SAVE_PROGRESS_DELAY);
        });
        unsafe {
            SendMessageW(dialog, WM_TIMER, Some(WPARAM(SAVE_PROGRESS_TIMER)), None);
        }
        assert!(read_text(status).contains("正在"));
        let failure =
            crate::document::Failure::at("settings_lock", std::io::ErrorKind::WouldBlock.into());
        completed(Err(&failure), true);
        assert!(!saving());
        assert!(read_text(status).contains("无法保存"));
        begin_save(dialog);
        completed(Ok(draft), true);
        assert!(window().is_none());
    }
}
