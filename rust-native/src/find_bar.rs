use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        Graphics::Gdi::{DEFAULT_GUI_FONT, GetStockObject},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{EM_SETCUEBANNER, EM_SETSEL},
            Input::KeyboardAndMouse::SetFocus,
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

pub const TIMER: usize = 3;
pub const QUERY: usize = 180;
pub const VALUE: usize = 181;
pub const PREVIOUS: usize = 182;
pub const NEXT: usize = 183;
pub const CASE: usize = 184;
pub const CLOSE: usize = 185;
pub const REPLACE: usize = 186;
pub const REPLACE_ALL: usize = 187;
const COUNT: usize = 188;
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
    generation: u64,
    active: Option<(u64, Arc<AtomicBool>)>,
    pending: Option<Action>,
    waiting: bool,
}

#[derive(Clone, Copy)]
pub struct Controls {
    pub query: HWND,
    value: HWND,
    previous: HWND,
    next: HWND,
    match_case: HWND,
    close: HWND,
    replace: HWND,
    replace_all: HWND,
    count: HWND,
}

impl Controls {
    fn new(host: HWND) -> Result<Self> {
        let module = unsafe { GetModuleHandleW(None)? };
        let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
        let mut children = Vec::new();
        let mut child = |class, title, id: usize, style, ex_style| unsafe {
            let window = CreateWindowExW(
                ex_style,
                class,
                title,
                WS_CHILD | style,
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
            let text_style = WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
            Ok(Self {
                query: child(w!("EDIT"), w!(""), QUERY, text_style, WS_EX_CLIENTEDGE)?,
                value: child(w!("EDIT"), w!(""), VALUE, text_style, WS_EX_CLIENTEDGE)?,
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
                match_case: child(
                    w!("BUTTON"),
                    w!("区分大小写"),
                    CASE,
                    WS_TABSTOP | WINDOW_STYLE((BS_PUSHLIKE | BS_AUTOCHECKBOX) as u32),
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
                    CENTER_STATIC_VERTICALLY,
                    WINDOW_EX_STYLE(0),
                )?,
            })
        })();
        match result {
            Ok(controls) => {
                unsafe {
                    SendMessageW(
                        controls.query,
                        EM_SETCUEBANNER,
                        Some(WPARAM(1)),
                        Some(LPARAM(w!("查找文字").0 as isize)),
                    );
                    SendMessageW(
                        controls.value,
                        EM_SETCUEBANNER,
                        Some(WPARAM(1)),
                        Some(LPARAM(w!("替换为").0 as isize)),
                    );
                }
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

    fn tab_order(self, mode: Mode) -> Vec<HWND> {
        let mut order = vec![self.query, self.previous, self.next, self.match_case];
        if mode == Mode::Replace {
            order.extend([self.value, self.replace, self.replace_all]);
        }
        order.push(self.close);
        order
    }

    pub fn owns(self, control: HWND) -> bool {
        self.tab_order(Mode::Replace).contains(&control)
    }

    pub fn arrange(self, area: &Geometry, x: i32, y: i32, width: i32, mode: Option<Mode>) -> i32 {
        // A sidebar layout also visits this bar. Commit only changed children
        // together, so unrelated tab changes cannot repaint the search fields.
        let mut placements = Vec::with_capacity(9);
        let Some(mode) = mode else {
            for control in self
                .tab_order(Mode::Replace)
                .into_iter()
                .chain([self.count])
            {
                placements.push((control, RECT::default(), false));
            }
            crate::placement::batch(&placements);
            return 0;
        };
        let dip = |value| area.scale(value);
        let compact = width < dip(385);
        let row = dip(31);
        let inset = dip(6);
        let mut content_top = y + dip(2);
        let mut left = x + inset;
        let right = x + width - inset;
        let gap = dip(4);
        let mut place = |control, x, y, width: i32| {
            placements.push((
                control,
                RECT {
                    left: x,
                    top: y,
                    right: x + width.max(1),
                    bottom: y + dip(25),
                },
                true,
            ));
        };
        let button_total = dip(46) * 2 + dip(78) + gap * 3;
        let close_width = dip(38);
        let count_width = dip(72);
        let query_width = right
            - left
            - close_width
            - gap
            - count_width
            - if compact { gap } else { button_total };
        place(self.query, left, content_top, query_width);
        place(self.close, right - close_width, content_top, close_width);
        if compact {
            place(
                self.count,
                right - close_width - gap - count_width,
                content_top,
                count_width,
            );
            content_top += row;
        } else {
            left += query_width + gap;
        }
        for (control, width) in [
            (self.previous, dip(46)),
            (self.next, dip(46)),
            (self.match_case, dip(78)),
        ] {
            place(control, left, content_top, width);
            left += width + gap;
        }
        if !compact {
            place(
                self.count,
                left,
                content_top,
                (right - left - close_width - gap).min(count_width),
            );
        }
        if mode == Mode::Replace {
            content_top += row;
            let replace_left = right - dip(53) - dip(75) - gap;
            place(
                self.value,
                x + inset,
                content_top,
                replace_left - x - inset - gap,
            );
            place(self.replace, replace_left, content_top, dip(53));
            place(self.replace_all, right - dip(75), content_top, dip(75));
        } else {
            for control in [self.value, self.replace, self.replace_all] {
                placements.push((control, RECT::default(), false));
            }
        }
        crate::placement::batch(&placements);
        row * (1 + i32::from(compact) + i32::from(mode == Mode::Replace))
    }
}

pub fn open(mode: Mode) {
    let Some(window) = app::editing_window() else {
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
    let already_open = APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return false;
        };
        app.find.controls = Some(controls);
        app.find.mode.replace(mode).is_some()
    });
    layout(window.host);
    // Evidence for the sidebar repaint scope: opening the bar must not rebuild
    // the sidebar z-order, which would invalidate every sidebar window.
    app::log_event(
        "find_layout",
        serde_json::json!({"open": true, "restack": crate::sidebar::restack()}),
    );
    if !already_open && editor::single_selection(window.editor) {
        let range = editor::selection(window.editor).range();
        if !range.is_empty()
            && range.len() <= 4096
            && let Some(selected) = editor::snapshot(window.editor).get(range)
            && !selected.contains(['\r', '\n'])
        {
            set_text(controls.query, selected);
        }
    }
    unsafe {
        let _ = SetFocus(Some(controls.query));
        SendMessageW(controls.query, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
    request(Action::Count, true);
}

pub fn close() {
    let window = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        app.find.mode = None;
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
        app::focus_current();
    }
}

impl State {
    fn invalidate(&mut self) {
        self.generation += 1;
        if let Some((_, active)) = &self.active {
            active.store(true, Ordering::Relaxed);
        }
    }
}

pub fn tab_or_enter(control: HWND, backwards: bool, tab: bool) -> Option<usize> {
    let (controls, mode) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        Some((app.find.controls?, app.find.mode?))
    })?;
    let order = controls.tab_order(mode);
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
        slot.as_ref().is_some_and(|app| {
            app.window.host == host && app.show_editor && app.find.mode.is_some()
        })
    })
}

