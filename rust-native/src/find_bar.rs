use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{EM_GETLINECOUNT, EM_REPLACESEL, EM_SCROLLCARET, EM_SETSEL},
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            WindowsAndMessaging::*,
        },
    },
    core::{Result, w},
};

use crate::{
    Geometry,
    app::{self, APP},
    editor, layout,
    repaint::text as set_text,
    search::{Action, Outcome, Request},
};

const SCI_SCROLLRANGE: u32 = 2569;

const SCI_SETINDICATORCURRENT: u32 = 2500;
const SCI_INDICATORCLEARRANGE: u32 = 2505;
const SCI_INDICATORFILLRANGE: u32 = 2504;
const SCI_GETLENGTH: u32 = 2006;
const SCI_INDICSETSTYLE: u32 = 2080;
const SCI_INDICSETFORE: u32 = 2082;
const SCI_INDICSETUNDER: u32 = 2510;
const SCI_INDICSETALPHA: u32 = 2523;
const SCI_INDICSETOUTLINEALPHA: u32 = 2558;

pub const TIMER: usize = 3;
pub const QUERY: usize = 180;
pub const VALUE: usize = 181;
pub const PREVIOUS: usize = 182;
pub const NEXT: usize = 183;
pub const WORD: usize = 209;
pub const RANGE: usize = 210;
pub const REGEX: usize = 208;
pub const CASE: usize = 184;
// IDs 185..187 belong to the scroll rails. GetDlgItem would otherwise
// move or hide Replace All while positioning the sidebar rail.
pub const CLOSE: usize = 205;
pub const REPLACE: usize = 206;
pub const REPLACE_ALL: usize = 207;
const COUNT: usize = 188;
pub const PANEL: usize = 201;
pub const SOURCE: usize = 202;
pub const RENDERED: usize = 203;
pub const TOGGLE: usize = 204;
#[derive(Clone, Default)]
pub struct Matches {
    pub hits: std::rc::Rc<Vec<crate::search::Hit>>,
    pub continuations: std::rc::Rc<Vec<(crate::search::Hit, usize)>>,
    pub current: usize,
    pub rows: usize,
}

const CENTER_STATIC_VERTICALLY: WINDOW_STYLE = WINDOW_STYLE(0x0200);

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Mode {
    Find,
    Replace,
}

#[derive(Default)]
pub struct State {
    pub controls: Option<Controls>,
    pub mode: Option<Mode>,
    history: [History; 2],
    generation: u64,
    active: Option<(u64, Arc<AtomicBool>)>,
    pending: Option<Action>,
    waiting: bool,
    pub preview: bool,
    pub position: Option<(i32, i32)>,
    drag: Option<(i32, i32)>,
    layer: Option<HWND>,
    limits: RECT,
    regex: bool,
    whole: bool,
    scope_range: Option<std::ops::Range<usize>>,
    scope_stale: bool,
    pub matches: Matches,
    pub reveal: bool,
    pub miss: bool,
    anchor_line: Option<usize>,
    passive: bool,
    lines: [i32; 2],
    painted: Option<(usize, usize, usize)>,
    pub case_sensitive: bool,
}

#[derive(Clone, Copy)]
pub struct Controls {
    panel: HWND,
    tips: HWND,
    source: HWND,
    rendered: HWND,
    toggle: HWND,
    pub query: HWND,
    value: HWND,
    previous: HWND,
    next: HWND,
    match_case: HWND,
    regex: HWND,
    word: HWND,
    range: HWND,
    close: HWND,
    replace: HWND,
    replace_all: HWND,
    count: HWND,
}

