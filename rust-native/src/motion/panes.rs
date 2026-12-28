//! Region-limited sidebar and mode transitions.
use super::*;

// Incoming panes reveal through a solid color veil. Only moving content
// needs a snapshot, and never on every frame.
pub fn sidebar(window: Window, opening: bool, width: i32) {
    transition(window, 0, width, !opening, None);
}

pub fn mode(w: Window, next: [RECT; 4]) {
    let old = crate::FRAMES.get();
    let tab = |r: [RECT; 4]| match (r[1].right > 0, r[2].right > 0) {
        (true, true) => w.split_tab,
        (true, false) => w.editor_tab,
        (false, true) => w.preview_tab,
        _ => HWND::default(),
    };
    let (from, to) = (tab(old), tab(next));
    if from == to || from.is_invalid() || to.is_invalid() {
        return;
    }
    // Keep the persistent pane and its toolbar out of the transition.
    // This also halves the typical readback when leaving split mode.
    let pane = if to == w.split_tab {
        if from == w.editor_tab {
            next[2]
        } else {
            next[1]
        }
    } else if to == w.editor_tab {
        old[2]
    } else {
        old[1]
    };
    transition(
        w,
        pane.left,
        pane.right,
        to == w.preview_tab || from == w.editor_tab,
        Some((from, to)),
    );
}

fn reveal_pane(s: &Scene, region: RECT, move_left: bool) -> Result<()> {
    let d = &s.device;
    let palette = appearance::current();
    let width = (region.right - region.left) as f32;
    let (left, right) = (region.left as f32, region.right as f32);
    let (start, end) = if move_left {
        (right, left)
    } else {
        (left, right)
    };
    let edge = curve(d, start, end, PANEL)?;
    // A captured strip of the old document would duplicate the first
    // characters beside the new pane. Two single pixels suffice here.
    let veil = s.block(region, palette.chrome.mix(palette.accent, 8))?;
    let line = s.block(
        RECT {
            right: region.left + 2,
            ..region
        },
        palette.accent,
    )?;
    unsafe {
        let scale = d.CreateScaleTransform()?;
        scale.SetScaleY2((region.bottom - region.top) as f32)?;
        scale.SetScaleX(&curve(d, width, 0., PANEL)?)?;
        veil.SetTransform(&scale)?;
        if !move_left {
            veil.SetOffsetX(&edge)?;
        }
        line.SetOffsetX(&edge)?;
    }
    fade(d, &veil, 0.92, 0.01, PANEL)?;
    fade(d, &line, 0.80, 0.09, PANEL)
}

// The format buttons are separate HWNDs. A single layout batch can still
// expose a partially painted row while the panes resize. Move the previous
// strip as a unit until the real controls reach their new dock offset.
fn slide_formats(s: &Scene, area: RECT, sidebar: i32, opening: bool) -> Result<()> {
    if !within_budget(area) {
        return Ok(());
    }
    let Some(geometry) = crate::Geometry::of(s.host) else {
        return Ok(());
    };
    let delta = sidebar + geometry.scale(4) - geometry.scale(crate::sidebar::COLLAPSED);
    let shift = if opening { delta } else { -delta };
    if !opening {
        // The disclosure gutter changes width too. Without a backing strip
        // a few characters of the final toolbar peek out before its origin.
        let backing = s.block(RECT { left: 0, ..area }, appearance::current().chrome)?;
        fade(&s.device, &backing, 1., PANEL - 0.015, PANEL)?;
    }
    let old = s.add(&s.snapshot(area)?)?;
    unsafe {
        old.SetOffsetX(&curve(
            &s.device,
            area.left as f32,
            (area.left + shift) as f32,
            PANEL,
        )?)?;
        old.SetOffsetY2(area.top as f32)?;
    }
    // Drop at the aligned endpoint. Cross-fading offset labels doubles text.
    fade(&s.device, &old, 1., PANEL - 0.015, PANEL)
}

fn transition(
    window: Window,
    left: i32,
    right: i32,
    move_left: bool,
    buttons: Option<(HWND, HWND)>,
) {
    let host = window.host;
    let [bar, edit, read, formats] = crate::FRAMES.get();
    let Some(bounds) = client(host) else {
        stop();
        return;
    };
    let last = LAST.replace(Some(Instant::now()));
    if last.is_some_and(|t| t.elapsed() < Duration::from_millis(110)) || crate::sidebar_dragging() {
        stop();
        return;
    }
    let Some(pane) = [edit, read].into_iter().find(|r| r.right > r.left) else {
        return;
    };
    let kind = if buttons.is_some() { "mode" } else { "sidebar" };
    let right = right.min(bounds.right);
    if left < 0 || right <= left || bar.bottom >= pane.bottom || pane.bottom > bounds.bottom {
        return;
    }
    let opening = buttons.map_or(!move_left, |(_, to)| to == window.split_tab);
    let region = RECT {
        left,
        right,
        top: if buttons.is_some() {
            pane.top
        } else {
            bar.bottom
        },
        bottom: pane.bottom,
    };
    let width = (right - left) as f32;
    let full = opening || within_budget(region);
    if !full && buttons.is_none() {
        stop();
        return;
    }
    play(host, kind, |s| unsafe {
        let d = &s.device;
        if opening {
            reveal_pane(s, region, move_left)?;
            if buttons.is_none() {
                slide_formats(s, formats, right, true)?;
            }
        } else if full {
            if buttons.is_none() {
                slide_formats(s, formats, right, false)?;
            }
            // Alpha blending two pages makes the text appear double. An opaque
            // moving edge always presents exactly one version at each pixel.
            let layer = s.add(&s.snapshot(region)?)?;
            layer.SetOffsetY2(region.top as f32)?;
            let clip = d.CreateRectangleClip()?;
            clip.SetTop2(0.)?;
            clip.SetBottom2((region.bottom - region.top) as f32)?;
            let shift = if buttons.is_some_and(|(from, _)| from != window.split_tab) {
                24_f32.min(width)
            } else {
                width
            };
            let x = left as f32;
            if move_left {
                layer.SetOffsetX(&curve(d, x, x - shift, PANEL)?)?;
                clip.SetLeft(&curve(d, 0., shift, PANEL)?)?;
                clip.SetRight(&curve(d, width, shift, PANEL)?)?;
            } else {
                layer.SetOffsetX(&curve(d, x, x + shift, PANEL)?)?;
                clip.SetLeft(&curve(d, 0., width - shift, PANEL)?)?;
                clip.SetRight(&curve(d, width, width - shift, PANEL)?)?;
            }
            layer.SetClip(&clip)?;
        }
        if let Some((from, to)) = buttons
            && let (Some(a), Some(b)) = (rect(host, from), rect(host, to))
        {
            let unit = ((b.right - b.left) / 6).max(1);
            let mark = s.block(
                RECT {
                    left: b.left + unit,
                    top: b.bottom - 2,
                    right: b.right - unit,
                    bottom: b.bottom,
                },
                appearance::current().accent,
            )?;
            mark.SetOffsetX(&curve(
                d,
                (a.left + unit) as f32,
                (b.left + unit) as f32,
                0.18,
            )?)?;
            fade(d, &mark, 1., 0.16, PANEL)?;
        }
        s.show(PANEL)
    })
}
