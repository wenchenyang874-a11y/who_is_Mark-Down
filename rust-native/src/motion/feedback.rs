//! Derive overlay geometry from the current editor and the last painted preview.
use super::*;
use std::ops::Range;

// Jump feedback needs to survive the user's gaze moving between panes.
// Keep the short outline, task and chapter-marker animations independent.
const JUMP_HOLD: f32 = 1.10;
const JUMP_END: f32 = 1.80;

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
fn task_marker(host: HWND, ed: HWND, pos: usize) -> Option<RECT> {
    let p = rect(host, ed)?;
    let line = editor::call(ed, editor::SCI_LINEFROMPOSITION, pos, 0) as usize;
    let height = editor::call(ed, editor::SCI_TEXTHEIGHT, line, 0) as i32;
    let top = p.top + editor::call(ed, editor::SCI_POINTYFROMPOSITION, 0, pos as isize) as i32;
    let x = p.left + editor::call(ed, editor::SCI_POINTXFROMPOSITION, 0, pos as isize) as i32;
    if height <= 0 || top < p.top || top + height > p.bottom || x < p.left || x >= p.right {
        return None;
    }
    Some(RECT {
        left: (x - height / 2).max(p.left),
        right: (x + height).min(p.right),
        top,
        bottom: top + height,
    })
}

// Point hits and formulas share one geometry path. Scintilla reports the
// actual display coordinates, including soft wraps, blank lines and tabs.
fn source_areas(w: Window, span: Range<usize>) -> [Option<RECT>; 3] {
    let ed = w.editor;
    let Some(mut p) = rect(w.host, ed) else {
        return [None; 3];
    };
    let x = |pos: usize| {
        p.left + editor::call(ed, editor::SCI_POINTXFROMPOSITION, 0, pos as isize) as i32
    };
    let point = |pos: usize| POINT {
        x: x(pos),
        y: p.top + editor::call(ed, editor::SCI_POINTYFROMPOSITION, 0, pos as isize) as i32,
    };
    let first = point(span.start);
    let mut end = point(span.end);
    let height = editor::call(ed, editor::SCI_TEXTHEIGHT, 0, 0) as i32;
    if span.is_empty() {
        end.x = p.right; // Blank lines still need a visible destination.
    } else if first.y != end.y {
        let first_line = editor::call(ed, editor::SCI_LINEFROMPOSITION, span.start, 0) as usize;
        let last_line = editor::call(ed, editor::SCI_LINEFROMPOSITION, span.end, 0) as usize;
        let origin = editor::call(ed, editor::SCI_POSITIONFROMLINE, first_line, 0) as usize;
        p.left = x(origin).max(p.left);
        // Preserve the single full-width band for fenced display math only.
        // A single logical line, however long, ends at its final glyph.
        if first_line != last_line
            && first.x == p.left
            && span.end == editor::line_end(ed, last_line)
        {
            end.x = p.right;
        }
    }
    highlight_rows(p, first, end, height)
}

fn highlight_rows(p: RECT, first: POINT, end: POINT, height: i32) -> [Option<RECT>; 3] {
    let clip = |left: i32, top: i32, right: i32, bottom: i32| {
        let area = RECT {
            left: left.max(p.left),
            right: right.min(p.right),
            top: top.max(p.top),
            bottom: bottom.min(p.bottom),
        };
        (area.left < area.right && area.top < area.bottom).then_some(area)
    };
    if first.y == end.y || (first.x == p.left && end.x == p.right) {
        return [clip(first.x, first.y, end.x, end.y + height), None, None];
    }
    // The end x belongs to the last display row, even when it is left of
    // the caret. No overlap or per-row allocations for long paragraphs.
    [
        clip(first.x, first.y, p.right, first.y + height),
        clip(p.left, first.y + height, p.right, end.y),
        clip(p.left, end.y, end.x, end.y + height),
    ]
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
    quick: bool,
}

thread_local! {
    static HEADING: Cell<Option<Heading>> = const { Cell::new(None) };
}

pub(super) fn cancel() {
    HEADING.set(None);
}

pub fn source_jump(w: Window, span: Range<usize>) {
    if !active(w.host) {
        return;
    }
    let areas = source_areas(w, span);
    if areas.iter().any(Option::is_some) {
        play(w.host, "source_jump", |s| {
            for area in areas.into_iter().flatten() {
                s.highlight(area, JUMP_HOLD, JUMP_END)?;
            }
            s.show(JUMP_END)
        });
    }
}

pub fn navigate(w: Window, revision: u64, line: usize, row: usize, old: Option<RECT>, quick: bool) {
    if !active(w.host) {
        return;
    }
    HEADING.set(Some(Heading {
        revision,
        line,
        row,
        old,
        quick,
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
        quick,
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
    let start = editor::call(w.editor, editor::SCI_POSITIONFROMLINE, line, 0);
    let src = if let Ok(start) = usize::try_from(start) {
        source_areas(w, start..editor::line_end(w.editor, line))
    } else {
        [None; 3]
    };
    let dest = bounds.and_then(|b| scaled(w.host, w.preview, b));
    if src.iter().all(Option::is_none) && dest.is_none() {
        return;
    }
    play(w.host, "heading", |s| {
        let (hold, end) = if quick {
            (JUMP_HOLD, JUMP_END)
        } else {
            (0.12, 0.59)
        };
        for rect in src.into_iter().chain([dest]).flatten() {
            s.highlight(rect, hold, end)?;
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
        s.show(end)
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
    let target = task_marker(w.host, w.editor, offset);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn a_short_continuation_can_end_left_of_the_clicked_character() {
        let bounds = area(46, 0, 385, 515);
        let first = POINT { x: 190, y: 60 };
        let end = POINT { x: 95, y: 80 };
        assert_eq!(
            highlight_rows(bounds, first, end, 20),
            [
                Some(area(190, 60, 385, 80)),
                None,
                Some(area(46, 80, 95, 100))
            ]
        );
        assert_eq!(
            highlight_rows(bounds, POINT { x: 62, y: 80 }, end, 20),
            [Some(area(62, 80, 95, 100)), None, None]
        );
    }

    #[test]
    fn long_ranges_exclude_the_gutter_and_clip_at_the_viewport() {
        let bounds = area(46, 20, 385, 155);
        let first = POINT { x: 109, y: 40 };
        assert_eq!(
            highlight_rows(bounds, first, POINT { x: 88, y: 120 }, 20),
            [
                Some(area(109, 40, 385, 60)),
                Some(area(46, 60, 385, 120)),
                Some(area(46, 120, 88, 140))
            ]
        );
        assert_eq!(
            highlight_rows(bounds, first, POINT { x: 88, y: 40000 }, 20),
            [
                Some(area(109, 40, 385, 60)),
                Some(area(46, 60, 385, 155)),
                None
            ]
        );
        assert_eq!(
            highlight_rows(bounds, POINT { x: 46, y: 0 }, POINT { x: 385, y: 180 }, 20),
            [Some(bounds), None, None]
        );
    }
}
