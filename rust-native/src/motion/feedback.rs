//! Derive overlay geometry from the current editor and the last painted preview.
use super::*;

fn scaled(host: HWND, control: HWND, b: D2D_RECT_F) -> Option<RECT> {
    let p = rect(host, control)?;
    let k = unsafe { GetDpiForWindow(control) } as f32 / 96.;
    let x = |v: f32| p.left + (v * k).round() as i32;
    let y = |v: f32| p.top + (v * k).round() as i32;
    let r = RECT {
        left: x(b.left).max(p.left),
        right: x(b.right).min(p.right),
        top: y(b.top).max(p.top),
        bottom: y(b.bottom).min(p.bottom),
    };
    (r.right > r.left && r.bottom > r.top).then_some(r)
}
fn source(host: HWND, ed: HWND, pos: usize, marker: bool) -> Option<RECT> {
    let p = rect(host, ed)?;
    let line = editor::call(ed, 2166, pos, 0) as usize; // SCI_LINEFROMPOSITION
    let height = editor::call(ed, 2279, line, 0) as i32; // SCI_TEXTHEIGHT
    let top = p.top + editor::call(ed, 2165, 0, pos as isize) as i32; // SCI_POINTYFROMPOSITION
    let x = p.left + editor::call(ed, 2164, 0, pos as isize) as i32; // SCI_POINTXFROMPOSITION
    if height <= 0 || top < p.top || top + height > p.bottom || x < p.left || x >= p.right {
        return None;
    }
    let half = if marker { height / 2 } else { 0 };
    let right = if marker {
        x + height
    } else {
        let end = editor::call(ed, 2136, line, 0); // SCI_GETLINEENDPOSITION
        let last = editor::call(ed, 2164, 0, end) as i32 + p.left;
        if last > x { last } else { p.right }
    };
    Some(RECT {
        left: (x - half).max(p.left),
        right: right.min(p.right),
        top,
        bottom: top + height,
    })
}

impl Scene<'_> {
    fn highlight(&self, r: RECT, hold: f32, end: f32) -> Result<()> {
        let v = self.block(r, appearance::current().accent)?;
        fade(&self.graphics.device, &v, 0.24, hold, end)
    }
}

#[derive(Clone, Copy)]
struct Heading {
    revision: u64,
    line: usize,
    row: usize,
    old: Option<RECT>,
}

thread_local! {
    static HEADING: Cell<Option<Heading>> = const { Cell::new(None) };
}

pub(super) fn cancel() {
    HEADING.set(None);
}

pub fn navigate(w: Window, revision: u64, line: usize, row: usize, old: Option<RECT>) {
    if !active(w.host) {
        return;
    }
    HEADING.set(Some(Heading {
        revision,
        line,
        row,
        old,
    }));
    if !unsafe { IsWindowVisible(w.preview) }.as_bool() {
        after_preview()
    }
}

// Use the actual text metrics of the frame already requested by navigation.
// Forcing UpdateWindow here would block the click and can paint twice.
pub fn after_preview() {
    let Some(Heading {
        revision,
        line,
        row,
        old,
    }) = HEADING.take()
    else {
        return;
    };
    let Some((w, bounds)) = app::APP.with_borrow(|slot| {
        let a = slot.as_ref()?;
        (a.revision == revision && a.parsed_revision == Some(revision))
            .then(|| (a.window, a.preview_frame.heading_bounds(row)))
    }) else {
        return;
    };
    let start = editor::call(w.editor, 2167, line, 0);
    let src = if start >= 0 {
        source(w.host, w.editor, start as usize, false)
    } else {
        None
    };
    let dest = bounds.and_then(|b| scaled(w.host, w.preview, b));
    if src.is_none() && dest.is_none() {
        return;
    }
    play(w.host, "heading", |s| {
        for rect in [src, dest].into_iter().flatten() {
            s.highlight(rect, 0.12, 0.59)?;
        }
        if let Some((a, b)) = old
            .zip(crate::sidebar::chapter_marker())
            .filter(|(a, b)| a.top != b.top)
            && let Some(tree) = rect(w.host, w.sidebar.outline)
        {
            let marker = s.block(
                RECT {
                    left: tree.left + b.left,
                    right: tree.left + b.right,
                    top: b.top,
                    bottom: b.bottom,
                },
                appearance::current().accent,
            )?;
            unsafe {
                marker.SetOffsetY(&curve(
                    &s.graphics.device,
                    (tree.top + a.top) as f32,
                    (tree.top + b.top) as f32,
                    0.175,
                )?)?;
            }
            fade(&s.graphics.device, &marker, 1., 0.15, 0.2)?;
        }
        s.show(0.59)
    })
}