impl Controls {
    fn new(host: HWND) -> Result<Self> {
        let module = unsafe { GetModuleHandleW(None)? };
        let font = crate::chrome::font(host);
        let mut children = Vec::new();
        let mut child = |class, title, id: usize, style, ex_style| unsafe {
            let window = CreateWindowExW(
                ex_style,
                class,
                title,
                WS_CHILD | WS_CLIPSIBLINGS | style,
                0,
                0,
                0,
                0,
                Some(host),
                Some(HMENU(id as *mut _)),
                Some(module.into()),
                None,
            )?;
            SendMessageW(
                window,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(0)),
            );
            crate::appearance::initialize_child(window, style);
            children.push(window);
            Ok::<_, windows::core::Error>(window)
        };
        let result = (|| {
            let text_style = WS_TABSTOP
                | WINDOW_STYLE(
                    (ES_AUTOHSCROLL | ES_AUTOVSCROLL | ES_MULTILINE | ES_WANTRETURN) as u32,
                );
            Ok(Self {
                tips: unsafe {
                    CreateWindowExW(
                        WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                        windows::Win32::UI::Controls::TOOLTIPS_CLASSW,
                        None,
                        WS_POPUP | WINDOW_STYLE(windows::Win32::UI::Controls::TTS_NOPREFIX),
                        0,
                        0,
                        0,
                        0,
                        Some(host),
                        None,
                        Some(module.into()),
                        None,
                    )?
                },
                panel: child(
                    w!("STATIC"),
                    w!(""),
                    PANEL,
                    crate::SS_OWNERDRAW | WINDOW_STYLE(0x100),
                    WINDOW_EX_STYLE(0),
                )?,
                source: child(
                    w!("BUTTON"),
                    w!("编辑"),
                    SOURCE,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                rendered: child(
                    w!("BUTTON"),
                    w!("预览"),
                    RENDERED,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                toggle: child(
                    w!("BUTTON"),
                    w!("展开或收起替换"),
                    TOGGLE,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                query: child(w!("EDIT"), w!(""), QUERY, text_style, WINDOW_EX_STYLE(0))?,
                value: child(w!("EDIT"), w!(""), VALUE, text_style, WINDOW_EX_STYLE(0))?,
                previous: child(
                    w!("BUTTON"),
                    w!("上一个"),
                    PREVIOUS,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                next: child(
                    w!("BUTTON"),
                    w!("下一个"),
                    NEXT,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                word: child(
                    w!("BUTTON"),
                    w!("全字"),
                    WORD,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                range: child(
                    w!("BUTTON"),
                    w!("选区"),
                    RANGE,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                regex: child(
                    w!("BUTTON"),
                    w!(".*"),
                    REGEX,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                match_case: child(
                    w!("BUTTON"),
                    w!("Aa"),
                    CASE,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                close: child(
                    w!("BUTTON"),
                    w!("关闭"),
                    CLOSE,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                replace: child(
                    w!("BUTTON"),
                    w!("替换"),
                    REPLACE,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                replace_all: child(
                    w!("BUTTON"),
                    w!("全部替换"),
                    REPLACE_ALL,
                    crate::appearance::BUTTON,
                    WINDOW_EX_STYLE(0),
                )?,
                count: child(
                    w!("STATIC"),
                    w!(""),
                    COUNT,
                    CENTER_STATIC_VERTICALLY | WINDOW_STYLE(1),
                    WINDOW_EX_STYLE(0),
                )?,
            })
        })();
        match result {
            Ok(controls) => {
                controls.install_tips(host);
                controls.update_keys(host, &crate::keys::current());
                for b in [
                    controls.previous,
                    controls.next,
                    controls.close,
                    controls.replace,
                    controls.replace_all,
                ] {
                    crate::appearance::set_button_role(b, crate::appearance::ButtonRole::Quiet);
                }
                crate::appearance::set_tab(controls.match_case, false);
                crate::appearance::set_tab(controls.regex, false);
                Ok(controls)
            }
            Err(error) => {
                for child in children {
                    unsafe {
                        let _ = DestroyWindow(child);
                    }
                }
                Err(error)
            }
        }
    }

    fn install_tips(self, host: HWND) {
        use windows::Win32::UI::Controls::*;
        unsafe {
            let _ = windows::Win32::UI::Shell::SetWindowSubclass(
                self.panel,
                Some(panel_proc),
                1,
                host.0 as usize,
            );
            for h in [self.query, self.value] {
                let _ = windows::Win32::UI::Shell::SetWindowSubclass(
                    h,
                    Some(edit_proc),
                    1,
                    host.0 as usize,
                );
            }
            // Keep native hover tracking and keyboard focus on the edit.
            SendMessageW(
                self.tips,
                TTM_SETDELAYTIME,
                Some(WPARAM(TTDT_INITIAL as usize)),
                Some(LPARAM(400)),
            );
            for (button, label) in [
                (self.replace, w!("替换当前匹配项 (Enter)")),
                (self.replace_all, w!("全部替换")),
                (self.previous, w!("上一个匹配项")),
                (self.next, w!("下一个匹配项")),
                (self.close, w!("关闭 (Esc)")),
                (self.toggle, w!("展开或收起替换")),
                (self.word, w!("全字匹配")),
                (self.range, w!("仅在当前选区内查找和替换")),
                (self.regex, w!("使用正则表达式")),
                (self.match_case, w!("区分大小写")),
                (self.query, w!("查找 (↑↓ 历史，Ctrl+Enter 换行)")),
                (self.value, w!("替换为 (↑↓ 历史，正则支持 $1、${name}、$$)")),
            ] {
                let tool = TTTOOLINFOW {
                    // Unmanifested comctl32 rejects the v6-only reserved tail.
                    cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
                    hwnd: host,
                    uId: button.0 as usize,
                    uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                    lpszText: windows::core::PWSTR(label.0.cast_mut()),
                    ..Default::default()
                };
                SendMessageW(
                    self.tips,
                    TTM_ADDTOOLW,
                    None,
                    Some(LPARAM(&tool as *const _ as isize)),
                );
            }
        }
    }
    pub fn update_keys(self, host: HWND, bindings: &crate::keys::Bindings) {
        use windows::Win32::UI::Controls::*;
        for (button, id, name) in [
            (self.previous, PREVIOUS, "上一个匹配项"),
            (self.next, NEXT, "下一个匹配项"),
            (self.toggle, crate::REPLACE_TEXT, "展开或收起替换"),
        ] {
            let label = crate::keys::label(id, bindings)
                .map_or_else(|| name.to_owned(), |k| format!("{name} ({k})"));
            let mut units = crate::wide(label.as_ref());
            let tool = TTTOOLINFOW {
                cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
                hwnd: host,
                uId: button.0 as usize,
                uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                lpszText: windows::core::PWSTR(units.as_mut_ptr()),
                ..Default::default()
            };
            unsafe {
                SendMessageW(
                    self.tips,
                    TTM_UPDATETIPTEXTW,
                    None,
                    Some(LPARAM(&tool as *const _ as isize)),
                );
            }
        }
    }
    fn tab_order(self, mode: Mode) -> Vec<HWND> {
        let mut order = vec![
            self.query,
            self.previous,
            self.next,
            self.match_case,
            self.regex,
            self.word,
            self.range,
        ];
        if mode == Mode::Replace {
            order.extend([self.value, self.replace, self.replace_all]);
        }
        order.extend([self.source, self.rendered, self.toggle, self.close]);
        order
    }

    fn windows(self) -> [HWND; 16] {
        [
            self.panel,
            self.query,
            self.value,
            self.previous,
            self.next,
            self.close,
            self.match_case,
            self.regex,
            self.word,
            self.range,
            self.count,
            self.replace,
            self.replace_all,
            self.source,
            self.rendered,
            self.toggle,
        ]
    }
    pub fn arrange(
        self,
        area: &Geometry,
        pane: RECT,
        mode: Option<Mode>,
        split: bool,
        preview: bool,
        position: Option<(i32, i32)>,
    ) {
        let mut places = Vec::new();
        let all = self.windows();
        if APP.with_borrow(|s| s.as_ref().is_some_and(|a| a.find.layer.is_some())) {
            return;
        }
        if let Some(mode) = mode {
            crate::chrome::style_tips(self.tips, self.query, area);
            let dip = |n| area.scale(n);
            let pad = dip(8);
            let gap = dip(4);
            let width = (pane.right - pane.left - 2 * pad).min(dip(482)).max(1);
            let left = position
                .map_or(pane.right - pad - width, |(x, _)| dip(x))
                .clamp(pad, (area.width - width - pad).max(pad));
            let x = left + dip(19);
            let r = left + width - pad;

            let narrow = width < dip(370);
            let field = dip(30);
            let btn = dip(27);
            let step = field + gap;
            let replace = mode == Mode::Replace;
            let rows = 2 + i32::from(narrow && split) + i32::from(replace);
            let base = 2 * pad + rows * step - gap;
            let line = dip(21).max(1);
            let available = ((pane.bottom - pane.top - base - 2 * pad) / line).max(0);
            let [mut q, mut v] = line_counts(self);
            q -= 1;
            v = if replace { v - 1 } else { 0 };
            // Keep both inputs reachable when the pane is short.
            if q + v > available {
                q = q.min((available - v).max((available + 1) / 2));
                v = v.min(available - q);
            }
            let height = base + (q + v) * line;
            let top = position.map_or(pane.top + pad, |(_, y)| dip(y)).clamp(
                pane.top + pad,
                (pane.bottom - height - pad).max(pane.top + pad),
            );
            APP.with_borrow_mut(|s| {
                if let Some(a) = s.as_mut() {
                    a.find.limits = RECT {
                        left: pad,
                        top: pane.top + pad,
                        right: (area.width - width - pad).max(pad),
                        bottom: (pane.bottom - height - pad).max(pane.top + pad),
                    };
                }
            });
            let mut y = top + pad;
            let mut put = |hwnd, left, top, width: i32, height: i32| {
                places.push((
                    hwnd,
                    RECT {
                        left,
                        top,
                        right: left + width.max(1),
                        bottom: top + height,
                    },
                    true,
                ))
            };
            put(self.panel, left, top, width, height);
            put(self.close, r - btn, y, btn, field);
            let mut right = r - btn - gap;
            if split {
                let segment = if width < dip(425) { dip(46) } else { dip(54) };
                put(self.source, x, y, segment, field);
                put(self.rendered, x + segment + gap, y, segment, field);
                if narrow {
                    y += step;
                    right = r;
                }
            }
            let case = dip(34);
            put(self.next, right - btn, y, btn, field);
            put(self.previous, right - 2 * btn, y, btn, field);
            let end = right - 2 * btn - gap;
            let opt = x + if split && !narrow {
                if width < dip(425) { dip(100) } else { dip(116) }
            } else {
                0
            };
            put(self.word, opt, y, dip(44), field);
            let mut option_end = opt + dip(44);
            if !preview {
                put(self.range, option_end, y, dip(44), field);
                option_end += dip(44);
            }
            let count = (end - option_end).clamp(1, dip(128));
            put(self.count, end - count, y, count, field);
            y += step;
            let query_right = r;
            let input = if preview { x } else { x + btn };
            if !preview {
                put(self.toggle, x, y, btn, field);
            }
            let edit_h = line;
            let inset = (field - edit_h) / 2;
            // Reserve identical trailing columns so toggling replacement
            // never crowds the header or shifts the query options.
            let input_right = query_right - case - btn;
            let query_y = y + q * line / 2;
            put(self.regex, input_right, query_y, btn, field);
            put(self.match_case, input_right + btn, query_y, case, field);
            put(
                self.query,
                input + pad,
                y + inset,
                input_right - gap - input - 2 * pad,
                edit_h + q * line,
            );
            if replace {
                y += step + q * line;
                let value_y = y + v * line / 2;
                put(self.replace, input_right, value_y, btn, field);
                put(self.replace_all, input_right + btn, value_y, case, field);
                put(
                    self.value,
                    input + pad,
                    y + inset,
                    input_right - gap - input - 2 * pad,
                    edit_h + v * line,
                );
            }
            let (whole, range) = APP.with_borrow(|s| {
                let Some(a) = s.as_ref() else {
                    return (false, false);
                };
                let f = &a.find;
                (f.whole, f.scope_range.is_some())
            });
            crate::appearance::set_tab(self.word, whole);
            crate::appearance::set_tab(self.range, range);
            crate::appearance::set_tab(self.source, !preview);
            crate::appearance::set_tab(self.rendered, preview);
            crate::appearance::set_tab(self.toggle, mode == Mode::Replace);
        }
        for hwnd in all {
            if !places.iter().any(|(h, _, _)| *h == hwnd) {
                places.push((hwnd, RECT::default(), false));
            }
        }
        if mode.is_none() {
            unsafe {
                SendMessageW(self.tips, windows::Win32::UI::Controls::TTM_POP, None, None);
            }
        }
        let showing = mode.is_some() && !unsafe { IsWindowVisible(self.panel) }.as_bool();
        if showing {
            // Keep the controls as host children for native edit/IME routing.
            // Raise once, in paint order, never on every keystroke or resize.
            for h in all {
                unsafe {
                    let _ = SetWindowPos(
                        h,
                        Some(HWND_TOP),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }
        if crate::placement::batch(&places).is_some() && mode.is_some() {
            let font = crate::chrome::font(self.query);
            for h in all {
                unsafe {
                    SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
                }
                crate::repaint::control(h);
            }
        }
    }
}

// Repainting every sibling on each mouse move exposes erased strips over
// Scintilla and Direct2D. Composite only our own controls once per drag.
fn drag_layer(host: HWND, controls: Controls, panel: RECT) -> Option<HWND> {
    use windows::Win32::{
        Foundation::{POINT, SIZE},
        Graphics::Gdi::*,
    };
    let size = SIZE {
        cx: panel.right - panel.left,
        cy: panel.bottom - panel.top,
    };
    crate::chrome_paint::with_bitmap(size.cx, size.cy, |dc| unsafe {
        let mut parked = Vec::new();
        crate::appearance::fill(
            dc,
            &RECT {
                right: size.cx,
                bottom: size.cy,
                ..Default::default()
            },
            crate::appearance::current().chrome,
        );
        for hwnd in controls.windows() {
            if !IsWindowVisible(hwnd).as_bool() {
                continue;
            }
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect).ok()?;
            let x = rect.left - panel.left;
            let y = rect.top - panel.top;
            let saved = SaveDC(dc);
            let _ = SetViewportOrgEx(dc, x, y, None);
            IntersectClipRect(dc, 0, 0, rect.right - rect.left, rect.bottom - rect.top);
            SendMessageW(
                hwnd,
                WM_PRINT,
                Some(WPARAM(dc.0 as usize)),
                Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)),
            );
            let _ = RestoreDC(dc, saved);
            // Keep focus, capture and IME on the original HWNDs while parked.
            let left = x - size.cx - 8;
            parked.push((
                hwnd,
                RECT {
                    left,
                    top: y,
                    right: left + rect.right - rect.left,
                    bottom: y + rect.bottom - rect.top,
                },
                true,
            ));
        }
        let layer = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
            w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(host),
            None,
            None,
            None,
        )
        .ok()?;
        let dst = POINT {
            x: panel.left,
            y: panel.top,
        };
        if UpdateLayeredWindow(
            layer,
            None,
            Some(&dst),
            Some(&size),
            Some(dc),
            Some(&POINT::default()),
            Default::default(),
            None,
            ULW_OPAQUE,
        )
        .is_err()
        {
            let _ = DestroyWindow(layer);
            return None;
        }
        let _ = ShowWindow(layer, SW_SHOWNOACTIVATE);
        crate::placement::batch(&parked);
        Some(layer)
    })
}

// Drag the panel background as a unit. Keep the request in host DIPs so
// result navigation and reflow never overwrite the user's chosen position.
unsafe extern "system" fn panel_proc(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    host: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::{
        Foundation::{LRESULT, POINT},
        Graphics::Gdi::ScreenToClient,
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
            Shell::{DefSubclassProc, RemoveWindowSubclass},
        },
    };
    let host = HWND(host as *mut _);
    let x = l.0 as i16 as i32;
    let y = (l.0 >> 16) as i16 as i32;
    unsafe {
        match msg {
            WM_SETCURSOR => {
                if let Ok(cursor) = LoadCursorW(None, IDC_SIZEALL) {
                    SetCursor(Some(cursor));
                    return LRESULT(1);
                }
            }
            WM_LBUTTONDOWN => {
                APP.with_borrow_mut(|s| {
                    if let Some(a) = s.as_mut() {
                        a.find.drag = Some((x, y));
                    }
                });
                SetCapture(h);
                return LRESULT(0);
            }
            WM_MOUSEMOVE if w.0 & 1 != 0 => {
                if let Some(((dx, dy), controls, layer, limits)) = APP.with_borrow(|s| {
                    let f = &s.as_ref()?.find;
                    Some((f.drag?, f.controls?, f.layer, f.limits))
                }) {
                    let mut rect = RECT::default();
                    let _ = GetWindowRect(h, &mut rect);
                    let mut origin = POINT::default();
                    let _ = ScreenToClient(host, &mut origin);
                    let left = (rect.left + x - dx + origin.x).clamp(limits.left, limits.right);
                    let top = (rect.top + y - dy + origin.y).clamp(limits.top, limits.bottom);
                    let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(host).max(96) as i32;
                    let layer = layer.or_else(|| drag_layer(host, controls, rect));
                    APP.with_borrow_mut(|s| {
                        if let Some(a) = s.as_mut() {
                            a.find.layer = layer;
                            a.find.position =
                                Some(((left * 96 + dpi / 2) / dpi, (top * 96 + dpi / 2) / dpi));
                        }
                    });
                    if let Some(layer) = layer {
                        let _ = SetWindowPos(
                            layer,
                            None,
                            left - origin.x,
                            top - origin.y,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    } else {
                        layout(host);
                    }
                }
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED | WM_CANCELMODE => {
                let drag = APP.with_borrow_mut(|s| {
                    let f = &mut s.as_mut()?.find;
                    f.drag.take()?;
                    Some(f.layer.take())
                });
                if let Some(layer) = drag {
                    if msg != WM_CAPTURECHANGED {
                        let _ = ReleaseCapture();
                    }
                    if let Some(layer) = layer {
                        layout(host);
                        // Moving parked controls only queues WM_PAINT. Keep the opaque
                        // proxy until the host has painted and submitted the restored UI.
                        crate::repaint::flush_children(host);
                        let _ = windows::Win32::Graphics::Gdi::GdiFlush();
                        let _ = windows::Win32::Graphics::Dwm::DwmFlush();
                        let _ = DestroyWindow(layer);
                    }
                }
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(h, Some(panel_proc), 1);
            }
            _ => (),
        }
        DefSubclassProc(h, msg, w, l)
    }
}

pub fn paint(item: &windows::Win32::UI::Controls::DRAWITEMSTRUCT) {
    use crate::{appearance, chrome_paint};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
    let Some((controls, empty)) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        Some((app.find.controls?, app.find.miss))
    }) else {
        return;
    };
    let palette = appearance::current();
    let dpi = Geometry::of(item.hwndItem).map_or(96, |a| a.dpi);
    let px = |n| n * dpi / 96;
    let rect = item.rcItem;
    chrome_paint::buffered(item.hDC, &rect, palette.chrome, |dc| {
        let mut panel = rect;
        panel.bottom -= px(2);
        chrome_paint::rounded(
            dc,
            &rect,
            9.0,
            dpi,
            palette.chrome.mix(palette.ink, 14),
            None,
        );
        chrome_paint::rounded(dc, &panel, 9.0, dpi, palette.chrome, Some(palette.border));
        for x in [7, 11] {
            for y in [-5, 0, 5] {
                let left = px(x);
                let top = panel.bottom / 2 + px(y);
                chrome_paint::rounded(
                    dc,
                    &RECT {
                        left,
                        top,
                        right: left + px(2),
                        bottom: top + px(2),
                    },
                    1.0,
                    dpi,
                    palette.muted,
                    None,
                );
            }
        }
        unsafe {
            let mut parent = RECT::default();
            let _ = GetWindowRect(item.hwndItem, &mut parent);
            for edit in [controls.query, controls.value] {
                let mut b = RECT::default();
                if !IsWindowVisible(edit).as_bool() || GetWindowRect(edit, &mut b).is_err() {
                    continue;
                }
                let top = b.top - parent.top - (px(30) - px(21)) / 2;
                let field = RECT {
                    left: b.left - parent.left - px(8),
                    top,
                    right: b.right - parent.left + px(8),
                    bottom: top + px(30) + b.bottom - b.top - px(21),
                };
                let edge = if empty && edit == controls.query {
                    palette.ink.mix(palette.accent, 50)
                } else if GetFocus() == edit {
                    palette.accent
                } else {
                    palette.border
                };
                chrome_paint::rounded(dc, &field, 6.0, dpi, palette.editor, Some(edge));
            }
        }
    });
}
pub fn open(mode: Mode) {
    let Some(window) = (if mode == Mode::Replace {
        app::editing_window()
    } else {
        APP.with_borrow(|slot| slot.as_ref().filter(|a| a.can_search()).map(|a| a.window))
    }) else {
        return;
    };
    let existing = APP.with_borrow(|slot| slot.as_ref().and_then(|app| app.find.controls));
    let controls = match existing.map_or_else(|| Controls::new(window.host), Ok) {
        Ok(controls) => controls,
        Err(_) => {
            app::status("无法打开查找栏。");
            return;
        }
    };
    let focus = unsafe { GetFocus() };
    let already_open = APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return false;
        };
        app.sidebar_overlay = false;
        app.find.controls = Some(controls);
        let preview = mode == Mode::Find
            && app.show_preview
            && (!app.show_editor
                || focus == window.preview
                || (focus != window.editor && app.find.preview));
        app.find.scope(preview, &app.layout);

        app.find.mode.replace(mode).is_some()
    });
    layout(window.host);
    // Evidence for the sidebar repaint scope: opening the bar must not rebuild
    // the sidebar z-order, which would invalidate every sidebar window.
    app::log_event(
        "find_layout",
        serde_json::json!({"open": true, "restack": crate::sidebar::restack()}),
    );
    let preview = APP.with_borrow(|slot| slot.as_ref().unwrap().find.preview);
    if preview && !already_open {
        if let Some(selected) = APP
            .with_borrow(|slot| {
                let a = slot.as_ref()?;
                crate::preview_selection::preview_text(
                    &a.layout,
                    &a.visible_rows,
                    Some(a.preview_selection?),
                    4096,
                )
            })
            .filter(|s| !s.is_empty())
        {
            set_text(controls.query, &edit_text(&selected));
        }
    } else if !preview && !already_open && editor::single_selection(window.editor) {
        let range = editor::selection(window.editor).range();
        if !range.is_empty()
            && range.len() <= 4096
            && let Some(selected) = editor::snapshot(window.editor).get(range)
        {
            set_text(controls.query, &edit_text(selected));
        }
    }
    unsafe {
        let _ = SetFocus(Some(controls.query));
        SendMessageW(controls.query, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
    request(Action::Count, true);
}

pub fn close() {
    if let Some(c) = APP.with_borrow(|s| s.as_ref()?.find.controls) {
        let query = text(c.query);
        APP.with_borrow_mut(|s| {
            if let Some(a) = s.as_mut() {
                a.find.history[0].record(query);
                a.find.history[1].browsing = None;
            }
        });
    }
    if let Some(panel) = APP.with_borrow(|s| {
        let f = &s.as_ref()?.find;
        f.drag?;
        Some(f.controls?.panel)
    }) {
        unsafe {
            SendMessageW(panel, WM_CANCELMODE, None, None);
        }
    }
    let window = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        app.find.scope_range = None;
        app.find.scope_stale = false;
        app.find.mode = None;
        app.find.anchor_line = None;
        app.find.matches = Matches::default();
        app.find.reveal = false;
        app.find.invalidate();
        app.find.pending = None;
        app.find.waiting = false;
        Some(app.window)
    });
    if let Some(window) = window {
        layout(window.host);
        app::log_event(
            "find_layout",
            serde_json::json!({"open": false, "restack": crate::sidebar::restack()}),
        );
        refresh();
        let preview = APP.with_borrow(|slot| slot.as_ref().unwrap().find.preview);
        unsafe {
            let _ = SetFocus(Some(if preview {
                window.preview
            } else {
                window.editor
            }));
        }
    }
}

impl State {
    // A pane switch may change both the number and length of matches.
    // Carry a source line, never reuse a byte offset as a UTF-16 index.
    pub fn scope(&mut self, preview: bool, layout: &wimd_markdown::Layout) {
        if self.preview == preview {
            return;
        }
        self.anchor_line = self.matches.hits.get(self.matches.current).and_then(|h| {
            if preview {
                Some(h.row as usize)
            } else {
                layout
                    .blocks()
                    .get(h.row as usize)
                    .map(|b| b.source.start_line)
            }
        });
        self.preview = preview;

        if preview && self.mode.is_some() {
            self.mode = Some(Mode::Find);
        }
    }

    fn invalidate(&mut self) {
        self.generation += 1;
        if let Some((_, active)) = &self.active {
            active.store(true, Ordering::Relaxed);
        }
    }
}

// The multiline EDIT control does not send EN_CHANGE on WM_SETTEXT.
// Refresh programmatic selection fills just like typing or native paste.
unsafe extern "system" fn edit_proc(
    h: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    host: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    unsafe {
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(h, Some(edit_proc), 1);
        }
        if msg == WM_PASTE
            && let Some(value) = paste_text(h)
        {
            let wide = crate::wide(std::ffi::OsStr::new(&value));
            return SendMessageW(
                h,
                EM_REPLACESEL,
                Some(WPARAM(1)),
                Some(LPARAM(wide.as_ptr() as isize)),
            );
        }
        let result = DefSubclassProc(h, msg, wparam, lparam);
        if msg == WM_SETTEXT && result.0 != 0 {
            changed(HWND(host as *mut _), h, GetDlgCtrlID(h) == QUERY as i32);
        }
        result
    }
}

// LF-only clipboard data needs conversion before Win32 lays out the edit.
// Read only on an explicit paste, without changing the clipboard.
fn paste_text(owner: HWND) -> Option<String> {
    use windows::Win32::{
        Foundation::HGLOBAL,
        System::{
            DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::CF_UNICODETEXT,
        },
    };
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let value = GetClipboardData(CF_UNICODETEXT.0 as u32)
            .ok()
            .and_then(|handle| {
                let memory = HGLOBAL(handle.0);
                let size = GlobalSize(memory) / 2;
                let ptr = GlobalLock(memory).cast::<u16>();
                if ptr.is_null() {
                    return None;
                }
                let units = std::slice::from_raw_parts(ptr, size);
                let end = units.iter().position(|v| *v == 0).unwrap_or(size);
                let s = String::from_utf16_lossy(&units[..end]);
                let _ = GlobalUnlock(memory);
                Some(edit_text(&s))
            });
        let _ = CloseClipboard();
        value
    }
}

fn edit_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

fn line_counts(c: Controls) -> [i32; 2] {
    [c.query, c.value]
        .map(|h| unsafe { SendMessageW(h, EM_GETLINECOUNT, None, None).0.clamp(1, 5) as i32 })
}

// Keep potentially sensitive queries in this window only. Never remember
// intermediate debounce requests or persist search text in the profile.
#[derive(Default)]
struct History {
    entries: Vec<String>,
    browsing: Option<(usize, String)>,
    recalling: bool,
}

impl History {
    fn record(&mut self, value: String) {
        self.browsing = None;
        if value.is_empty() || value.len() > 16 * 1024 {
            return;
        }
        self.entries.retain(|s| s != &value);
        self.entries.insert(0, value);
        self.entries.truncate(20);
    }

    fn step(&mut self, current: String, older: bool) -> Option<String> {
        if older {
            let index = self.browsing.as_ref().map_or_else(
                || usize::from(self.entries.first() == Some(&current)),
                |(i, _)| i + 1,
            );
            let value = self.entries.get(index)?.clone();
            self.browsing.get_or_insert((index, current)).0 = index;
            Some(value)
        } else {
            let (index, original) = self.browsing.take()?;
            if index == 0 || (index == 1 && self.entries.first() == Some(&original)) {
                return Some(original);
            }
            self.browsing = Some((index - 1, original));
            self.entries.get(index - 1).cloned()
        }
    }
}

pub fn history_key(control: HWND, older: bool, force: bool) -> bool {
    let Some(index) = APP.with_borrow(|s| {
        let f = &s.as_ref()?.find;
        f.mode?;
        let c = f.controls?;
        if control == c.query {
            Some(0)
        } else if control == c.value {
            Some(1)
        } else {
            None
        }
    }) else {
        return false;
    };
    let current = text(control);
    let value = APP.with_borrow_mut(|s| {
        let h = &mut s.as_mut()?.find.history[index];
        if !force && h.browsing.is_none() && current.contains(['\n', '\r']) {
            return None;
        }
        let value = h.step(current, older)?;
        h.recalling = true;
        Some(value)
    });
    let Some(value) = value else { return false };
    // WM_SETTEXT synchronously sends EN_CHANGE back to the parent.
    set_text(control, &value);
    unsafe {
        SendMessageW(control, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            a.find.history[index].recalling = false;
        }
    });
    true
}

pub fn changed(host: HWND, control: HWND, query: bool) {
    let Some(c) = APP.with_borrow(|s| s.as_ref()?.find.controls) else {
        return;
    };
    let counts = line_counts(c);
    if APP.with_borrow_mut(|s| {
        let history = &mut s.as_mut().unwrap().find.history[usize::from(!query)];
        if !history.recalling {
            history.browsing = None;
        }
        std::mem::replace(&mut s.as_mut().unwrap().find.lines, counts) != counts
    }) {
        layout(host);
        unsafe {
            SendMessageW(control, EM_SCROLLCARET, None, None);
        }
    }
    if query {
        request(Action::Count, true);
    }
}

pub fn newline(h: HWND) -> bool {
    if !APP.with_borrow(|s| {
        s.as_ref()
            .and_then(|a| a.find.controls)
            .is_some_and(|c| h == c.query || h == c.value)
    }) {
        return false;
    }
    unsafe {
        SendMessageW(
            h,
            EM_REPLACESEL,
            Some(WPARAM(1)),
            Some(LPARAM(w!("\r\n").0 as isize)),
        );
    }
    true
}

pub fn tab_or_enter(control: HWND, backwards: bool, tab: bool) -> Option<usize> {
    let (controls, mode) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        Some((app.find.controls?, app.find.mode?))
    })?;
    let mut order = controls.tab_order(mode);
    order.retain(|h| unsafe { IsWindowVisible(*h).as_bool() });
    let index = order.iter().position(|&item| item == control)?;
    if tab {
        let next = if backwards {
            (index + order.len() - 1) % order.len()
        } else {
            (index + 1) % order.len()
        };
        unsafe {
            let _ = SetFocus(Some(order[next]));
        }
        return Some(0);
    }
    if control == controls.query {
        Some(if backwards { PREVIOUS } else { NEXT })
    } else if control == controls.value {
        Some(REPLACE)
    } else {
        unsafe {
            SendMessageW(control, BM_CLICK, None, None);
        }
        Some(0)
    }
}

