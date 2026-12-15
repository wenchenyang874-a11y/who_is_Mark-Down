//! A nonactivating list shared by the six editable appearance fields.
//! Keep the native edit, IME, search and item data. Never open ComboLBox:
//! its synchronous slide animation delays each successive arrow click.
use super::*;
use crate::repaint;
use std::cell::Cell;
use windows::{
    Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, SetFocus},
    core::w,
};

#[derive(Clone, Copy)]
struct List {
    popup: HWND,
    combo: HWND,
    width: i32,
    row: i32,
    pad: i32,
    rows: i32,
    count: i32,
    first: i32,
    active: i32,
    selected: i32,
    grab: Option<i32>,
    wheel_remainder: i32,
}

thread_local! {
    static OPEN: Cell<Option<List>> = const { Cell::new(None) };
}

pub fn opened(combo: HWND) -> bool {
    OPEN.get().is_some_and(|list| list.combo == combo)
}

pub fn close() {
    if let Some(list) = OPEN.take() {
        unsafe {
            if GetCapture() == list.popup {
                let _ = ReleaseCapture();
            }
            let _ = DestroyWindow(list.popup);
        }
        repaint::control(list.combo);
    }
}

pub fn toggle(combo: HWND) {
    let open = !opened(combo);
    if open {
        unsafe {
            let _ = SetFocus(Some(combo));
        }
    }
    show(combo, open);
}

