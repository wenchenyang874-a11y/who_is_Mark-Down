//! Formatting commands share the editor's undo and selection path.
use crate::{Geometry, Window, app, appearance, chrome, editing::Format, editor, placement};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        UI::{Controls::*, Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
    },
    core::{PCWSTR, PWSTR, Result, w},
};

pub const FIRST: usize = 300;
pub const MORE: usize = 320;
pub const TOGGLE: usize = 321;
pub const HEIGHT: i32 = 42;
const ITEMS: [(PCWSTR, PCWSTR, i32); 21] = [
    (w!("H1"), w!("一级标题 (Ctrl+1)"), 34),
    (w!("H2"), w!("二级标题 (Ctrl+2)"), 34),
    (w!("H3"), w!("三级标题 (Ctrl+3)"), 34),
    (w!("H4"), w!("四级标题 (Ctrl+4)"), 34),
    (w!("H5"), w!("五级标题 (Ctrl+5)"), 34),
    (w!("H6"), w!("六级标题 (Ctrl+6)"), 34),
    (w!("B"), w!("粗体 (Ctrl+B)"), 30),
    (w!("I"), w!("斜体 (Ctrl+I)"), 30),
    (w!("S"), w!("删除线 (Ctrl+Shift+X)"), 30),
    (w!("引用"), w!("引用 (Ctrl+Shift+9)"), 30),
    (w!("</>"), w!("行内代码 (Ctrl+E)"), 40),
    (w!("代码块"), w!("代码块 (Ctrl+Shift+K)"), 60),
    (w!("链接"), w!("链接 (Ctrl+K)"), 46),
    (w!("图片"), w!("选择本地图片 (Ctrl+Shift+I)"), 46),
    (w!("• 列表"), w!("无序列表 (Ctrl+Shift+8)"), 58),
    (w!("1. 列表"), w!("有序列表 (Ctrl+Shift+7)"), 62),
    (w!("编号样式"), w!("有序列表编号样式"), 24),
    (w!("☑ 任务"), w!("任务列表 (Ctrl+Shift+L)"), 64),
    (w!("表格"), w!("插入表格"), 44),
    (w!("—"), w!("插入分割线"), 34),
    (w!("更多"), w!("更多格式"), 54),
];
#[derive(Clone, Copy)]
pub struct Bar {
    buttons: [HWND; 21],
    tips: HWND,
}
impl Bar {
    pub fn new(host: HWND) -> Result<Self> {
        unsafe {
            let tips = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                TOOLTIPS_CLASSW,
                None,
                WS_POPUP | WINDOW_STYLE(TTS_NOPREFIX),
                0,
                0,
                0,
                0,
                Some(host),
                None,
                None,
                None,
            )?;
            let mut buttons = [HWND::default(); 21];
            for (i, &(label, tip, _)) in ITEMS.iter().enumerate() {
                let style = appearance::BUTTON | WS_CLIPSIBLINGS;
                let h = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("BUTTON"),
                    label,
                    WS_CHILD | style,
                    0,
                    0,
                    0,
                    0,
                    Some(host),
                    Some(HMENU((FIRST + i) as *mut _)),
                    None,
                    None,
                )?;
                appearance::initialize_child(h, style);
                appearance::set_button_role(h, appearance::ButtonRole::Quiet);
                buttons[i] = h;
                let tool = TTTOOLINFOW {
                    cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
                    hwnd: host,
                    uId: h.0 as usize,
                    uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                    lpszText: PWSTR(tip.0.cast_mut()),
                    ..Default::default()
                };
                SendMessageW(
                    tips,
                    TTM_ADDTOOLW,
                    None,
                    Some(LPARAM(&tool as *const _ as isize)),
                );
            }
            Ok(Self { buttons, tips })
        }
    }
    pub fn fonts(self, host: HWND) {
        let font = chrome::font(host);
        for h in self.buttons.into_iter().chain([self.tips]) {
            unsafe {
                SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
            }
        }
    }
    pub fn arrange(self, area: &Geometry, left: i32, top: i32, visible: bool) {
        if visible {
            chrome::style_tips(self.tips, self.buttons[0], area);
        }
        let px = |v| area.scale(v);
        let gap = |i| {
            if matches!(i, 6 | 11 | 14 | 18) {
                px(8)
            } else {
                0
            }
        };
        let mut x = left + px(11);
        let mut overflow = false;
        // Measure with the same per-button rounding as placement at fractional DPI.
        let end = ITEMS[..20]
            .iter()
            .enumerate()
            .fold(x, |pos, (i, item)| pos + gap(i) + px(item.2) + px(1));
        let fits = end <= area.width - px(10);
        let mut places = Vec::new();
        for (i, &(_, _, width)) in ITEMS.iter().enumerate() {
            x += gap(i);
            let more = i == 20;
            if !more && !fits && x + px(width + 67) > area.width {
                overflow = true;
            }
            let show = visible && (more == overflow);
            if more {
                x = area.width - px(65);
            }
            let rect = RECT {
                left: x,
                top: top + px(3),
                right: x + px(width),
                bottom: top + px(33),
            };
            places.push((self.buttons[i], rect, show));
            x = rect.right + px(1);
        }
        if placement::batch(&places).is_some() {
            for (h, _, show) in places {
                if show {
                    crate::repaint::control(h);
                }
            }
        }
    }
}

