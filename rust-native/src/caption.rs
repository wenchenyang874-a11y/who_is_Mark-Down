//! Maximized caption only. Keep the normal window's system border and resizing.
use super::*;
use chrome_paint::Icon;
use std::cell::Cell;
use windows::Win32::UI::Input::KeyboardAndMouse::TME_NONCLIENT;

const NC_LEAVE: u32 = 0x02a2;

thread_local! {
    static HOT: Cell<u32> = const { Cell::new(0) };
    static DOWN: Cell<u32> = const { Cell::new(0) };
}

pub fn height(h: HWND) -> i32 {
    unsafe {
        if !IsZoomed(h).as_bool() {
            return 0;
        }
        let dpi = GetDpiForWindow(h);
        GetSystemMetricsForDpi(SM_CYCAPTION, dpi)
            + GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
            + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

struct Row {
    rect: RECT,
    dpi: i32,
}

impl Row {
    fn get(h: HWND) -> Option<Self> {
        let bottom = height(h);
        if bottom == 0 {
            return None;
        }
        let mut rect = RECT::default();
        unsafe {
            GetClientRect(h, &mut rect).ok()?;
        }
        rect.bottom = bottom;
        Some(Self {
            rect,
            dpi: unsafe { GetDpiForWindow(h) } as i32,
        })
    }
    fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }
    fn button(&self, i: i32) -> RECT {
        RECT {
            left: self.rect.right - self.px(46 * (i + 1)),
            right: self.rect.right - self.px(46 * i),
            ..self.rect
        }
    }
    fn hit(&self, p: POINT) -> u32 {
        if p.y < 0 || p.y >= self.rect.bottom || p.x < 0 || p.x >= self.rect.right {
            return 0;
        }
        for (i, id) in [HTCLOSE, HTMAXBUTTON, HTMINBUTTON].into_iter().enumerate() {
            if p.x >= self.button(i as i32).left {
                return id;
            }
        }
        if p.x < self.px(29) {
            HTSYSMENU
        } else {
            HTCAPTION
        }
    }
}

pub fn paint(h: HWND, dc: HDC) {
    let Some(row) = Row::get(h) else { return };
    if !unsafe { RectVisible(dc, &row.rect).as_bool() } {
        return;
    }
    let palette = appearance::current();
    chrome_paint::buffered(dc, &row.rect, palette.chrome, |dc| unsafe {
        let ink = if GetForegroundWindow() == h {
            palette.ink
        } else {
            palette.chrome.mix(palette.ink, 48)
        };
        let size = row.px(16);
        let mid = row.rect.bottom / 2;
        let icon = GetClassLongPtrW(h, GCLP_HICON);
        if icon != 0 {
            let _ = DrawIconEx(
                dc,
                row.px(8),
                mid - size / 2,
                HICON(icon as _),
                size,
                size,
                0,
                None,
                DI_NORMAL,
            );
        }
        let mut text = [0u16; 1024];
        let n = GetWindowTextW(h, &mut text).max(0) as usize;
        let mut title = RECT {
            left: row.px(29),
            right: row.button(2).left - row.px(5),
            ..row.rect
        };
        let font = appearance::interface_font(row.dpi, 12);
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, ink.rgb());
        DrawTextW(
            dc,
            &mut text[..n],
            &mut title,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        for (i, (id, icon)) in [
            (HTCLOSE, Icon::CaptionClose),
            (HTMAXBUTTON, Icon::Restore),
            (HTMINBUTTON, Icon::Minimize),
        ]
        .into_iter()
        .enumerate()
        {
            let rect = row.button(i as i32);
            let mut color = ink;
            if HOT.get() == id && (DOWN.get() == 0 || DOWN.get() == id) {
                let bg = if id == HTCLOSE {
                    color = appearance::Color([255; 3]);
                    appearance::Color(if DOWN.get() == id {
                        [183, 24, 36]
                    } else {
                        [196, 43, 28]
                    })
                } else if DOWN.get() == id {
                    palette.chrome.mix(palette.ink, 10)
                } else {
                    palette.chrome.mix(palette.ink, 5)
                };
                // Match the native hover strip while keeping the entire row clickable.
                appearance::fill(
                    dc,
                    &RECT {
                        bottom: rect.bottom - row.px(2),
                        ..rect
                    },
                    bg,
                );
            }
            let size = row.px(10);
            let x = (rect.left + rect.right - size) / 2;
            let y = mid - size / 2;
            chrome_paint::icon(
                dc,
                &RECT {
                    left: x,
                    top: y,
                    right: x + size,
                    bottom: y + size,
                },
                icon,
                color,
            );
        }
    });
}

fn button(id: u32) -> bool {
    matches!(id, HTCLOSE | HTMAXBUTTON | HTMINBUTTON)
}

pub fn handle(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    unsafe {
        match msg {
            WM_NCCALCSIZE if IsZoomed(h).as_bool() && l.0 != 0 => {
                // Both forms begin with the proposed RECT. Retain the native
                // maximized work area and reclaim only the shortened caption.
                let result = DefWindowProcW(h, msg, w, l);
                (*(l.0 as *mut RECT)).top -=
                    GetSystemMetricsForDpi(SM_CYCAPTION, GetDpiForWindow(h));
                return Some(result);
            }
            WM_SIZE => {
                HOT.set(0);
                DOWN.set(0);
                return None;
            }
            WM_NCHITTEST | WM_NCMOUSEMOVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK
            | WM_CAPTURECHANGED | WM_CANCELMODE | WM_SETTEXT | WM_NCACTIVATE | NC_LEAVE => {}
            WM_MOUSEMOVE | WM_LBUTTONUP if DOWN.get() != 0 => {}
            _ => return None,
        }
        let row = Row::get(h)?;
        let refresh = || repaint::exposed(h, &row.rect, false);
        let hover = |id| {
            if HOT.replace(id) != id {
                refresh()
            }
        };
        let mut pt = POINT {
            x: i32::from(l.0 as i16),
            y: i32::from((l.0 >> 16) as i16),
        };
        let id = w.0 as u32;
        match msg {
            WM_NCHITTEST => {
                if !ScreenToClient(h, &mut pt).as_bool() {
                    return None;
                }
                let hit = row.hit(pt);
                // The system still assumes the old button bounds. Only our
                // caption reports non-client hits, including HTMAXBUTTON for Snap.
                if hit == 0 {
                    return Some(LRESULT(HTCLIENT as isize));
                }
                return Some(LRESULT(hit as isize));
            }
            WM_SETTEXT | WM_NCACTIVATE => {
                let result = DefWindowProcW(h, msg, w, l);
                refresh();
                return Some(result);
            }
            WM_NCMOUSEMOVE => {
                hover(if button(id) { id } else { 0 });
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: h,
                    ..Default::default()
                };
                let _ = TrackMouseEvent(&mut track);
                if !button(id) {
                    return None;
                }
            }
            NC_LEAVE => hover(0), // WM_NCMOUSELEAVE
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if button(id) => {
                SetCapture(h);
                DOWN.set(id);
                HOT.set(id);
                refresh();
            }
            WM_MOUSEMOVE => hover(row.hit(pt)),
            WM_LBUTTONUP => {
                let pressed = DOWN.replace(0);
                HOT.set(0);
                if GetCapture() == h {
                    let _ = ReleaseCapture();
                }
                refresh();
                if pressed == row.hit(pt) {
                    let cmd = match pressed {
                        HTCLOSE => SC_CLOSE,
                        HTMAXBUTTON => SC_RESTORE,
                        _ => SC_MINIMIZE,
                    };
                    let _ = PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
                }
            }
            WM_CAPTURECHANGED | WM_CANCELMODE if DOWN.replace(0) != 0 => {
                HOT.set(0);
                refresh();
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}
