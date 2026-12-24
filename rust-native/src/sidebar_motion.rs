//! Rotate only the disclosure glyph. Tree layout and scrolling commit immediately.
use super::*;

pub(super) const TIMER: usize = 0x574d;
thread_local! {
    static ACTIVE: Cell<Option<Turn>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct Turn {
    tree: HWND,
    row: HTREEITEM,
    start: Instant,
    from: f32,
    to: f32,
    angle: f32,
}

fn enabled() -> bool {
    let mut enabled = 0i32;
    !appearance::current().high_contrast()
        && unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(std::ptr::from_mut(&mut enabled).cast()),
                Default::default(),
            )
            .is_ok()
        }
        && enabled != 0
}

pub(super) fn stop(tree: HWND) {
    if let Some(old) = ACTIVE.get().filter(|a| a.tree == tree) {
        ACTIVE.set(None);
        unsafe {
            let _ = KillTimer(Some(tree), TIMER);
        }
        repaint_row(tree, old.row);
    }
}

pub(super) fn begin(tree: HWND, row: HTREEITEM, expanding: bool) {
    let to = if expanding { 90.0 } else { 0.0 };
    let mut from = 90.0 - to;
    if let Some(old) = ACTIVE.get() {
        if old.tree == tree && old.row == row {
            from = old.angle;
        }
        stop(old.tree);
    }
    if from == to
        || !unsafe { IsWindowVisible(tree) }.as_bool()
        || !enabled()
        || crate::sidebar_dragging()
    {
        return;
    }
    if unsafe { SetTimer(Some(tree), TIMER, 15, None) } != 0 {
        ACTIVE.set(Some(Turn {
            tree,
            row,
            start: Instant::now(),
            from,
            to,
            angle: from,
        }));
    }
}

pub(super) fn tick(tree: HWND) {
    let Some(mut turn) = ACTIVE.get().filter(|a| a.tree == tree) else {
        return;
    };
    let t = turn.start.elapsed().as_secs_f32() / 0.120;
    if t >= 1.0 {
        stop(tree);
        return;
    }
    turn.angle = turn.to + (turn.from - turn.to) * (1.0 - t).powi(2);
    ACTIVE.set(Some(turn));
    repaint_row(tree, turn.row);
}

pub(super) fn icon(tree: HWND, row: HTREEITEM, expanded: bool) -> chrome_paint::Icon {
    if let Some(turn) = ACTIVE
        .get()
        .filter(|a| a.tree == tree && a.row == row && (a.to > 0.) == expanded)
    {
        chrome_paint::Icon::ChevronTurn((turn.angle / 5.).round() as u8)
    } else if expanded {
        chrome_paint::Icon::ChevronDown
    } else {
        chrome_paint::Icon::ChevronRight
    }
}
