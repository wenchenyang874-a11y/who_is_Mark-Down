//! One non-activating popup for the three sidebar trees. Native label tips
//! bypass our palette and can appear even without TVS_INFOTIP.
use super::*;
use chrome_paint::Icon;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::{
    Win32::{Foundation::SIZE, UI::HiDpi::GetDpiForWindow},
    core::PCWSTR,
};

pub(super) const TIMER: usize = 0x574a;
struct Tip {
    tree: HWND,
    popup: HWND,
    text: Vec<u16>,
    detail: Vec<u16>,
    detail_top: i32,
    icon: Icon,
    dpi: i32,
}
thread_local! {
    static TIP: RefCell<Option<Tip>> = const { RefCell::new(None) };
}

pub(super) fn dismiss(tree: HWND) {
    unsafe {
        let _ = KillTimer(Some(tree), TIMER);
    }
    let old = TIP.with_borrow_mut(|tip| tip.take_if(|t| t.tree == tree));
    if let Some(t) = old {
        unsafe {
            let _ = DestroyWindow(t.popup);
        }
    }
}

fn label(tree: HWND, row: HTREEITEM) -> Option<(Icon, String, String)> {
    STATE.with(|slot| {
        let state = slot.try_borrow().ok()?;
        let s = state.as_ref()?;
        if tree == s.controls.outline {
            let (heading, _) = s.outline.iter().find(|(_, item)| *item == row)?;
            return Some((
                Icon::Navigation,
                if heading.title.trim().is_empty() {
                    "无标题文本".to_owned()
                } else {
                    heading.title.clone()
                },
                String::new(),
            ));
        }
        let (icon, path) = if tree == s.controls.recent {
            (Icon::Document, s.recent_nodes.get(&id(row))?)
        } else {
            let node = s.workspace_nodes.get(&id(row))?;
            (
                if node.directory {
                    Icon::Folder
                } else {
                    Icon::Document
                },
                &node.path,
            )
        };
        Some(match (path.file_name(), path.parent()) {
            (Some(name), Some(dir)) => (icon, name.to_string_lossy().into_owned(), display(dir)),
            _ => (icon, display(path), String::new()),
        })
    })
}

// DrawText's word wrapping can exceed the work area for an unbroken path.
// Fit UTF-16 runs in the actual UI font and never split a surrogate pair.
fn wrap(dc: HDC, value: &str, width: i32) -> Vec<u16> {
    let units: Vec<u16> = value
        .replace(['\r', '\n', '\t'], " ")
        .encode_utf16()
        .collect();
    let mut rest = units.as_slice();
    let mut lines = Vec::new();
    while !rest.is_empty() {
        let mut fit = 0;
        let mut size = SIZE::default();
        if !unsafe {
            GetTextExtentExPointW(
                dc,
                PCWSTR(rest.as_ptr()),
                rest.len() as i32,
                width,
                Some(&mut fit),
                None,
                &mut size,
            )
        }
        .as_bool()
            || fit == 0
        {
            break;
        }
        let mut end = fit as usize;
        if end < rest.len() {
            if (0xd800..=0xdbff).contains(&rest[end - 1]) {
                end -= 1;
            }
            if end == 0 {
                break;
            }
            if let Some(i) = rest[..end].iter().rposition(|c| [32, 47, 92].contains(c))
                && i >= end / 2
            {
                end = i + 1;
            }
        }
        if !lines.is_empty() {
            lines.push(10);
        }
        lines.extend_from_slice(&rest[..end]);
        rest = &rest[end..];
    }
    lines
}

