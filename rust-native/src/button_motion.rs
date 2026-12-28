//! Only animate the fill or glyph of a single owner-drawn control. Keeping
//! these independent from the document transition avoids rebuilding a visual
//! tree every time the mouse crosses a toolbar button.
use std::{cell::RefCell, collections::HashMap, time::Instant};
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

use crate::{chrome_paint::Icon, motion, repaint};

pub const TIMER: usize = 0x6d34;
thread_local! {
    static LIVE: RefCell<HashMap<usize, Tween>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    seconds: f32,
}

impl Tween {
    fn value(self, now: Instant) -> f32 {
        let fraction =
            (now.saturating_duration_since(self.start).as_secs_f32() / self.seconds).min(1.);
        self.to + (self.from - self.to) * (1. - fraction).powi(2)
    }
}

fn get(w: HWND) -> Option<Tween> {
    LIVE.with_borrow(|m| m.get(&(w.0 as usize)).copied())
}

pub fn cancel(w: HWND) {
    if LIVE
        .with_borrow_mut(|m| m.remove(&(w.0 as usize)))
        .is_some()
    {
        unsafe {
            let _ = KillTimer(Some(w), TIMER);
        }
    }
}

fn start(w: HWND, on: bool, seconds: f32) {
    let to = if on { 1. } else { 0. };
    let now = Instant::now();
    let from = get(w).map_or(1. - to, |a| a.value(now));
    if from == to
        || !unsafe { IsWindowVisible(w) }.as_bool()
        || !motion::enabled()
        || unsafe { SetTimer(Some(w), TIMER, 16, None) } == 0
    {
        cancel(w);
        return;
    }
    LIVE.with_borrow_mut(|m| {
        m.insert(
            w.0 as usize,
            Tween {
                from,
                to,
                start: now,
                seconds,
            },
        )
    });
}

pub fn tick(w: HWND) {
    let Some(t) = get(w) else { return };
    if t.start.elapsed().as_secs_f32() >= t.seconds {
        cancel(w)
    }
    repaint::control(w)
}

pub fn hover(w: HWND, on: bool) {
    let id = unsafe { GetDlgCtrlID(w) } as usize;
    if matches!(
        id,
        crate::OPEN
            | crate::SAVE
            | crate::COMMAND_MENU
            | crate::FIND
            | crate::APPEARANCE
            | crate::SPLIT
            | crate::NARROW_EDITOR
            | crate::NARROW_PREVIEW
            | crate::sidebar::WORKSPACE_TAB
            | crate::sidebar::RECENT_TAB
            | crate::sidebar::OUTLINE_TAB
    ) {
        start(w, on, if on { 0.08 } else { 0.10 })
    }
}

pub fn strength(w: HWND, hot: bool) -> Option<u16> {
    get(w)
        .filter(|t| (t.to > 0.) == hot)
        .map(|t| (t.value(Instant::now()) * 100.).round() as u16)
}

pub fn turn(w: HWND, open: bool) {
    start(w, open, 0.12)
}

pub fn chevron(w: HWND, open: bool) -> Icon {
    if let Some(strength) = strength(w, open) {
        Icon::ChevronTurn(((strength * 18 + 50) / 100) as u8)
    } else if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn reversed_hover_keeps_current_color_and_finishes_at_rest() {
        let start = Instant::now();
        let mid = start + Duration::from_millis(40);
        let fade = Tween {
            from: 0.,
            to: 1.,
            start,
            seconds: 0.08,
        };
        assert_eq!(fade.value(mid), 0.75);
        let back = Tween {
            from: fade.value(mid),
            to: 0.,
            start: mid,
            seconds: 0.1,
        };
        assert_eq!(back.value(mid), fade.value(mid));
        assert_eq!(back.value(start + Duration::from_millis(200)), 0.);
    }
}
