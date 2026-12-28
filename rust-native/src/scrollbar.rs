use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{
            GetCapture, GetFocus, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT,
            TrackMouseEvent,
        },
        WindowsAndMessaging::*,
    },
};

use crate::{
    Geometry,
    app::{self, APP, PREVIEW_SCROLL_STEPS},
    appearance, chrome_paint, editor, sidebar,
};

pub const EDITOR: usize = 185;
pub const PREVIEW: usize = 186;
pub const SIDEBAR: usize = 187;
pub const WIDTH: i32 = 12;

const APPLY_DRAG: u32 = WM_APP + 20;
const HOVER_TIMER: usize = 1;
const HOVER_TIME: Duration = Duration::from_millis(110);

#[derive(Clone, Copy)]
enum Source {
    Editor(HWND),
    Preview,
    Sidebar(HWND),
}

#[derive(Clone, Copy)]
struct Thumb {
    top: i32,
    size: i32,
    travel: i32,
}

#[derive(Clone, Copy)]
struct Drag {
    window: HWND,
    source: Source,
    inset: i32,
    grab: i32,
    maximum: usize,
    thumb: Thumb,
    applied: usize,
    posted: bool,
}

impl Drag {
    fn move_to(&mut self, y: i32) {
        self.thumb.top = (y - self.grab).clamp(self.inset, self.inset + self.thumb.travel);
    }

    fn position(self) -> usize {
        let travel = self.thumb.travel as u64;
        (((self.thumb.top - self.inset) as u64 * self.maximum as u64 + travel / 2) / travel)
            as usize
    }
}

#[derive(Clone, Copy)]
struct Hover {
    from: f32,
    to: f32,
    start: Instant,
}

impl Hover {
    fn value(self) -> f32 {
        let step = (self.start.elapsed().as_secs_f32() / HOVER_TIME.as_secs_f32()).min(1.0);
        self.from + (self.to - self.from) * step
    }
}