pub fn is_open(host: HWND) -> bool {
    APP.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|app| app.window.host == host && app.find.mode.is_some())
    })
}

pub fn document_changed() {
    // Never silently broaden a stale selection to a document-wide replace.
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            a.find.scope_stale = a.find.scope_range.is_some();
        }
    });
    schedule(Action::Count, true, true);
}

pub fn request(action: Action, debounce: bool) {
    // Cached F3/Next navigation never dispatches a worker request.
    if action != Action::Count
        && let Some(c) = APP.with_borrow(|s| {
            let f = &s.as_ref()?.find;
            f.mode?;
            f.controls
        })
    {
        let query = text(c.query);
        let value = matches!(action, Action::Replace | Action::ReplaceAll).then(|| text(c.value));
        APP.with_borrow_mut(|s| {
            if let Some(a) = s.as_mut() {
                a.find.history[0].record(query);
                if let Some(value) = value {
                    a.find.history[1].record(value);
                }
            }
        });
    }
    schedule(action, debounce, false);
}

fn schedule(action: Action, debounce: bool, passive: bool) {
    if matches!(action, Action::Next | Action::Previous)
        && APP.with_borrow_mut(|slot| {
            let Some(a) = slot.as_mut() else { return false };
            let m = &mut a.find.matches;
            let n = m.hits.len();
            if n == 0 || a.find.pending.is_some() || a.find.active.is_some() {
                return false;
            }
            m.current = (m.current + if action == Action::Next { 1 } else { n - 1 }) % n;
            true
        })
    {
        show_hit(true);
        return;
    }
    let window = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.find.mode.is_none()
            || !app.can_search()
            || (matches!(action, Action::Replace | Action::ReplaceAll)
                && (app.find.preview || app.find.mode != Some(Mode::Replace)))
        {
            return None;
        }
        app.find.invalidate();
        app.find.pending = Some(action);
        app.find.passive = passive;
        if passive {
            app.find.anchor_line = None;
        }
        app.find.miss = false;
        app.find.reveal = false;
        if action != Action::Replace {
            app.find.matches = Matches::default();
        }
        app.find.waiting = debounce;
        Some((app.window.host, app.find.controls?.count))
    });
    if let Some((host, count)) = window {
        refresh();
        set_text(count, "查找中…");
        unsafe {
            let _ = KillTimer(Some(host), TIMER);
        }
        if debounce {
            unsafe {
                SetTimer(Some(host), TIMER, 90, None);
            }
        } else {
            dispatch();
        }
    }
}

