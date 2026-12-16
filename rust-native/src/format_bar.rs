//! Formatting commands share the editor's undo and selection path.
use crate::{
    Geometry, Window,
    app::{self, APP},
    appearance, chrome,
    editing::Format,
    editor, placement,
};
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

pub fn shortcut(key: usize, shift: bool) -> Option<usize> {
    let i = match (key, shift) {
        (0x31..=0x36, false) => key - 0x31,
        (0x45, false) => 10,
        (0x4b, false) => 12,
        (0x39, true) => 9,
        (0x4b, true) => 11,
        (0x49, true) => 13,
        (0x38, true) => 14,
        (0x37, true) => 15,
        (0x4c, true) => 17,
        _ => return None,
    };
    Some(FIRST + i)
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
fn item(menu: HMENU, id: usize, label: &str, checked: bool) -> Result<()> {
    let title = crate::wide(std::ffi::OsStr::new(label));
    unsafe {
        AppendMenuW(
            menu,
            if checked { MF_CHECKED } else { MF_STRING },
            id,
            PCWSTR(title.as_ptr()),
        )
    }
}
fn submenu(menu: HMENU, label: &str) -> Result<HMENU> {
    let name = crate::wide(std::ffi::OsStr::new(label));
    unsafe {
        let sub = CreatePopupMenu()?;
        if let Err(e) = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(name.as_ptr())) {
            let _ = DestroyMenu(sub);
            return Err(e);
        }
        Ok(sub)
    }
}
fn table(w: Window, h: HWND) -> Option<Format> {
    let id = pick(w, h, |m| {
        for row in 2..=20 {
            let sub = submenu(m, &format!("{row} 行（含表头）"))?;
            for col in 1..=12 {
                item(sub, row * 100 + col, &format!("{row} 行 × {col} 列"), false)?;
            }
        }
        Ok(())
    })?;
    Some(Format::Table(id / 100, id % 100))
}
fn list_style(w: Window, h: HWND) {
    let (current, default) = APP.with_borrow(|s| {
        let a = s.as_ref().unwrap();
        (a.number_style, a.settings.number_style)
    });
    let labels = ["原生简洁", "加粗强调", "圆形徽标", "圆角方标"];
    let choice = pick(w, h, |m| {
        item(m, 1, "当前窗口跟随默认", current.is_none())?;
        for (i, label) in labels.iter().enumerate() {
            item(m, 10 + i, label, current == Some(i as u8))?;
        }
        let sub = submenu(m, "全局默认")?;
        for (i, label) in labels.iter().enumerate() {
            item(sub, 20 + i, label, default == i as u8)?;
        }
        Ok(())
    });
    if let Some(id) = choice {
        app::set_number_style(id);
    }
}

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
            for (n, &(_, label, _)) in ITEMS[..20].iter().enumerate() {
                if !IsWindowVisible(w.formats.buttons[n]).as_bool() {
                    AppendMenuW(m, MF_STRING, FIRST + n, label)?;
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
        16 => {
            list_style(w, h);
            None
        }
        17 => Some(Format::Task),
        18 => table(w, h),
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