thread_local! {
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
    static HOVER: RefCell<HashMap<usize, Hover>> = RefCell::new(HashMap::new());
    // A tree repaints on each row-hover tick. Only its scroll metrics and
    // identity can change the thumb when the rail itself has not moved.
    static SIDEBAR_RANGE: Cell<Option<(HWND, HWND, Range)>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Range {
    start: usize,
    max: usize,
    page: usize,
    grip_page: usize,
}

fn source(window: HWND) -> Option<Source> {
    match unsafe { GetDlgCtrlID(window) } as usize {
        PREVIEW => Some(Source::Preview),
        SIDEBAR => {
            let tree = HWND(unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *mut _);
            unsafe { IsWindowVisible(tree) }
                .as_bool()
                .then_some(Source::Sidebar(tree))
        }
        _ => APP.with(|slot| {
            slot.try_borrow()
                .ok()?
                .as_ref()
                .map(|app| Source::Editor(app.window.editor))
        }),
    }
}

fn range(source: Source) -> Range {
    let (start, max, page) = match source {
        Source::Preview => {
            return APP.with(|slot| {
                slot.try_borrow()
                    .ok()
                    .and_then(|slot| {
                        slot.as_ref().map(|app| {
                            let (start, max, page) = app.preview_scroll_state();
                            Range {
                                start,
                                max,
                                page,
                                grip_page: app.preview_grip_page(),
                            }
                        })
                    })
                    .unwrap_or_default()
            });
        }
        Source::Editor(editor) => editor::scroll_state(editor),
        Source::Sidebar(tree) => sidebar::scroll_state(tree),
    };
    Range {
        start,
        max,
        page,
        grip_page: page,
    }
}

fn thumb(range: &Range, bounds: &Geometry) -> Thumb {
    let inset = bounds.scale(3);
    let extent = (bounds.height - inset * 2).max(0);
    let total = range.max + range.grip_page;
    let size = (extent as u64 * range.grip_page as u64 / total.max(1) as u64) as i32;
    let size = size.max(bounds.scale(26)).min(extent);
    let travel = extent - size;
    let top = inset
        + (travel as u64 * range.start.min(range.max) as u64 / range.max.max(1) as u64) as i32;
    Thumb { top, size, travel }
}

fn set(source: Source, position: usize) {
    match source {
        Source::Preview => app::scroll_preview_units(position),
        Source::Editor(editor) => {
            editor::scroll_display(editor, position);
            app::editor_scrolled();
        }
        Source::Sidebar(tree) => sidebar::scroll_display(tree, position),
    }
}

pub fn refresh(rail: HWND) {
    crate::repaint::control(rail);
}

fn scroll_key(source: Source, key: usize) {
    let state = range(source);
    let step = if matches!(source, Source::Preview) {
        PREVIEW_SCROLL_STEPS / 2
    } else {
        1
    };
    let next = match key {
        0x21 => state.start.saturating_sub(state.page),
        0x22 => state.start.saturating_add(state.page),
        0x23 => state.max,
        0x24 => 0,
        0x26 => state.start.saturating_sub(step),
        _ => state.start.saturating_add(step),
    };
    set(source, next.min(state.max));
}

pub fn key(key: usize) {
    scroll_key(Source::Preview, key);
}

// Keep the native tree's range and keyboard behavior. Cover just its
// nonclient scrollbar with our rail, leaving the list's content width intact.
pub fn sync_sidebar(host: HWND, tree: Option<HWND>, raise: bool) {
    unsafe {
        let Ok(rail) = GetDlgItem(Some(host), SIDEBAR as i32) else {
            return;
        };
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        let mut client = RECT::default();
        let visible = tree.filter(|&tree| {
            IsWindowVisible(tree).as_bool()
                && GetWindowRect(tree, &mut rect).is_ok()
                && GetClientRect(tree, &mut client).is_ok()
                && ClientToScreen(tree, &mut origin).as_bool()
                && (rect.right > origin.x + client.right
                    || GetDlgCtrlID(tree) as usize == sidebar::OUTLINE_TREE)
        });
        let Some(tree) = visible else {
            SIDEBAR_RANGE.set(None);
            if IsWindowVisible(rail).as_bool() {
                let _ = ShowWindow(rail, SW_HIDE);
            }
            return;
        };
        if GetWindowLongPtrW(rail, GWLP_USERDATA) != tree.0 as isize {
            SetWindowLongPtrW(rail, GWLP_USERDATA, tree.0 as isize);
        }
        let height = rect.bottom - origin.y;
        // Keep the outline gutter covered even without overflow. Otherwise
        // TreeView briefly exposes a system scrollbar before our next paint.
        let width = if GetDlgCtrlID(tree) as usize == sidebar::OUTLINE_TREE {
            windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(
                SM_CXVSCROLL,
                windows::Win32::UI::HiDpi::GetDpiForWindow(tree),
            )
        } else {
            rect.right - origin.x - client.right
        };
        origin.x = rect.right - width;
        let mut current = RECT::default();
        let _ = GetWindowRect(rail, &mut current);
        let moved = raise
            || !IsWindowVisible(rail).as_bool()
            || current.left != origin.x
            || current.top != origin.y
            || current.right - current.left != width
            || current.bottom - current.top != height;
        if moved && ScreenToClient(host, &mut origin).as_bool() {
            let _ = SetWindowPos(
                rail,
                Some(HWND_TOP),
                origin.x,
                origin.y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        let state = Some((rail, tree, range(Source::Sidebar(tree))));
        if SIDEBAR_RANGE.replace(state) != state || moved {
            refresh(rail);
        }
    }
}

fn hover(window: HWND, inside: bool) -> bool {
    HOVER.with_borrow_mut(|states| {
        let to = if inside { 1.0 } else { 0.0 };
        let key = window.0 as usize;
        let transition = states.get(&key).copied();
        if transition.map_or(0.0, |hover| hover.to) != to {
            states.insert(
                key,
                Hover {
                    from: transition.map_or(0.0, Hover::value),
                    to,
                    start: Instant::now(),
                },
            );
            unsafe {
                SetTimer(Some(window), HOVER_TIMER, 16, None);
            }
            return true;
        }
        false
    })
}

fn update_pointer_hover(window: HWND, renew_tracking: bool) {
    unsafe {
        let mut cursor = POINT::default();
        let inside = GetCursorPos(&mut cursor).is_ok() && WindowFromPoint(cursor) == window;
        // A fast sweep can leave a queued move behind after the pointer has
        // left, or deliver a leave after it has already returned. Starting a
        // fade from that stale message can light the rail without tracking a
        // subsequent leave. Reconcile with the current hit before animating.
        let changed = hover(window, inside);
        if inside && (changed || renew_tracking) {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                ..Default::default()
            };
            if TrackMouseEvent(&mut track).is_err() {
                hover(window, false);
            }
        }
    }
}

fn apply_drag(window: HWND) {
    let next = DRAG.with(|cell| {
        let mut drag = cell.get().filter(|drag| drag.window == window)?;
        drag.posted = false;
        let position = drag.position();
        let next = (drag.applied != position).then_some((drag.source, position));
        drag.applied = position;
        cell.set(Some(drag));
        next
    });
    if let Some((source, position)) = next {
        set(source, position);
    }
}

fn paint(window: HWND) {
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut paint);
        if let Some(bounds) = Geometry::of(window) {
            let colors = appearance::current();
            let source = source(window);
            let background = match source {
                Some(Source::Preview) => colors.preview,
                Some(Source::Sidebar(_)) => colors.navigation(),
                _ => colors.editor,
            };
            let drag = DRAG.with(Cell::get).filter(|drag| drag.window == window);
            let grip = drag.map(|drag| drag.thumb).or_else(|| {
                let state = range(source?);
                (state.max > 0).then(|| thumb(&state, &bounds))
            });
            // The hover fade repaints at ~60 Hz; composing the rail and the
            // thumb straight onto the window DC showed the erase between them.
            let area = RECT {
                left: 0,
                top: 0,
                right: bounds.width,
                bottom: bounds.height,
            };
            chrome_paint::buffered(dc, &area, background, |dc| {
                if !matches!(source, Some(Source::Sidebar(_))) {
                    crate::find_bar::marks(dc, area, matches!(source, Some(Source::Preview)));
                }
                let Some(grip) = grip else {
                    return;
                };
                let hover = HOVER.with_borrow(|states| {
                    states
                        .get(&(window.0 as usize))
                        .map_or(0.0, |state| state.value())
                });
                let x = bounds.width / 2;
                let shade = |percent: f32| colors.muted.mix(background, percent.round() as u16);
                if hover > 0.0 && !colors.high_contrast() {
                    // The rail is a pill: its radius is half the short side.
                    chrome_paint::rounded(
                        dc,
                        &RECT {
                            left: x - bounds.scale(4),
                            right: x + bounds.scale(4),
                            top: bounds.scale(3),
                            bottom: bounds.height - bounds.scale(3),
                        },
                        4.0,
                        bounds.dpi,
                        shade(100.0 - 10.0 * hover),
                        None,
                    );
                }
                let width =
                    (bounds.scale(5) as f32 + bounds.scale(3) as f32 * hover).round() as i32;
                let color = if drag.is_some() || colors.high_contrast() {
                    colors.accent
                } else {
                    shade(30.0 - 25.0 * hover)
                };
                let outline = (GetFocus() == window && drag.is_none()).then_some(colors.accent);
                chrome_paint::rounded(
                    dc,
                    &RECT {
                        left: x - width / 2,
                        right: x - width / 2 + width,
                        top: grip.top,
                        bottom: grip.top + grip.size,
                    },
                    width as f32 / 2.0,
                    bounds.dpi,
                    color,
                    outline,
                );
            });
        }
        let _ = EndPaint(window, &paint);
    }
}