// Rasterize the thin connector only once. Cap the transparent texture at
// 2 MiB even if source and preview have scrolled to opposite corners.
fn trail(s: &Scene, p: RECT, t: RECT) -> Result<()> {
    use tiny_skia::{Paint, PathBuilder, Pixmap, Stroke, Transform};
    let (x, y) = ((p.left + p.right) / 2, p.bottom + 2);
    let (tx, ty) = ((t.left + t.right) / 2, t.bottom + 2);
    let arc = (p.bottom - p.top).clamp(8, 36);
    let width = x - tx + 4;
    let height = (ty - y).abs() + arc + 6;
    if width < 16 || i64::from(width) * i64::from(height) > 512 * 1024 {
        return Ok(());
    }
    let top = y.min(ty) - 3;
    let mut line = PathBuilder::new();
    line.move_to((width - 2) as f32, (y - top) as f32);
    line.quad_to(
        width as f32 * 0.5,
        (y + ty - 2 * top) as f32 * 0.5 + 2. * arc as f32,
        2.,
        (ty - top) as f32,
    );
    let Some(path) = line.finish() else {
        return Ok(());
    };
    let Some(mut pixmap) = Pixmap::new(width as u32, height as u32) else {
        return Ok(());
    };
    let [red, green, blue] = appearance::current().accent.0;
    let mut paint = Paint::default();
    // Pixmap stores RGBA; the composition surface consumes premultiplied BGRA.
    paint.set_color_rgba8(blue, green, red, 230);
    let stroke = Stroke {
        width: (arc as f32 / 10.).max(1.5),
        ..Default::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    let v = s.pixels(pixmap.width(), pixmap.height(), pixmap.data())?;
    let d = &s.graphics.device;
    unsafe {
        let clip = d.CreateRectangleClip()?;
        clip.SetTop2(0.)?;
        clip.SetBottom2(height as f32)?;
        clip.SetLeft(&curve(d, width as f32, 0., 0.33)?)?;
        clip.SetRight2(width as f32)?;
        v.SetClip(&clip)?;
        v.SetOffsetX2((tx - 2) as f32)?;
        v.SetOffsetY2(top as f32)?;
        fade(d, &v, 0.90, 0.19, 0.40)?;
    }
    Ok(())
}

pub fn task(w: Window, offset: usize, hit: D2D_RECT_F, checked: bool) {
    let Some(p) = scaled(w.host, w.preview, hit) else {
        return;
    };
    let target = source(w.host, w.editor, offset, true);
    play(w.host, "task", |s| unsafe {
        let d = &s.graphics.device;
        s.highlight(p, 0.045, 0.26)?;
        let edge = (p.right - p.left).min(p.bottom - p.top);
        if checked
            && (8..=128).contains(&edge)
            && let Some(pixels) = crate::chrome_paint::icon_pixels(
                crate::chrome_paint::Icon::Check,
                edge,
                appearance::current().accent,
            )
        {
            let check = s.pixels(edge as u32, edge as u32, &pixels)?;
            let clip = d.CreateRectangleClip()?;
            clip.SetLeft2(0.)?;
            clip.SetTop2(0.)?;
            clip.SetRight(&curve(d, 0., edge as f32, 0.115)?)?;
            clip.SetBottom2(edge as f32)?;
            check.SetClip(&clip)?;
            check.SetOffsetX2(p.left as f32)?;
            check.SetOffsetY2(p.top as f32)?;
            fade(d, &check, 1., 0.115, 0.175)?;
        }
        if let Some(t) = target {
            s.highlight(t, 0.30, 0.53)?;
            trail(s, p, t)?;
        }
        s.show(0.53)
    })
}

pub fn picture(
    canvas: HWND,
    fit: D2D_RECT_F,
    revision: u64,
    hit: &crate::preview::PictureHit,
    opening: bool,
) {
    stop();
    // A viewer can outlive its source document. Do not project an old image
    // onto a new revision or another occurrence of the same graphic.
    let Some(w) = app::APP.with_borrow(|slot| {
        let a = slot.as_ref()?;
        (a.revision == revision
            && a.parsed_revision == Some(revision)
            && a.assets.ready.get(&hit.graphic)?.as_ref()?.values.len() <= 8 * 1024 * 1024
            && a.preview_frame.contains_picture(hit))
        .then_some(a.window)
    }) else {
        return;
    };
    let target = if opening { canvas } else { w.host };
    let Some(area) = client(target) else { return };
    let Some(preview) = scaled(target, w.preview, hit.bounds) else {
        return;
    };
    let Some(view) = rect(target, canvas) else {
        return;
    };
    let large = RECT {
        left: view.left + fit.left.round() as i32,
        top: view.top + fit.top.round() as i32,
        right: view.left + fit.right.round() as i32,
        bottom: view.top + fit.bottom.round() as i32,
    };
    let (from, to) = if opening {
        (preview, large)
    } else {
        (large, preview)
    };
    let kind = if opening { "zoom_in" } else { "zoom_out" };
    play(target, kind, |scene| unsafe {
        let duration = 0.245;
        if opening {
            scene.block(area, appearance::current().canvas)?;
        } else {
            // The real thumbnail is already visible under the returning
            // visual. Mask just its bounds so its edges do not appear twice.
            // Direct2D antialiases fractional texel boundaries. Include
            // the fringe outside the rounded hit box in the same mask.
            scene.block(
                RECT {
                    left: preview.left - 1,
                    top: preview.top - 1,
                    right: preview.right + 1,
                    bottom: preview.bottom + 1,
                },
                appearance::current().preview,
            )?;
        }
        // Reuse the already decoded PBGRA preview. Avoid decoding, copying or
        // allocating a second full-resolution bitmap for a 245 ms transition.
        let (image, width, height) = app::APP.with_borrow(|slot| {
            let p = slot
                .as_ref()
                .and_then(|a| a.assets.ready.get(&hit.graphic))
                .and_then(Option::as_ref)
                .ok_or_else(|| Error::from_hresult(E_FAIL))?;
            scene
                .pixels(p.width, p.height, &p.values)
                .map(|v| (v, p.width as f32, p.height as f32))
        })?;
        let d = &scene.graphics.device;
        let scale = d.CreateScaleTransform()?;
        let fit_scale =
            |r: RECT| ((r.right - r.left) as f32 / width).min((r.bottom - r.top) as f32 / height);
        let factor = curve(d, fit_scale(from), fit_scale(to), duration)?;
        scale.SetScaleX(&factor)?;
        scale.SetScaleY(&factor)?;
        image.SetTransform(&scale)?;
        let center = |r: RECT| {
            (
                ((r.left + r.right) as f32 - width * fit_scale(r)) * 0.5,
                ((r.top + r.bottom) as f32 - height * fit_scale(r)) * 0.5,
            )
        };
        let ((x, y), (tx, ty)) = (center(from), center(to));
        image.SetOffsetX(&curve(d, x, tx, duration)?)?;
        image.SetOffsetY(&curve(d, y, ty, duration)?)?;
        fade(d, &scene.root, 1., 0.21, duration)?;
        scene.show(duration)
    })
}