pub fn request(action: Action, debounce: bool) {
    let window = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.find.mode.is_none() || !app.show_editor || !app.can_search() {
            return None;
        }
        app.find.invalidate();
        app.find.pending = Some(action);
        app.find.waiting = debounce;
        Some((app.window.host, app.find.controls?.count))
    });
    if let Some((host, count)) = window {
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

fn dispatch() {
    let task = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.find.mode.is_none()
            || app.find.active.is_some()
            || app.find.waiting
            || !app.show_editor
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
        ))
    });
    let Some((editor, controls, revision, generation, action, cancel)) = task else {
        return;
    };
    let query = text(controls.query);
    if query.is_empty() {
        APP.with_borrow_mut(|slot| {
            if let Some(app) = slot.as_mut() {
                app.find.active = None;
            }
        });
        set_text(controls.count, "输入查找词");
        return;
    }
    let request = Request {
        query,
        replacement: text(controls.value),
        selection: editor::selection(editor),
        document: editor::snapshot(editor),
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
            || !app.show_editor
            || !app.can_search()
        {
            return None;
        }
        Some((app.window.editor, app.find.controls?))
    });
    if let Some((editor, controls)) = target {
        match outcome {
            Ok(Outcome { total: 0, .. }) => set_text(controls.count, "无匹配"),
            Ok(Outcome {
                total,
                edit: Some(edit),
                replaced,
                ..
            }) => {
                set_text(controls.count, &format!("{total} 处"));
                if editor::single_selection(editor) && !editor::composing(editor) {
                    editor::apply_edit(editor, &edit, action == Action::ReplaceAll);
                    app::status(&format!("已替换 {replaced} 处。"));
                } else {
                    app::status("请先结束输入法组词或退出矩形、多重选区，再执行替换。");
                }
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
            Err("size") => set_text(controls.count, "替换结果过大"),
            Err("cancelled") => (),
            Err(_) => set_text(controls.count, "查找词过长"),
        }
    }
    dispatch();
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
            let area = Geometry::of(host).unwrap();
            for (width, mode) in [(560, Mode::Find), (310, Mode::Replace), (560, Mode::Find)] {
                bar.arrange(&area, 0, 0, width, Some(mode));
                assert_eq!(IsWindowVisible(bar.value).as_bool(), mode == Mode::Replace);
                let _ = ValidateRect(Some(bar.next), None);
                bar.arrange(&area, 0, 0, width, Some(mode));
                assert!(!GetUpdateRect(bar.next, None, false).as_bool());
            }
            let point = LPARAM((8 << 16) | 8);
            SendMessageW(bar.next, WM_LBUTTONDBLCLK, Some(WPARAM(1)), Some(point));
            let pressed = SendMessageW(bar.next, BM_GETSTATE, None, None).0 & 4 != 0;
            SendMessageW(bar.next, WM_CANCELMODE, None, None);
            bar.arrange(&area, 0, 0, 560, None);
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
