//! A single non-interactive surface spans the frame and independent child HWNDs.
//! The editor and the preview keep their native text and input paths.
use super::*;
use windows::Win32::{
    Foundation::{COLORREF, POINT, RECT, SIZE},
    Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
};

#[derive(Clone, Copy)]
struct Layer {
    window: HWND,
    bounds: RECT,
    revision: u64,
    opacity: u8,
}
thread_local! {static LAYER:std::cell::Cell<Option<Layer>>=const{std::cell::Cell::new(None)};}
pub fn clear() {
    if let Some(layer) = LAYER.take() {
        unsafe {
            let _ = DestroyWindow(layer.window);
        }
    }
}
pub fn sync(host: HWND) {
    unsafe {
        if !IsWindowVisible(host).as_bool()
            || IsIconic(host).as_bool()
            || appearance::current().high_contrast()
        {
            clear();
            return;
        }
        let Ok(settings) = APP.try_with(|s| {
            s.try_borrow().ok().map(|slot| {
                let app = slot.as_ref()?;
                let bg = &app.appearance.background;
                (bg.global && bg.opacity > 0 && app.background_image.is_some())
                    .then_some((app.background_revision, bg.opacity))
            })
        }) else {
            return;
        };
        let Some(choice) = settings else { return };
        let Some((revision, opacity)) = choice else {
            clear();
            return;
        };
        let mut bounds = RECT::default();
        if DwmGetWindowAttribute(
            host,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut bounds).cast(),
            size_of::<RECT>() as u32,
        )
        .is_err()
            && GetWindowRect(host, &mut bounds).is_err()
        {
            return;
        }
        let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 40_000_000 {
            clear();
            return;
        }
        let old = LAYER.get();
        let layer = if let Some(prev) = old {
            if prev.revision == revision
                && prev.opacity == opacity
                && prev.bounds.right - prev.bounds.left == width
                && prev.bounds.bottom - prev.bounds.top == height
            {
                if prev.bounds != bounds {
                    let _ = SetWindowPos(
                        prev.window,
                        None,
                        bounds.left,
                        bounds.top,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    LAYER.set(Some(Layer { bounds, ..prev }));
                }
                return;
            }
            prev.window
        } else {
            // A layered window with WS_EX_TRANSPARENT never participates in hit tests.
            let Ok(h) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(host),
                None,
                None,
                None,
            ) else {
                return;
            };
            h
        };
        let done = chrome_paint::with_bitmap(width, height, |dc| {
            let pixels = APP.with_borrow(|s| {
                let slot = s.as_ref()?;
                let image = slot.background_image.as_ref()?;
                let sw = image.width as i32;
                let sh = image.height as i32;
                let factor = (width as f64 / sw as f64).max(height as f64 / sh as f64);
                let w = (factor * sw as f64).ceil() as i32;
                let h = (factor * sh as f64).ceil() as i32;
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: sw,
                        biHeight: -sh,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                Some(StretchDIBits(
                    dc,
                    (width - w) / 2,
                    (height - h) / 2,
                    w,
                    h,
                    0,
                    0,
                    sw,
                    sh,
                    Some(image.values.as_ptr().cast()),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                ))
            })?;
            if pixels <= 0 {
                return None;
            }
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: (background::strength(opacity) * 255.).round() as u8,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                layer,
                None,
                Some(&POINT {
                    x: bounds.left,
                    y: bounds.top,
                }),
                Some(&SIZE {
                    cx: width,
                    cy: height,
                }),
                Some(dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .ok()
        });
        if done.is_none() {
            let _ = DestroyWindow(layer);
            LAYER.set(None);
            app::log_event("wallpaper_failed", json!({}));
            return;
        }
        LAYER.set(Some(Layer {
            window: layer,
            bounds,
            revision,
            opacity,
        }));
        if old.is_none() {
            let after = GetWindow(host, GW_HWNDPREV)
                .ok()
                .filter(|h| *h != layer)
                .unwrap_or(HWND_TOP);
            let _ = SetWindowPos(
                layer,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}
