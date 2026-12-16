//! Owned format pickers. Selection is committed only by a click or Enter.
use super::*;
use crate::{app::APP, chrome_paint, repaint};
use std::cell::RefCell;
use windows::Win32::{
    Foundation::LRESULT,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*},
};

const ACCEPT: u32 = WM_APP + 51;
const CLASS: PCWSTR = w!("WimdFormatPicker");
const LABELS: [&str; 5] = ["原生简洁", "加粗强调", "圆形徽标", "圆角方标", "跟随全局"];
struct Picker {
    hwnd: HWND,
    owner: Window,
    grid: bool,
    step: i32,
    cols: i32,
    rows: i32,
    key: Option<String>,
    global: u8,
    file: Option<u8>,
}
thread_local! {static ACTIVE:RefCell<Option<Picker>>=const{RefCell::new(None)};}

pub(super) fn show(owner: Window, anchor: HWND, grid: bool) -> Result<()> {
    unsafe {
        if let Some(h) = ACTIVE.with_borrow(|s| s.as_ref().map(|p| p.hwnd)) {
            let _ = SetForegroundWindow(h);
            return Ok(());
        }
        let instance = GetModuleHandleW(None)?;
        if RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        }) == 0
        {
            let error = windows::core::Error::from_thread();
            if error.code() != windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(error);
            }
        }
        let dpi = GetDpiForWindow(owner.host) as i32;
        let px = |v: i32| v * dpi / 96;
        let mut a = RECT::default();
        GetWindowRect(if grid { anchor } else { owner.host }, &mut a)?;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(
            MonitorFromWindow(owner.host, MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
        .ok()?;
        let work = info.rcWork;
        let step = px(21)
            .min((work.bottom - work.top - px(72)) / 20)
            .min((work.right - work.left - px(24)) / 12)
            .max(1);
        let style = if grid {
            WS_POPUP
        } else {
            WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN
        };
        let ex = if grid {
            WS_EX_TOOLWINDOW
        } else {
            // The parent clips owner-drawn buttons. Without subtree composition
            // Windows can present the sample with white holes before WM_DRAWITEM.
            WS_EX_CONTROLPARENT | WS_EX_COMPOSITED
        };
        let mut r = RECT {
            right: if grid { 12 * step + px(24) } else { px(592) },
            bottom: if grid { 20 * step + px(70) } else { px(384) },
            ..Default::default()
        };
        windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi as u32)?;
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        let x = if grid {
            a.left
        } else {
            (a.left + a.right - width) / 2
        };
        let y = if !grid {
            (a.top + a.bottom - height) / 2
        } else if a.bottom + height + px(5) <= work.bottom {
            a.bottom + px(5)
        } else {
            a.top - height - px(5)
        };
        let h = CreateWindowExW(
            ex,
            CLASS,
            if grid {
                w!("插入表格")
            } else {
                w!("预览样式")
            },
            style,
            x.min(work.right - width).max(work.left),
            y.min(work.bottom - height).max(work.top),
            width,
            height,
            Some(owner.host),
            None,
            Some(instance.into()),
            None,
        )?;
        let (global, key, file) =
            APP.with_borrow(|s| s.as_ref().map(|app| app.numbering()).unwrap_or_default());
        let saved = key.is_some();
        ACTIVE.set(Some(Picker {
            hwnd: h,
            owner,
            grid,
            step,
            cols: 2,
            rows: 2,
            key,
            global,
            file,
        }));
        appearance::window_frame(h);
        let icon = GetClassLongPtrW(owner.host, GCLP_HICON);
        if icon != 0 {
            SendMessageW(
                h,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(icon as isize)),
            );
        }
        if !grid {
            let button = |id: usize, label: &str, x, y, width| -> Result<()> {
                let title = crate::wide(std::ffi::OsStr::new(label));
                let b = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("BUTTON"),
                    PCWSTR(title.as_ptr()),
                    appearance::BUTTON | WS_CHILD | WS_VISIBLE,
                    px(x),
                    px(y),
                    px(width),
                    px(32),
                    Some(h),
                    Some(HMENU(id as _)),
                    Some(instance.into()),
                    None,
                )?;
                appearance::initialize_child(b, appearance::BUTTON);
                SendMessageW(
                    b,
                    WM_SETFONT,
                    Some(WPARAM(chrome::font(h).0 as usize)),
                    None,
                );
                if id == 1 {
                    appearance::set_button_role(b, appearance::ButtonRole::Primary);
                }
                Ok(())
            };
            let result = (|| -> Result<()> {
                for (i, label) in LABELS.iter().enumerate() {
                    if i < 4 {
                        button(10 + i, label, 24 + i as i32 * 110, 77, 103)?;
                    }
                    if saved {
                        button(20 + i, label, 24 + i as i32 * 110, 156, 103)?;
                    }
                }
                button(1, "确定", 386, 333, 86)?;
                button(2, "取消", 482, 333, 86)
            })();
            if let Err(e) = result {
                ACTIVE.take();
                let _ = DestroyWindow(h);
                return Err(e);
            }
            sync(h);
            let _ = EnableWindow(owner.host, false);
        }
        let _ = ShowWindow(h, SW_SHOW);
        if !grid {
            // Finish the first child paint before returning to the message queue.
            repaint::flush_children(h);
        }
        let _ = SetFocus(Some(h));
        Ok(())
    }
}