pub(super) fn show(tree: HWND) -> Option<()> {
    dismiss(tree);
    let (_, row, since) = HOT_ROW.get().filter(|(owner, _, _)| *owner == tree)?;
    if since.elapsed().as_millis() < 300 {
        return None;
    }
    let bounds = item_bounds(tree, row)?;
    let (icon, value, dir) = label(tree, row)?;
    unsafe {
        let host = GetAncestor(tree, GA_ROOT);
        if !IsWindowVisible(tree).as_bool() || !IsWindowEnabled(host).as_bool() {
            return None;
        }
        let dpi = GetDpiForWindow(tree).max(96) as i32;
        let px = |n: i32| (n * dpi + 48) / 96;
        let mut origin = POINT::default();
        ClientToScreen(tree, &mut origin).ok().ok()?;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(MonitorFromWindow(tree, MONITOR_DEFAULTTONEAREST), &mut info)
            .ok()
            .ok()?;
        let work = info.rcWork;
        let limit = px(460).min(work.right - work.left - px(40)).max(1);
        let dc = GetDC(Some(tree));
        if dc.is_invalid() {
            return None;
        }
        let old = SelectObject(dc, crate::chrome::font(tree));
        let mut text = wrap(dc, &value, limit - px(22));
        let mut detail = wrap(dc, &dir, limit);
        let mut measured = RECT::default();
        DrawTextW(dc, &mut text, &mut measured, DT_CALCRECT | DT_NOPREFIX);
        let mut secondary = RECT::default();
        if !detail.is_empty() {
            DrawTextW(dc, &mut detail, &mut secondary, DT_CALCRECT | DT_NOPREFIX);
        }
        let detail_top = measured.bottom + if detail.is_empty() { 0 } else { px(4) };
        SelectObject(dc, old);
        ReleaseDC(Some(tree), dc);
        if text.is_empty() {
            return None;
        }
        let w = (measured.right + px(22)).max(secondary.right) + 2 * px(12);
        let below = origin.y + bounds.bottom + px(5);
        let above = origin.y + bounds.top - px(5);
        let room = (work.bottom - below).max(above - work.top) - px(6);
        if room < px(32) {
            return None;
        }
        let h = (detail_top + secondary.bottom + 2 * px(8)).min(room);
        let x = (origin.x + px(14))
            .min(work.right - w - px(6))
            .max(work.left + px(6));
        let y = if below + h <= work.bottom - px(6) {
            below
        } else {
            above - h
        };
        let popup = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            x,
            y,
            w,
            h,
            Some(host),
            None,
            None,
            None,
        )
        .ok()?;
        if !SetWindowSubclass(popup, Some(paint), 1, 0).as_bool() {
            let _ = DestroyWindow(popup);
            return None;
        }
        let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, px(15), px(15));
        if SetWindowRgn(popup, Some(region), false) == 0 {
            let _ = DeleteObject(region.into());
        }
        TIP.replace(Some(Tip {
            tree,
            popup,
            text,
            detail,
            detail_top,
            icon,
            dpi,
        }));
        let _ = ShowWindow(popup, SW_SHOWNOACTIVATE);
        Some(())
    }
}

unsafe extern "system" fn paint(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                TIP.with_borrow_mut(|slot| {
                    let Some(t) = slot.as_mut().filter(|t| t.popup == hwnd) else {
                        return;
                    };
                    let p = appearance::current();
                    let surface = p.chrome.mix(p.accent, 5);
                    chrome_paint::buffered(dc, &r, surface, |buf| {
                        chrome_paint::rounded(
                            buf,
                            &r,
                            8.,
                            t.dpi,
                            surface,
                            Some(p.border.mix(p.accent, 24)),
                        );
                        let font = SelectObject(buf, crate::chrome::font(t.tree));
                        SetBkMode(buf, TRANSPARENT);
                        SetTextColor(buf, p.ink.rgb());
                        let mut inner = r;
                        let _ = InflateRect(
                            &mut inner,
                            -((12 * t.dpi + 48) / 96),
                            -((8 * t.dpi + 48) / 96),
                        );
                        let px = |v: i32| (v * t.dpi + 48) / 96;
                        let mut title = inner;
                        let glyph = RECT {
                            left: inner.left,
                            top: inner.top + px(2),
                            right: inner.left + px(16),
                            bottom: inner.top + px(18),
                        };
                        chrome_paint::icon(buf, &glyph, t.icon, p.accent);
                        title.left += px(22);
                        DrawTextW(buf, &mut t.text, &mut title, DT_NOPREFIX | DT_END_ELLIPSIS);
                        inner.top += t.detail_top;
                        if !t.detail.is_empty() && inner.top < inner.bottom {
                            SetTextColor(buf, p.muted.mix(p.ink, 25).rgb());
                            DrawTextW(
                                buf,
                                &mut t.detail,
                                &mut inner,
                                DT_NOPREFIX | DT_END_ELLIPSIS,
                            );
                        }
                        SelectObject(buf, font);
                    });
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefSubclassProc(hwnd, msg, wp, lp),
        }
    }
}