pub fn timer() {
    APP.with_borrow_mut(|slot| {
        if let Some(app) = slot.as_mut() {
            app.find.waiting = false;
        }
    });
    dispatch();
}

pub fn focus_changed() {
    if let Some(c) = APP.with_borrow(|s| s.as_ref()?.find.controls) {
        crate::repaint::control(c.panel);
    }
}
pub fn parsed() {
    dispatch();
}
fn dispatch() {
    let task = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.find.mode.is_none()
            || app.find.active.is_some()
            || app.find.waiting
            || (app.find.preview && app.parsed_revision != Some(app.revision))
            || !app.can_search()
        {
            return None;
        }
        let action = app.find.pending.take()?;
        let cancel = Arc::new(AtomicBool::new(false));
        let generation = app.find.generation;
        app.find.active = Some((generation, cancel.clone()));
        Some((
            app.window.editor,
            app.find.controls?,
            app.revision,
            generation,
            action,
            cancel,
            app.find.preview.then(|| app.layout.clone()),
            app.find.matches.hits.get(app.find.matches.current).copied(),
        ))
    });
    let Some((editor, controls, revision, generation, action, cancel, preview, hit)) = task else {
        return;
    };
    let (whole, scope, stale) = APP.with_borrow(|s| {
        let f = &s.as_ref().unwrap().find;
        (f.whole, f.scope_range.clone(), f.scope_stale && !f.preview)
    });
    let query = text(controls.query);
    if query.is_empty() || stale {
        APP.with_borrow_mut(|slot| {
            if let Some(app) = slot.as_mut() {
                app.find.active = None;
            }
        });
        set_text(
            controls.count,
            if stale {
                "请重选选区"
            } else {
                "输入查找词"
            },
        );
        return;
    }
    let request = Request {
        whole,
        scope,
        query,
        replacement: if matches!(action, Action::Replace | Action::ReplaceAll) {
            text(controls.value)
        } else {
            String::new()
        },
        selection: hit.map_or_else(
            || editor::selection(editor),
            |h| crate::editing::Selection {
                anchor: h.range().start,
                caret: h.range().end,
            },
        ),
        document: if preview.is_some() {
            Arc::default()
        } else {
            app::source_snapshot(editor)
        },
        preview,
        regex: unsafe { SendMessageW(controls.regex, BM_GETCHECK, None, None).0 != 0 },
        match_case: unsafe { SendMessageW(controls.match_case, BM_GETCHECK, None, None).0 != 0 },
        action,
    };
    APP.with_borrow(|slot| {
        if let Some(app) = slot.as_ref() {
            app.worker.find(generation, revision, request, cancel);
        }
    });
}