fn label_for(index: usize, bindings: &crate::keys::Bindings) -> Vec<u16> {
    let tip = unsafe { ITEMS[index].1.to_string() }.unwrap_or_default();
    let name = tip.split(" (Ctrl+").next().unwrap_or(&tip);
    let text = match crate::keys::label(FIRST + index, bindings) {
        Some(key) => format!("{name} ({key})"),
        None => name.to_owned(),
    };
    crate::wide(text.as_ref())
}
impl Bar {
    pub fn update_keys(self, host: HWND, bindings: &crate::keys::Bindings) {
        for (i, button) in self.buttons.iter().enumerate() {
            let mut label = label_for(i, bindings);
            let tool = TTTOOLINFOW {
                cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
                hwnd: host,
                uId: button.0 as usize,
                uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                lpszText: PWSTR(label.as_mut_ptr()),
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
}

fn pick(w: Window, anchor: HWND, build: impl FnOnce(HMENU) -> Result<()>) -> Option<usize> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let selected = build(menu)
            .ok()
            .and_then(|_| chrome::show_menu(w.host, menu, anchor, None));
        let _ = DestroyMenu(menu);
        selected
    }
}
pub(crate) mod picker;

pub fn command(id: usize) {
    if id == TOGGLE {
        app::toggle_formats();
        return;
    }
    let Some(w) = app::editing_window() else {
        return;
    };
    if editor::composing(w.editor) || !editor::single_selection(w.editor) {
        app::status("请结束输入法组词或多重选区后再使用格式命令。");
        return;
    }
    let mut i = id - FIRST;
    let h = w.formats.buttons[i];
    if id == MORE {
        let choice = pick(w, h, |m| unsafe {
            let bindings = crate::keys::current();
            for n in 0..20 {
                if !IsWindowVisible(w.formats.buttons[n]).as_bool() {
                    let tip = label_for(n, &bindings);
                    AppendMenuW(m, MF_STRING, FIRST + n, PCWSTR(tip.as_ptr()))?;
                }
            }
            Ok(())
        });
        let Some(choice) = choice else {
            unsafe {
                let _ = SetFocus(Some(w.editor));
            }
            return;
        };
        i = choice - FIRST;
    }
    let format = match i {
        0..=5 => Some(Format::Heading(i + 1)),
        6 => Some(Format::Bold),
        7 => Some(Format::Italic),
        8 => Some(Format::Strike),
        9 => Some(Format::Quote),
        10 => Some(Format::Code),
        11 => Some(Format::Block),
        12 => Some(Format::Link),
        13 => {
            app::insert_image();
            None
        }
        14 => Some(Format::Unordered),
        15 => Some(Format::Ordered),
        16 | 18 => {
            if picker::show(w, h, i == 18).is_err() {
                app::status("无法打开格式选择窗口。");
            }
            return;
        }
        17 => Some(Format::Task),

        19 => Some(Format::Rule),
        _ => None,
    };
    if let Some(f) = format {
        app::format_editor(f);
    } else {
        unsafe {
            let _ = SetFocus(Some(w.editor));
        }
    }
}