pub unsafe extern "system" fn proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let y = i32::from((lparam.0 >> 16) as i16);
        match msg {
            WM_PAINT => paint(window),
            WM_MOUSEMOVE => {
                update_pointer_hover(window, false);
                // Capture can outlive the physical press. A late pointer move
                // without MK_LBUTTON must not send the view to a stale position.
                if GetCapture() == window && wparam.0 & 1 != 0 {
                    let post = DRAG.with(|cell| {
                        let Some(mut drag) = cell.get().filter(|drag| drag.window == window) else {
                            return false;
                        };
                        drag.move_to(y);
                        let post = !drag.posted && drag.position() != drag.applied;
                        drag.posted |= post;
                        cell.set(Some(drag));
                        post
                    });
                    refresh(window);
                    crate::repaint::flush(window);
                    if post && PostMessageW(Some(window), APPLY_DRAG, WPARAM(0), LPARAM(0)).is_err()
                    {
                        apply_drag(window);
                    }
                }
            }
            APPLY_DRAG => apply_drag(window),
            WM_MOUSELEAVE => update_pointer_hover(window, true),
            WM_TIMER if wparam.0 == HOVER_TIMER => {
                let done = HOVER.with_borrow_mut(|states| {
                    let key = window.0 as usize;
                    let hover = states.get(&key).copied();
                    let done = hover.is_none_or(|hover| hover.start.elapsed() >= HOVER_TIME);
                    if done && hover.is_some_and(|hover| hover.to == 0.0) {
                        states.remove(&key);
                    }
                    done
                });
                refresh(window);
                if done {
                    let _ = KillTimer(Some(window), HOVER_TIMER);
                }
            }
            WM_LBUTTONDOWN => {
                let (Some(bounds), Some(source)) = (Geometry::of(window), source(window)) else {
                    return LRESULT(0);
                };
                let state = range(source);
                if state.max == 0 {
                    return LRESULT(0);
                }
                let grip = thumb(&state, &bounds);
                let _ = SetFocus(Some(window));
                if y >= grip.top && y < grip.top + grip.size && grip.travel > 0 {
                    DRAG.with(|cell| {
                        cell.set(Some(Drag {
                            window,
                            source,
                            inset: bounds.scale(3),
                            grab: y - grip.top,
                            maximum: state.max,
                            thumb: grip,
                            applied: state.start,
                            posted: false,
                        }))
                    });
                    SetCapture(window);
                } else {
                    let next = if y < grip.top {
                        state.start.saturating_sub(state.page)
                    } else {
                        state.start.saturating_add(state.page).min(state.max)
                    };
                    set(source, next);
                }
                refresh(window);
            }
            WM_LBUTTONUP | WM_CANCELMODE if GetCapture() == window => {
                if msg == WM_LBUTTONUP {
                    DRAG.with(|cell| {
                        if let Some(mut drag) = cell.get() {
                            drag.move_to(y);
                            cell.set(Some(drag));
                        }
                    });
                    apply_drag(window);
                }
                let _ = ReleaseCapture();
                refresh(window);
            }
            WM_CAPTURECHANGED | WM_NCDESTROY => {
                DRAG.with(|cell| {
                    if cell.get().is_some_and(|drag| drag.window == window) {
                        cell.set(None);
                    }
                });
                if msg == WM_NCDESTROY {
                    if SIDEBAR_RANGE
                        .get()
                        .is_some_and(|(rail, _, _)| rail == window)
                    {
                        SIDEBAR_RANGE.set(None);
                    }
                    let _ = KillTimer(Some(window), HOVER_TIMER);
                    HOVER.with_borrow_mut(|states| {
                        states.remove(&(window.0 as usize));
                    });
                    return DefWindowProcW(window, msg, wparam, lparam);
                }
                refresh(window);
            }
            WM_MOUSEWHEEL => match source(window) {
                Some(Source::Preview) => app::wheel((wparam.0 >> 16) as i16),
                Some(Source::Editor(target) | Source::Sidebar(target)) => {
                    SendMessageW(target, msg, Some(wparam), Some(lparam));
                }
                None => {}
            },
            WM_KEYDOWN if matches!(wparam.0, 0x21..=0x24 | 0x26 | 0x28) => {
                if let Some(source) = source(window) {
                    scroll_key(source, wparam.0);
                }
                refresh(window);
            }
            WM_SETFOCUS | WM_KILLFOCUS | WM_SIZE => refresh(window),
            WM_ERASEBKGND => return LRESULT(1),
            _ => return DefWindowProcW(window, msg, wparam, lparam),
        }
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{Win32::UI::Controls::SetScrollInfo, core::w};

    #[test]
    fn unchanged_tree_paint_does_not_invalidate_its_rail() {
        unsafe {
            // Offscreen native children exercise the actual window update region.
            // They never receive focus, capture, or desktop input.
            let host = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP | WS_VISIBLE,
                -30000,
                -30000,
                220,
                260,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let child = |style, id| {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    None,
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    200,
                    240,
                    Some(host),
                    Some(HMENU(id as *mut _)),
                    None,
                    None,
                )
                .unwrap()
            };
            let tree = child(WS_VSCROLL, 1);
            let rail = child(WINDOW_STYLE(0), SIDEBAR);
            let mut scroll = SCROLLINFO {
                cbSize: size_of::<SCROLLINFO>() as u32,
                fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
                nMax: 200,
                nPage: 20,
                ..Default::default()
            };
            SetScrollInfo(tree, SB_VERT, &scroll, true);
            sync_sidebar(host, Some(tree), true);
            let _ = ValidateRect(Some(rail), None);
            sync_sidebar(host, Some(tree), false);
            let redundant = GetUpdateRect(rail, None, false).as_bool();
            let _ = ValidateRect(Some(rail), None);
            scroll.nPos = 75;
            SetScrollInfo(tree, SB_VERT, &scroll, true);
            sync_sidebar(host, Some(tree), false);
            let scrolled = GetUpdateRect(rail, None, false).as_bool();
            DestroyWindow(host).unwrap();
            assert!(
                !redundant,
                "a stationary thumb was invalidated by the tree repaint"
            );
            assert!(scrolled, "scrolling must update the thumb");
        }
    }
}