pub fn complete(
    generation: u64,
    revision: u64,
    action: Action,
    outcome: std::result::Result<Outcome, &'static str>,
) {
    let target = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app
            .find
            .active
            .as_ref()
            .is_none_or(|(id, _)| *id != generation)
        {
            return None;
        }
        app.find.active = None;
        if app.find.generation != generation
            || app.revision != revision
            || app.find.mode.is_none()
            || !app.can_search()
        {
            return None;
        }
        Some((app.window.editor, app.find.controls?))
    });
    if let Some((editor, controls)) = target {
        match outcome {
            Ok(Outcome { total: 0, .. }) => {
                APP.with_borrow_mut(|slot| {
                    let f = &mut slot.as_mut().unwrap().find;
                    f.miss = true;
                    f.matches = Default::default();
                });
                refresh();
                set_text(controls.count, "无匹配")
            }
            Ok(Outcome {
                total,
                edit: Some(edit),
                replaced,
                ..
            }) => {
                set_text(controls.count, &format!("{total} 处"));
                if editor::single_selection(editor) && !editor::composing(editor) {
                    let adjusted = APP.with_borrow(|s| {
                        let r = s.as_ref()?.find.scope_range.clone()?;
                        Some(r.start..r.end - edit.range.len() + edit.text.len())
                    });
                    editor::apply_edit(editor, &edit, action == Action::ReplaceAll);
                    APP.with_borrow_mut(|s| {
                        if let Some(a) = s.as_mut() {
                            a.find.scope_range = adjusted;
                            a.find.scope_stale = false;
                        }
                    });
                    app::status(&format!("已替换 {replaced} 处。"));
                } else {
                    app::status("请先结束输入法组词或退出矩形、多重选区，再执行替换。");
                }
            }
            Ok(Outcome {
                hits,
                rows,
                continuations,
                ..
            }) if !hits.is_empty() => {
                let cursor = editor::selection(editor).range().start;
                APP.with_borrow_mut(|slot| {
                    let a = slot.as_mut().unwrap();
                    let f = &mut a.find;
                    let anchor_line = f.anchor_line.take();
                    let index = hits.partition_point(|h| {
                        if let Some(line) = anchor_line {
                            let row = if f.preview {
                                a.layout.row_at_line(line)
                            } else {
                                line
                            };
                            (h.row as usize) < row
                        } else if f.preview {
                            (h.row as usize) < a.preview_start
                        } else {
                            (h.start as usize) < cursor
                        }
                    });
                    let current = if action == Action::Previous {
                        (index + hits.len() - 1) % hits.len()
                    } else {
                        index % hits.len()
                    };
                    f.matches = Matches {
                        hits: hits.into(),
                        continuations: continuations.into(),
                        current,
                        rows,
                    };
                });
                show_hit(action != Action::Count);
            }
            Ok(Outcome { total, located, .. }) => {
                if let Some(hit) = located {
                    set_text(controls.count, &format!("{}/{total}", hit.ordinal));
                    editor::select(
                        editor,
                        crate::editing::Selection {
                            anchor: hit.range.start,
                            caret: hit.range.end,
                        },
                    );
                } else {
                    set_text(controls.count, &format!("{total} 处"));
                }
            }
            Err("capture") => set_text(controls.count, "捕获组有误"),
            Err("regex") => set_text(controls.count, "正则有误"),
            Err("size") => set_text(controls.count, "替换结果过大"),
            Err("cancelled") => (),
            Err(_) => set_text(controls.count, "查找词过长"),
        }
    }
    dispatch();
}