fn sync(h: HWND) {
    let Some((global, file)) =
        ACTIVE.with_borrow(|s| s.as_ref().map(|p| (p.global, p.file.unwrap_or(4))))
    else {
        return;
    };
    for (base, value) in [(10, global), (20, file)] {
        for n in 0..5 {
            if let Ok(b) = unsafe { GetDlgItem(Some(h), base + n) } {
                appearance::set_tab(b, n == i32::from(value));
            }
        }
    }
    repaint::control(h);
}
fn finish(apply: bool, restore: bool) {
    let Some(p) = ACTIVE.take() else { return };
    unsafe {
        if !p.grid {
            let _ = EnableWindow(p.owner.host, true);
        }
        let _ = DestroyWindow(p.hwnd);
        if restore {
            let _ = SetActiveWindow(p.owner.host);
            let _ = SetFocus(Some(p.owner.editor));
        }
    }
    if apply {
        if p.grid {
            if p.rows >= 2 && p.cols > 0 {
                app::format_editor(Format::Table(p.rows as usize, p.cols as usize));
            }
        } else {
            app::set_number_style(p.global, p.key, p.file);
        }
    }
}
pub(crate) fn shortcut(m: &MSG) -> bool {
    if m.message != WM_KEYDOWN {
        return false;
    }
    let Some((h, grid)) = ACTIVE.with_borrow(|s| s.as_ref().map(|p| (p.hwnd, p.grid))) else {
        return false;
    };
    if m.hwnd != h && !unsafe { IsChild(h, m.hwnd).as_bool() } {
        return false;
    }
    match m.wParam.0 {
        27 => finish(false, true),
        13 if !grid && m.hwnd != h => unsafe {
            SendMessageW(m.hwnd, BM_CLICK, None, None);
        },
        13 => finish(true, true),
        37..=40 if grid => move_cell(h, None, m.wParam.0),
        _ if !grid => return unsafe { IsDialogMessageW(h, m).as_bool() },
        _ => return false,
    }
    true
}
fn move_cell(h: HWND, mouse: Option<LPARAM>, key: usize) {
    let changed = ACTIVE.with_borrow_mut(|slot| {
        let Some(p) = slot.as_mut().filter(|p| p.grid) else {
            return false;
        };
        let old = (p.cols, p.rows);
        if let Some(l) = mouse {
            let dpi = unsafe { GetDpiForWindow(h) } as i32;
            let x = i32::from(l.0 as i16) - 12 * dpi / 96;
            let y = i32::from((l.0 >> 16) as i16) - 39 * dpi / 96;
            if x >= 0 && x < 12 * p.step && y >= 0 && y < 20 * p.step {
                p.cols = x / p.step + 1;
                p.rows = (y / p.step + 1).max(2);
            } else {
                p.cols = 0;
                p.rows = 0;
            }
        } else {
            p.cols = (p.cols
                + match key {
                    37 => -1,
                    39 => 1,
                    _ => 0,
                })
            .clamp(1, 12);
            p.rows = (p.rows
                + match key {
                    38 => -1,
                    40 => 1,
                    _ => 0,
                })
            .clamp(2, 20);
        }
        old != (p.cols, p.rows)
    });
    if changed {
        repaint::control(h);
    }
}
unsafe extern "system" fn procedure(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let Some(grid) = ACTIVE.with_borrow(|s| s.as_ref().filter(|p| p.hwnd == h).map(|p| p.grid))
        else {
            return DefWindowProcW(h, msg, w, l);
        };
        match msg {
            WM_ACTIVATE if grid && w.0 & 65535 == 0 => finish(false, false),
            WM_CLOSE => finish(false, true),
            ACCEPT if !grid => finish(true, true),
            WM_COMMAND if !grid && w.0 >> 16 == BN_CLICKED as usize => {
                let id = w.0 & 65535;
                if id == 1 || id == 2 {
                    // Return from the button notification before destroying its
                    // HWND. Activation and preview painting can reenter the host.
                    let _ = PostMessageW(
                        Some(h),
                        if id == 1 { ACCEPT } else { WM_CLOSE },
                        WPARAM(0),
                        LPARAM(0),
                    );
                } else {
                    ACTIVE.with_borrow_mut(|slot| {
                        if let Some(p) = slot.as_mut() {
                            match id {
                                10..=13 => p.global = (id - 10) as u8,
                                20..=23 => p.file = Some((id - 20) as u8),
                                24 => p.file = None,
                                _ => {}
                            }
                        }
                    });
                    sync(h);
                }
            }
            WM_MOUSEMOVE if grid => move_cell(h, Some(l), 0),
            WM_LBUTTONDOWN if grid => {
                SetCapture(h);
                move_cell(h, Some(l), 0);
            }
            WM_LBUTTONUP if grid && GetCapture() == h => {
                let _ = ReleaseCapture();
                move_cell(h, Some(l), 0);
                finish(true, true);
            }
            WM_DRAWITEM => return appearance::paint_button(l),
            WM_CTLCOLORBTN => return appearance::button_background(),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                if let Some(g) = Geometry::of(h) {
                    let r = RECT {
                        right: g.width,
                        bottom: g.height,
                        ..Default::default()
                    };
                    chrome_paint::buffered(dc, &r, appearance::current().chrome, |dc| {
                        ACTIVE.with_borrow(|s| {
                            if let Some(p) = s.as_ref() {
                                p.paint(dc, &g, r);
                            }
                        });
                    });
                }
                let _ = EndPaint(h, &ps);
            }
            _ => return DefWindowProcW(h, msg, w, l),
        }
        LRESULT(0)
    }
}
impl Picker {
    fn paint(&self, dc: HDC, g: &Geometry, r: RECT) {
        let pal = appearance::current();
        let px = |v| g.scale(v);
        let rect = |x, y, w, h| RECT {
            left: px(x),
            top: px(y),
            right: px(x + w),
            bottom: px(y + h),
        };
        let line = |title: &str, mut area: RECT, size, color: appearance::Color, center: bool| unsafe {
            let mut buf: Vec<_> = title.encode_utf16().collect();
            let font = if center {
                let style = self.file.unwrap_or(self.global);
                CreateFontW(
                    -px(size),
                    0,
                    0,
                    0,
                    match style {
                        0 => 400,
                        1 => 700,
                        _ => 600,
                    },
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    0,
                    w!("Segoe UI"),
                )
            } else {
                appearance::interface_font(g.dpi, size)
            };
            let old = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, color.rgb());
            DrawTextW(
                dc,
                &mut buf,
                &mut area,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | if center { DT_CENTER } else { DT_LEFT },
            );
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
        };
        if self.grid {
            chrome_paint::frame(dc, r, g.dpi, pal.chrome, pal.border);
            let title = if self.cols == 0 {
                "插入表格".to_string()
            } else {
                format!("{} 行 × {} 列", self.rows, self.cols)
            };
            line(&title, rect(14, 4, 180, 30), 15, pal.ink, false);
            for j in 0..20 {
                for i in 0..12 {
                    let x = px(12) + i * self.step;
                    let y = px(39) + j * self.step;
                    let cell = RECT {
                        left: x,
                        top: y,
                        right: x + self.step - px(3),
                        bottom: y + self.step - px(3),
                    };
                    let selected = i < self.cols && j < self.rows;
                    chrome_paint::rounded(
                        dc,
                        &cell,
                        3.,
                        g.dpi,
                        if selected { pal.selection } else { pal.editor },
                        Some(if selected { pal.accent } else { pal.border }),
                    );
                }
            }
            line(
                "含表头，至少 2 行",
                RECT {
                    left: px(13),
                    top: r.bottom - px(30),
                    right: r.right,
                    bottom: r.bottom - px(3),
                },
                12,
                pal.muted,
                false,
            );
            return;
        }
        line("有序列表", rect(24, 11, 500, 32), 19, pal.ink, false);
        line(
            "仅改变预览中的编号，保留 Markdown 源文",
            rect(143, 14, 425, 28),
            12,
            pal.muted,
            false,
        );
        line("全局默认", rect(24, 48, 500, 24), 13, pal.muted, false);
        line(
            "新窗口使用此样式",
            rect(110, 48, 450, 24),
            12,
            pal.muted,
            false,
        );
        if self.key.is_some() {
            line(
                "单独设置后，重新打开仍然有效",
                rect(110, 126, 450, 24),
                12,
                pal.muted,
                false,
            );
        }
        line("当前文件", rect(24, 126, 500, 24), 13, pal.muted, false);
        if self.key.is_none() {
            line(
                "保存文档后可单独设置当前文件的样式",
                rect(24, 156, 540, 32),
                14,
                pal.muted,
                false,
            );
        }
        let style = self.file.unwrap_or(self.global);
        chrome_paint::rounded(
            dc,
            &rect(24, 206, 544, 109),
            9.,
            g.dpi,
            pal.preview,
            Some(pal.border),
        );
        for (i, label) in ["整理笔记", "校对内容", "发布文档"].iter().enumerate() {
            let y = 216 + i as i32 * 30;
            let badge = rect(43, y, 26, 26);
            if style >= 2 {
                chrome_paint::rounded(
                    dc,
                    &badge,
                    if style == 2 { 13. } else { 6. },
                    g.dpi,
                    pal.preview.mix(pal.accent, 12),
                    Some(pal.border),
                );
            }
            let marker = format!("{}{}", 9 + i, if style < 2 { "." } else { "" });
            line(
                &marker,
                badge,
                if style >= 2 { 13 } else { 15 },
                if style == 0 { pal.ink } else { pal.accent },
                true,
            );
            line(label, rect(82, y, 300, 26), 15, pal.ink, false);
        }
    }
}