pub fn show(combo: HWND, open: bool) {
    if !open {
        if opened(combo) {
            close();
        }
        return;
    }
    unsafe {
        let count = SendMessageW(combo, CB_GETCOUNT, None, None).0 as i32;
        let selected = SendMessageW(combo, CB_GETCURSEL, None, None).0 as i32;
        let mut anchor = RECT::default();
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if count <= 0
            || GetWindowRect(combo, &mut anchor).is_err()
            || !GetMonitorInfoW(
                MonitorFromWindow(combo, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            )
            .as_bool()
        {
            close();
            return;
        }
        let work = monitor.rcWork;
        let pad = 5 * dpi(combo) / 96;
        let row = 30 * dpi(combo) / 96;
        let width = (SendMessageW(combo, CB_GETDROPPEDWIDTH, None, None).0 as i32)
            .max(anchor.right - anchor.left)
            .min(work.right - work.left);
        let below = work.bottom - anchor.bottom;
        let above = anchor.top - work.top;
        let rows = count
            .min(8)
            .min(((below.max(above) - 3 * pad) / row).max(1));
        let height = rows * row + 2 * pad;
        let x = anchor.left.clamp(work.left, work.right - width);
        let y = if below >= height + pad {
            anchor.bottom + pad
        } else {
            anchor.top - height - pad
        };
        let popup = if let Some(list) = OPEN.get().filter(|l| l.combo == combo) {
            list.popup
        } else {
            close();
            let Ok(hwnd) = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("WimdFontOptions"),
                WS_POPUP,
                x,
                y,
                width,
                height,
                Some(GetAncestor(combo, GA_ROOT)),
                None,
                None,
                None,
            ) else {
                return;
            };
            if !SetWindowSubclass(hwnd, Some(procedure), 1, 0).as_bool() {
                let _ = DestroyWindow(hwnd);
                return;
            }
            hwnd
        };
        let list = List {
            popup,
            combo,
            width,
            row,
            pad,
            rows,
            count,
            first: (selected - rows / 2).clamp(0, count - rows),
            active: selected.max(0),
            selected,
            grab: None,
            wheel_remainder: 0,
        };
        OPEN.set(Some(list));
        let _ = SetWindowPos(
            popup,
            Some(HWND_TOP),
            x,
            y,
            width,
            height,
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
        repaint::control(popup);
        repaint::control(combo);
    }
}

impl List {
    fn update(self) {
        OPEN.set(Some(self));
        repaint::control(self.popup);
    }
    fn choose(self) {
        close();
        unsafe {
            SendMessageW(
                self.combo,
                CB_SETCURSEL,
                Some(WPARAM(self.active as usize)),
                None,
            );
            if let Ok(parent) = GetParent(self.combo) {
                let id = GetDlgCtrlID(self.combo) as usize;
                SendMessageW(
                    parent,
                    WM_COMMAND,
                    Some(WPARAM(id | ((CBN_SELCHANGE as usize) << 16))),
                    Some(LPARAM(self.combo.0 as isize)),
                );
            }
        }
        repaint::control(self.combo);
    }
    fn scroll(mut self, delta: i32) {
        let first = (self.first + delta).clamp(0, self.count - self.rows);
        if first != self.first {
            self.first = first;
            self.update();
        }
    }
    fn rail(self) -> i32 {
        self.width
            - if self.count > self.rows {
                3 * self.pad
            } else {
                self.pad
            }
    }
    fn thumb(self) -> RECT {
        let track = self.rows * self.row;
        let h = (track * self.rows / self.count).max(self.row.min(track));
        let top = self.pad + (track - h) * self.first / (self.count - self.rows).max(1);
        RECT {
            left: self.width - 2 * self.pad,
            top,
            right: self.width - self.pad,
            bottom: top + h,
        }
    }
    fn pointer(mut self, msg: u32, lp: LPARAM) {
        let x = lp.0 as i16 as i32;
        let y = (lp.0 >> 16) as i16 as i32;
        let thumb = self.thumb();
        let down = msg != WM_MOUSEMOVE;
        if let Some(grab) = self.grab {
            let travel = self.rows * self.row - (thumb.bottom - thumb.top);
            if travel > 0 {
                let target = ((y - grab - self.pad).clamp(0, travel) * (self.count - self.rows)
                    + travel / 2)
                    / travel;
                self.scroll(target - self.first);
            }
        } else if x >= self.rail() && self.count > self.rows {
            if down {
                if y < thumb.top {
                    self.scroll(-self.rows);
                } else if y >= thumb.bottom {
                    self.scroll(self.rows);
                } else {
                    unsafe {
                        SetCapture(self.popup);
                    }
                    self.grab = Some(y - thumb.top);
                    self.update();
                }
            }
        } else if x >= self.pad
            && x < self.rail()
            && (self.pad..self.pad + self.rows * self.row).contains(&y)
        {
            let index = self.first + (y - self.pad) / self.row;
            if down {
                self.active = index;
                self.choose();
            } else if self.active != index {
                self.active = index;
                self.update();
            }
        }
    }
    fn paint(self, dc: HDC) {
        let p = appearance::current();
        let dpi = dpi(self.combo);
        let rect = RECT {
            right: self.width,
            bottom: self.rows * self.row + 2 * self.pad,
            ..Default::default()
        };
        chrome_paint::buffered(dc, &rect, p.chrome, |dc| {
            chrome_paint::rounded(
                dc,
                &rect,
                appearance::CARD_RADIUS,
                dpi,
                p.editor,
                Some(p.border),
            );
            for n in 0..self.rows {
                let index = self.first + n;
                let top = self.pad + n * self.row;
                let area = RECT {
                    left: self.pad,
                    right: self.rail(),
                    top,
                    bottom: top + self.row,
                };
                if index == self.active || index == self.selected {
                    chrome_paint::rounded(
                        dc,
                        &area,
                        appearance::BUTTON_RADIUS,
                        dpi,
                        if index == self.active {
                            p.selection
                        } else {
                            p.chrome
                        },
                        None,
                    );
                }
                draw_label(
                    self.combo,
                    dc,
                    index as usize,
                    area,
                    index == self.active,
                    false,
                );
            }
            if self.count > self.rows {
                chrome_paint::rounded(
                    dc,
                    &self.thumb(),
                    2.5,
                    dpi,
                    if self.grab.is_some() {
                        p.accent
                    } else {
                        p.muted
                    },
                    None,
                );
            }
        });
    }
}

pub fn wheel(w: WPARAM) {
    if let Some(mut list) = OPEN.get() {
        // Precision touchpads can send less than one row per message.
        let delta = list.wheel_remainder - 3 * ((w.0 >> 16) as i16 as i32);
        list.wheel_remainder = delta % 120;
        OPEN.set(Some(list));
        list.scroll(delta / 120);
    }
}

pub fn message(window: HWND, msg: &MSG) -> bool {
    if let Some(mut list) = OPEN.get() {
        if matches!(
            msg.message,
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_NCLBUTTONDOWN | WM_MBUTTONDOWN
        ) && msg.hwnd != list.popup
            && msg.hwnd != list.combo
        {
            close();
        }
        if msg.message == WM_MOUSEWHEEL {
            wheel(msg.wParam);
            return true;
        }
        if msg.message == WM_KEYDOWN && msg.wParam.0 != 0x73 && !crate::editor::composing(msg.hwnd)
        {
            let key = msg.wParam.0;
            let next = match key {
                0x1b => {
                    close();
                    return true;
                }
                0x09 => {
                    close();
                    return false;
                }
                0x0d => {
                    list.choose();
                    return true;
                }
                0x26 => list.active - 1,
                0x28 => list.active + 1,
                0x21 => list.active - list.rows,
                0x22 => list.active + list.rows,
                0x24 => 0,
                0x23 => list.count - 1,
                _ => return false,
            };
            list.active = next.clamp(0, list.count - 1);
            list.first = list.first.clamp(list.active - list.rows + 1, list.active);
            list.update();
            return true;
        }
    }
    if (msg.message == WM_KEYDOWN && msg.wParam.0 == 0x73)
        || (msg.message == WM_SYSKEYDOWN && matches!(msg.wParam.0, 0x26 | 0x28))
    {
        let combo = unsafe { GetParent(msg.hwnd) }.unwrap_or_default();
        if unsafe { IsChild(window, combo).as_bool() }
            && info(combo).is_some_and(|i| i.hwndItem == msg.hwnd)
        {
            if msg.lParam.0 & (1 << 30) == 0 {
                toggle(combo);
            }
            return true;
        }
    }
    false
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_NCDESTROY {
            if OPEN.get().is_some_and(|list| list.popup == hwnd) {
                OPEN.set(None);
            }
            let _ = RemoveWindowSubclass(hwnd, Some(procedure), id);
        }
        if let Some(mut list) = OPEN.get().filter(|list| list.popup == hwnd) {
            match msg {
                WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
                WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
                WM_ERASEBKGND => return LRESULT(1),
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    list.paint(BeginPaint(hwnd, &mut ps));
                    let _ = EndPaint(hwnd, &ps);
                }
                WM_PRINTCLIENT => list.paint(HDC(w.0 as *mut _)),
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MOUSEMOVE => list.pointer(msg, l),
                WM_LBUTTONUP | WM_CAPTURECHANGED => {
                    list.grab = None;
                    list.update();
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                }
                WM_MOUSEWHEEL => wheel(w),
                WM_CANCELMODE => close(),
                _ => return DefSubclassProc(hwnd, msg, w, l),
            }
            return LRESULT(0);
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}