pub fn button(id: usize) {
    if id == RANGE {
        let Some((ed, active)) = APP.with_borrow(|s| {
            let a = s.as_ref()?;
            Some((a.window.editor, a.find.scope_range.is_some()))
        }) else {
            return;
        };
        let range = editor::selection(ed).range();
        if !active && (range.is_empty() || !editor::single_selection(ed)) {
            app::status("请先在编辑区选中一段文字。");
            return;
        }
        APP.with_borrow_mut(|s| {
            if let Some(a) = s.as_mut() {
                a.find.scope_range = (!active).then_some(range);
                a.find.scope_stale = false;
            }
        });
    }
    let Some((w, c, case, regex, changed)) = APP.with_borrow_mut(|slot| {
        let a = slot.as_mut()?;
        let f = &mut a.find;
        let c = f.controls?;
        let mode = f.mode?;
        let before = f.preview;
        match id {
            WORD => f.whole = !f.whole,
            RANGE => {}
            REGEX => f.regex = !f.regex,
            CASE => f.case_sensitive = !f.case_sensitive,
            TOGGLE if !before => {
                f.mode = Some(if mode == Mode::Find {
                    Mode::Replace
                } else {
                    Mode::Find
                })
            }
            SOURCE | RENDERED if a.show_editor && a.show_preview => {
                f.scope(id == RENDERED, &a.layout);
            }
            _ => return None,
        }
        Some((a.window, c, f.case_sensitive, f.regex, before != f.preview))
    }) else {
        return;
    };
    crate::appearance::set_tab(c.match_case, case);
    crate::appearance::set_tab(c.regex, regex);
    layout(w.host);
    unsafe {
        let _ = SetFocus(Some(c.query));
    }
    if changed || matches!(id, CASE | REGEX | WORD | RANGE) {
        request(Action::Count, false);
    }
}

