//! Live draft sample. Only decoded pixels are consumed during painting.
use super::*;
use crate::{chrome_paint as paint, images::Pixels};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};

pub(super) fn field(window: HWND) -> Option<(RECT, bool)> {
    let edit = item(window, BG_OPACITY)?;
    unsafe {
        if !IsWindowVisible(edit).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(edit, &mut r).ok()?;
        let mut origin = windows::Win32::Foundation::POINT::default();
        ClientToScreen(window, &mut origin).ok().ok()?;
        let pad = px(6, dpi(window));
        Some((
            RECT {
                left: r.left - origin.x - pad,
                right: r.right - origin.x + pad,
                top: r.top - origin.y - pad,
                bottom: r.bottom - origin.y + pad,
            },
            GetFocus() == edit,
        ))
    }
}

pub(super) fn invalidate(window: HWND) {
    for id in [BG_SAMPLE, BG_SLIDER] {
        if let Some(control) = item(window, id) {
            crate::repaint::control(control);
        }
    }
}

pub(super) unsafe fn attach(h: HWND) {
    unsafe {
        let _ = SetWindowSubclass(h, Some(slider), 1, 0);
    }
}

unsafe extern "system" fn slider(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MOUSEMOVE | WM_LBUTTONUP
                if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) || GetCapture() == h =>
            {
                if msg == WM_LBUTTONUP {
                    let _ = ReleaseCapture();
                }
                if saving() {
                    return LRESULT(0);
                }
                if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
                    SetCapture(h);
                }
                let pad = px(10, dpi(h));
                let span = (client(h).right - 2 * pad).max(1);
                let pos = (i32::from(l.0 as i16) - pad).clamp(0, span);
                if let Some(edit) = window().and_then(|w| item(w, BG_OPACITY)) {
                    text(edit, &((pos * 100 + span / 2) / span).to_string());
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(h, Some(slider), id);
            }
            _ => {}
        }
        DefSubclassProc(h, msg, w, l)
    }
}

pub(super) fn paint(window: HWND, draw: &DRAWITEMSTRUCT) -> LRESULT {
    let dpi = dpi(window);
    let p = |n| px(n, dpi);
    let r = draw.rcItem;
    let opacity = item(window, BG_OPACITY)
        .and_then(|h| read_text(h).parse::<u8>().ok())
        .unwrap_or(0)
        .min(100);
    let palette = appearance::current();
    paint::buffered(draw.hDC, &r, palette.chrome, |dc| {
        if draw.CtlID as usize == BG_SLIDER {
            let y = r.bottom / 2;
            let x = p(10) + (r.right - 2 * p(10)) * i32::from(opacity) / 100;
            let rail = RECT {
                left: p(10),
                top: y - p(2),
                right: r.right - p(10),
                bottom: y + p(2),
            };
            paint::rounded(dc, &rail, 2., dpi, palette.border, None);
            if x > rail.left {
                paint::rounded(
                    dc,
                    &RECT { right: x, ..rail },
                    2.,
                    dpi,
                    palette.accent,
                    None,
                );
            }
            let knob = |a| RECT {
                left: x - p(a),
                top: y - p(a),
                right: x + p(a),
                bottom: y + p(a),
            };
            paint::rounded(dc, &knob(8), 8., dpi, palette.accent, None);
            paint::rounded(dc, &knob(4), 4., dpi, palette.preview, None);
            return;
        }
        STATE.with_borrow(|slot| {
            let Some(state) = slot.as_ref() else { return };
            let paper = appearance::resolve(state.theme);
            paint::rounded(dc, &r, 10., dpi, paper.preview, Some(palette.border));
            let mut label = "效果预览";
            let draw_image = |im: &Pixels| {
                if !paper.high_contrast() && opacity > 0 {
                    bitmap(dc, r, im, opacity, p(9));
                }
            };
            match state.background {
                background::Edit::Import(_) => {
                    if let Some(image) = &state.sample_image {
                        draw_image(image)
                    } else if state.sample_op.is_some() {
                        label = "正在读取图片…"
                    } else {
                        label = "无法预览图片，请重新选择"
                    }
                }
                background::Edit::Keep => app::APP.with(|app| {
                    if let Ok(slot) = app.try_borrow()
                        && let Some(im) = slot.as_ref().and_then(|a| a.background_image.as_ref())
                    {
                        draw_image(im);
                    }
                }),
                background::Edit::Clear => {}
            }
            let left = p(24);
            let y = (r.bottom - p(96)) / 2;
            let line = |value: &str, offset, size, color: appearance::Color| unsafe {
                let mut text: Vec<u16> = value.encode_utf16().collect();
                let mut area = RECT {
                    left,
                    top: y + p(offset),
                    right: r.right - left,
                    bottom: y + p(offset + size + 10),
                };
                let font = appearance::interface_font(dpi, size);
                let old = SelectObject(dc, font.into());
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, color.rgb());
                DrawTextW(
                    dc,
                    &mut text,
                    &mut area,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(dc, old);
                let _ = DeleteObject(font.into());
            };
            line(label, 0, 12, paper.link);
            line("阅读与写作", 26, 22, paper.ink);
            line("调整背景强度，看看正文是否清晰易读。", 70, 14, paper.ink);
        });
    });
    LRESULT(1)
}

// Same centered cover crop and premultiplied BGRA blend as the preview.
// Bound the sample buffer independently of the source and window dimensions.
fn bitmap(dc: HDC, r: RECT, im: &Pixels, opacity: u8, radius: i32) {
    let (w, h) = (r.right - 2, r.bottom - 2);
    if w <= 0 || h <= 0 {
        return;
    }
    let (sw, sh) = (w.min(1400), h.min(600));
    let (iw, ih) = (im.width as i32, im.height as i32);
    let scale = (iw as f64 / w as f64).min(ih as f64 / h as f64);
    let alpha = (background::strength(opacity) * 255.).round() as u32;
    let Some(mask) = paint::coverage(sw as u32, sh as u32, 0., radius as f32) else {
        return;
    };
    let mut bits = vec![0u8; (sw * sh * 4) as usize];
    for y in 0..sh {
        let sy =
            ((ih as f64 + (2 * y + 1 - sh) as f64 * h as f64 / sh as f64 * scale) * 0.5) as usize;
        for x in 0..sw {
            let sx = ((iw as f64 + (2 * x + 1 - sw) as f64 * w as f64 / sw as f64 * scale) * 0.5)
                as usize;
            let i = (sy * im.width as usize + sx) * 4;
            let j = ((y * sw + x) * 4) as usize;
            let strength = alpha * u32::from(mask[j / 4]);
            for c in 0..4 {
                bits[j + c] = ((u32::from(im.values[i + c]) * strength + 32512) / 65025) as u8;
            }
        }
    }
    paint::blend_image(
        dc,
        &RECT {
            left: 1,
            top: 1,
            right: w + 1,
            bottom: h + 1,
        },
        sw,
        sh,
        &bits,
    );
}