fn show_hit(select: bool) {
    let Some((w, c, preview, hit, label)) = APP.with_borrow_mut(|slot| {
        let a = slot.as_mut()?;
        let f = &mut a.find;
        let m = &f.matches;
        f.reveal = f.preview && (select || !f.passive);
        Some((
            a.window,
            f.controls?,
            f.preview,
            *m.hits.get(m.current)?,
            format!("{}/{}", m.current + 1, m.hits.len()),
        ))
    }) else {
        return;
    };
    set_text(c.count, &label);
    // Live recounts after typing must not scroll either pane away from the caret.
    if !select && APP.with_borrow(|s| s.as_ref().is_some_and(|a| a.find.passive)) {
        refresh();
        return;
    }
    if preview {
        app::reveal_match(hit.row as usize);
    } else {
        let r = hit.range();
        if select && editor::single_selection(w.editor) && !editor::composing(w.editor) {
            editor::select(
                w.editor,
                crate::editing::Selection {
                    anchor: r.start,
                    caret: r.end,
                },
            );
        } else {
            editor::call(w.editor, SCI_SCROLLRANGE, r.end, r.start as isize);
        }
    }
    refresh();
}
fn refresh() {
    if let Some((w, c)) = APP.with_borrow(|slot| {
        let a = slot.as_ref()?;
        Some((a.window, a.find.controls?))
    }) {
        for h in [w.preview_scroll, w.editor_scroll, c.panel] {
            crate::repaint::control(h);
        }
        if APP.with_borrow(|s| {
            s.as_ref()
                .is_some_and(|a| a.find.preview || a.preview_frame.has_search())
        }) {
            crate::repaint::control(w.preview);
        }
        paint_source();
    }
}

// Scintilla stores indicator ranges in the document. Limit work to visible
// lines even when the same word occurs throughout a large file.
pub fn paint_source() {
    let Some((e, m, old)) = APP.with_borrow(|slot| {
        let a = slot.as_ref()?;
        let f = &a.find;
        if f.painted.is_none() && (f.preview || f.matches.hits.is_empty()) {
            return None;
        }
        Some((
            a.window.editor,
            if f.preview {
                Matches::default()
            } else {
                f.matches.clone()
            },
            f.painted,
        ))
    }) else {
        return;
    };
    let call = |id, w, l| editor::call(e, id, w, l).max(0) as usize;
    let start = editor::first_source_line(e);
    let end = call(
        editor::SCI_DOCLINEFROMVISIBLE,
        call(editor::SCI_GETFIRSTVISIBLELINE, 0, 0) + call(editor::SCI_LINESONSCREEN, 0, 0) + 1,
        0,
    )
    .max(start + 1);
    let key = (!m.hits.is_empty()).then_some((start, end, m.current));
    if key == old {
        return;
    }
    APP.with_borrow_mut(|slot| slot.as_mut().unwrap().find.painted = key);
    let accent = crate::appearance::current().accent.rgb().0;
    for id in [8, 9] {
        call(SCI_SETINDICATORCURRENT, id, 0);
        call(
            SCI_INDICATORCLEARRANGE,
            0,
            call(SCI_GETLENGTH, 0, 0) as isize,
        );
        if key.is_some() {
            call(SCI_INDICSETSTYLE, id, 7);
            call(SCI_INDICSETFORE, id, accent as isize);
            call(SCI_INDICSETUNDER, id, 1);
            call(SCI_INDICSETALPHA, id, if id == 9 { 105 } else { 48 });
            call(SCI_INDICSETOUTLINEALPHA, id, if id == 9 { 240 } else { 70 });
        }
    }
    // A multiline match starting above the viewport can still be visible.
    let from = m
        .hits
        .partition_point(|h| (h.row as usize) < start)
        .saturating_sub(1);
    for (i, h) in m.hits[from..]
        .iter()
        .take_while(|h| h.row as usize <= end)
        .enumerate()
    {
        call(
            SCI_SETINDICATORCURRENT,
            8 + usize::from(i + from == m.current),
            0,
        );
        call(
            SCI_INDICATORFILLRANGE,
            h.start as usize,
            (h.end - h.start) as isize,
        );
    }
}

pub fn marks(dc: windows::Win32::Graphics::Gdi::HDC, rect: RECT, preview: bool) {
    let Some(m) = APP.with_borrow(|slot| {
        let f = &slot.as_ref()?.find;
        (f.preview == preview && !f.matches.hits.is_empty()).then(|| f.matches.clone())
    }) else {
        return;
    };
    let height = rect.bottom.max(1) as usize;
    let mut i = 0;
    while let Some(hit) = m.hits.get(i) {
        // Preview markers use the same weighted rows as the draggable thumb.
        let (y, next) = if preview {
            APP.with_borrow(|slot| {
                let app = slot.as_ref().unwrap();
                let y = app.preview_mark(hit.row as usize, height);
                let end = i + m.hits[i..]
                    .partition_point(|h| app.preview_mark(h.row as usize, height) <= y);
                (y, end)
            })
        } else {
            let y = hit.row as usize * height / m.rows.max(1);
            let limit = ((y + 1) * m.rows.max(1)).div_ceil(height);
            (
                y,
                i + m.hits[i..].partition_point(|h| (h.row as usize) < limit),
            )
        };
        let active = (i..next).contains(&m.current);
        crate::appearance::fill(
            dc,
            &RECT {
                left: 0,
                top: y as i32,
                right: if active { rect.right } else { 3 },
                bottom: y as i32 + 2,
            },
            crate::appearance::current().accent,
        );
        i = next;
    }
}

fn text(window: HWND) -> String {
    unsafe {
        let length = GetWindowTextLengthW(window).max(0) as usize;
        let mut buffer = vec![0u16; length + 1];
        let count = GetWindowTextW(window, &mut buffer).max(0) as usize;
        String::from_utf16_lossy(&buffer[..count])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{GetUpdateRect, ValidateRect};

    #[test]
    fn history_restores_unsubmitted_text() {
        let mut h = History::default();
        for v in ["a", "b", "a"] {
            h.record(v.into());
        }
        assert_eq!(h.entries.len(), 2);
        assert_eq!(h.step("new".into(), true).unwrap(), "a");
        assert_eq!(h.step("a".into(), true).unwrap(), "b");
        assert_eq!(h.step("b".into(), false).unwrap(), "a");
        assert_eq!(h.step("a".into(), false).unwrap(), "new");
        assert_eq!(h.step("a".into(), true).unwrap(), "b");
        assert_eq!(h.step("b".into(), false).unwrap(), "a");
    }
    #[test]
    fn find_buttons_follow_shared_input_and_skip_redundant_layout() {
        unsafe {
            let host = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN,
                -30000,
                -30000,
                640,
                220,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let bar = Controls::new(host).unwrap();
            assert_eq!(
                SendMessageW(
                    bar.tips,
                    windows::Win32::UI::Controls::TTM_GETTOOLCOUNT,
                    None,
                    None
                )
                .0,
                12
            );
            let area = Geometry::of(host).unwrap();
            for (width, mode) in [(560, Mode::Find), (310, Mode::Replace), (560, Mode::Find)] {
                bar.arrange(
                    &area,
                    RECT {
                        right: width,
                        bottom: 220,
                        ..Default::default()
                    },
                    Some(mode),
                    true,
                    false,
                    None,
                );
                assert_eq!(IsWindowVisible(bar.value).as_bool(), mode == Mode::Replace);
                let _ = ValidateRect(Some(bar.next), None);
                bar.arrange(
                    &area,
                    RECT {
                        right: width,
                        bottom: 220,
                        ..Default::default()
                    },
                    Some(mode),
                    true,
                    false,
                    None,
                );
                assert!(!GetUpdateRect(bar.next, None, false).as_bool());
            }
            let point = LPARAM((8 << 16) | 8);
            SendMessageW(bar.next, WM_LBUTTONDBLCLK, Some(WPARAM(1)), Some(point));
            let pressed = SendMessageW(bar.next, BM_GETSTATE, None, None).0 & 4 != 0;
            SendMessageW(bar.next, WM_CANCELMODE, None, None);
            bar.arrange(&area, RECT::default(), None, false, false, None);
            assert!(!IsWindowVisible(bar.next).as_bool());
            crate::placement::forget_children(host);
            DestroyWindow(host).unwrap();
            assert!(
                pressed,
                "find buttons must use the common second-press path"
            );
        }
    }
}
