//! Theme the existing command hierarchy without replacing native menu tracking,
//! mnemonic dispatch, monitor placement or the accessible menu strings.
use super::*;
use windows::Win32::UI::Controls::{
    MEASUREITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED, ODT_MENU,
};

const ROOT: usize = 1 << 16;
const DIVIDER: usize = 1 << 17;
const LAST: usize = 1 << 18;
const SUBMENU: usize = 1 << 19;
const POSITION: usize = 0xffff;

// Only decorate popups from this hierarchy. Other native menus (including
// system and context menus) share the host's WM_ENTERIDLE notifications.
pub fn popup_ready(window: HWND) {
    unsafe {
        let mut bar = MENUBARINFO {
            cbSize: size_of::<MENUBARINFO>() as u32,
            ..Default::default()
        };
        let mut item = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE,
            ..Default::default()
        };
        if GetMenuBarInfo(window, OBJID_CLIENT, 0, &mut bar).is_ok()
            && GetMenuItemInfoW(bar.hMenu, 0, true, &mut item).is_ok()
            && item.fType.contains(MFT_OWNERDRAW)
        {
            chrome::popup_border(window);
            align(window, bar.hMenu);
            let mut bounds = RECT::default();
            if GetWindowRect(window, &mut bounds).is_ok() {
                STACK.with_borrow_mut(|stack| {
                    if let Some(level) = stack.iter_mut().find(|level| level.menu == bar.hMenu) {
                        level.bounds = bounds;
                    }
                });
            }
        }
    }
}

pub fn style(menu: HMENU) -> Result<()> {
    decorate(menu, true)
}

pub fn context(menu: HMENU, owner: HWND, point: POINT) -> i32 {
    unsafe {
        let _ = SetMenuInfo(
            menu,
            &MENUINFO {
                cbSize: size_of::<MENUINFO>() as u32,
                fMask: MIM_BACKGROUND,
                hbrBack: appearance::brush(false),
                ..Default::default()
            },
        );
        let selected = if decorate(menu, false).is_ok() {
            TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                owner,
                None,
            )
            .0
        } else {
            0
        };
        let _ = DestroyMenu(menu);
        selected
    }
}

fn decorate(menu: HMENU, top: bool) -> Result<()> {
    fn visit(menu: HMENU, root: bool) -> Result<()> {
        unsafe {
            // Keep MIIM_STRING intact for screen readers and keyboard mnemonics.
            // Store the position and row flags by value, never a borrowed label.
            let count = GetMenuItemCount(Some(menu));
            for i in 0..count {
                let child = GetSubMenu(menu, i);
                let id = GetMenuItemID(menu, i) as usize;
                if !child.0.is_null() {
                    visit(child, false)?;
                }
                // Dividers are part of the row, not extra keyboard stops.
                let divide = matches!(
                    id,
                    SAVE | EXPORT_PDF
                        | QUIT
                        | BOLD
                        | HEADING_ONE
                        | SPLIT
                        | FOCUS_NEXT
                        | sidebar::SIDEBAR_TOGGLE
                ) || (!root && !child.0.is_null());
                let mut data = i as usize;
                if !child.0.is_null() {
                    data |= SUBMENU;
                }
                if root {
                    data |= ROOT;
                }
                if divide {
                    data |= DIVIDER;
                }
                if i + 1 == count {
                    data |= LAST;
                }
                SetMenuItemInfoW(
                    menu,
                    i as u32,
                    true,
                    &MENUITEMINFOW {
                        cbSize: size_of::<MENUITEMINFOW>() as u32,
                        fMask: MIIM_FTYPE | MIIM_DATA,
                        fType: MFT_OWNERDRAW,
                        dwItemData: data,
                        ..Default::default()
                    },
                )?;
            }
        }
        Ok(())
    }
    visit(menu, top)
}

pub fn refresh(menu: HMENU) {
    let Some((formats, visible, side, exporting)) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        let s = &app.settings;
        Some((s.formats, s.sidebar_visible, s.sidebar, app.exporting_pdf()))
    }) else {
        return;
    };
    unsafe {
        let _ = SetMenuInfo(
            menu,
            &MENUINFO {
                cbSize: size_of::<MENUINFO>() as u32,
                fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS,
                hbrBack: appearance::brush(false),
                ..Default::default()
            },
        );
        let file = GetSubMenu(menu, 0);
        let policies = GetSubMenu(file, GetMenuItemCount(Some(file)) - 3);
        APP.with_borrow(|slot| {
            if let Some(a) = slot.as_ref() {
                let key = a.numbering().1;
                let local = key
                    .as_ref()
                    .and_then(|k| a.settings.file_reload.get(k))
                    .copied();
                for (id, on) in [
                    (811, !a.settings.auto_reload),
                    (812, a.settings.auto_reload),
                    (813, local.is_none()),
                    (814, local == Some(false)),
                    (815, local == Some(true)),
                ] {
                    CheckMenuItem(policies, id, if on { MF_CHECKED.0 } else { MF_UNCHECKED.0 });
                    if id >= 813 {
                        let _ = EnableMenuItem(
                            policies,
                            id,
                            if key.is_some() { MF_ENABLED } else { MF_GRAYED },
                        );
                    }
                }
            }
        });
        let view = GetSubMenu(menu, 2);
        let modes = GetSubMenu(view, GetMenuItemCount(Some(view)) - 2);
        let chosen = APP.with_borrow(|s| match s.as_ref().and_then(|a| a.settings.open_mode) {
            None => 820,
            Some(Mode::Editor) => 821,
            Some(Mode::Split) => 822,
            Some(Mode::Preview) => 823,
        });
        for id in 820..=823 {
            CheckMenuItem(
                modes,
                id,
                if id == chosen {
                    MF_CHECKED.0
                } else {
                    MF_UNCHECKED.0
                },
            );
        }
        let panes = GetSubMenu(view, GetMenuItemCount(Some(view)) - 1);
        for (parent, id, on) in [
            (
                GetSubMenu(menu, 4),
                828,
                APP.with_borrow(|s| s.as_ref().is_some_and(|a| a.settings.startup_updates)),
            ),
            (view, format_bar::TOGGLE, formats),
            (panes, sidebar::SIDEBAR_TOGGLE, visible),
            (
                panes,
                sidebar::WORKSPACE_TAB,
                side == SidebarMode::Workspace,
            ),
            (panes, sidebar::RECENT_TAB, side == SidebarMode::Recent),
            (panes, sidebar::OUTLINE_TAB, side == SidebarMode::Outline),
        ] {
            CheckMenuItem(
                parent,
                id as u32,
                if on { MF_CHECKED.0 } else { MF_UNCHECKED.0 },
            );
        }
        for (id, on) in [(EXPORT_PDF, !exporting), (CANCEL_PDF, exporting)] {
            let _ = EnableMenuItem(
                GetSubMenu(menu, 0),
                id as u32,
                if on { MF_ENABLED } else { MF_GRAYED },
            );
        }
    }
}

fn above(data: usize) -> i32 {
    if data & ROOT != 0 {
        2
    } else if data & DIVIDER != 0 {
        7
    } else if data & POSITION == 0 {
        4
    } else {
        0
    }
}
pub fn measure(host: HWND, item: &mut MEASUREITEMSTRUCT) -> bool {
    if item.CtlType != ODT_MENU {
        return false;
    }
    let dpi = unsafe { GetDpiForWindow(host) }.max(96);
    let data = item.itemData;
    item.itemWidth = if data & ROOT != 0 { 140 } else { 240 } * dpi / 96;
    item.itemHeight = (32
        + above(data) as u32
        + if data & ROOT != 0 {
            2
        } else if data & LAST != 0 {
            4
        } else {
            0
        })
        * dpi
        / 96;
    true
}

pub fn draw(host: HWND, item: &DRAWITEMSTRUCT) -> bool {
    if item.CtlType != ODT_MENU {
        return false;
    }
    let dpi = unsafe { GetDpiForWindow(host) }.max(96) as i32;
    let px = |a: i32| a * dpi / 96;
    let pal = appearance::current();
    let menu = HMENU(item.hwndItem.0);
    let data = item.itemData;
    let id = item.itemID as usize;
    let mut buf = [0u16; 128];
    let len = unsafe {
        GetMenuStringW(
            menu,
            (data & POSITION) as u32,
            Some(&mut buf),
            MF_BYPOSITION,
        )
    }
    .max(0) as usize;
    let mut parts = buf[..len].split_mut(|c| *c == 9);
    let state = item.itemState.0;
    let disabled = state & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
    let active = state & ODS_SELECTED.0 != 0;
    let color = if disabled {
        pal.muted
    } else if active {
        pal.selected_ink
    } else {
        pal.ink
    };
    let r = item.rcItem;
    chrome_paint::buffered(item.hDC, &r, pal.chrome, |dc| unsafe {
        let saved = SaveDC(dc);
        SelectObject(dc, chrome::font(host));
        SetBkMode(dc, TRANSPARENT);
        let top = r.top + px(above(data));
        if data & DIVIDER != 0 {
            appearance::fill(
                dc,
                &RECT {
                    left: r.left + px(14),
                    top: r.top + px(3),
                    right: r.right - px(14),
                    bottom: r.top + px(3) + 1,
                },
                pal.border,
            );
        }
        let mid = top + px(16);
        if active {
            chrome_paint::rounded(
                dc,
                &RECT {
                    left: r.left + px(4),
                    right: r.right - px(4),
                    top: top + px(1),
                    bottom: top + px(31),
                },
                6.,
                dpi,
                pal.selection,
                None,
            );
        }
        let mut text = RECT {
            left: r.left + px(36),
            right: r.right - px(18),
            top,
            bottom: top + px(32),
        };
        SetTextColor(dc, color.rgb());
        if let Some(name) = parts.next() {
            DrawTextW(dc, name, &mut text, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
        }
        if let Some(keys) = parts.next() {
            SetTextColor(dc, if active { color } else { pal.muted }.rgb());
            DrawTextW(
                dc,
                keys,
                &mut text,
                DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
        }
        if data & SUBMENU != 0 {
            let x = r.right - px(20);
            let arrow = RECT {
                left: x - px(8),
                right: x + px(8),
                top: mid - px(8),
                bottom: mid + px(8),
            };
            chrome_paint::icon(
                dc,
                &arrow,
                chrome_paint::Icon::ChevronRight,
                if active { color } else { pal.muted },
            );
        }
        let slot = RECT {
            left: r.left + px(12),
            right: r.left + px(28),
            top: mid - px(8),
            bottom: mid + px(8),
        };
        let ink = if active || disabled {
            color
        } else {
            pal.accent
        };
        use chrome_paint::Icon;
        if state & ODS_CHECKED.0 != 0 {
            chrome_paint::icon(dc, &slot, Icon::Check, ink);
        } else if data & ROOT != 0 {
            let icons = [
                Icon::Document,
                Icon::Edit,
                Icon::PanelLeft,
                Icon::Keyboard,
                Icon::Help,
            ];
            if let Some(&icon) = icons.get(data & POSITION) {
                chrome_paint::icon(dc, &slot, icon, ink);
            }
        } else {
            let icon = match id {
                NEW => Some(Icon::Document),
                REPLACE_TEXT => Some(Icon::Replace),
                BOLD => Some(Icon::Bold),
                ITALIC => Some(Icon::Italic),
                STRIKE => Some(Icon::Strike),
                _ => appearance::toolbar_icon(id),
            };
            if let Some(icon) = icon {
                chrome_paint::icon(dc, &slot, icon, ink);
            }
        }
        let _ = RestoreDC(dc, saved);
    });
    if data & SUBMENU != 0 {
        unsafe {
            // USER paints a second, system-colored triangle after WM_DRAWITEM.
            // Reserve only this row's trailing gutter for the buffered chevron.
            // Other rows in the same menu paint must keep their original clip.
            ExcludeClipRect(item.hDC, r.right - px(25), r.top, r.right, r.bottom);
        }
    }
    true
}

// Windows normally overlaps a cascading menu with the parent frame.
// Keep its opening direction if it fits and preserve the OS vertical fit.
// The parent item rect excludes the non-client margin on both sides.
fn popup_x(row: RECT, popup: RECT, work: RECT, inset: i32) -> i32 {
    let width = popup.right - popup.left;
    let right = row.right + inset;
    let left = row.left - inset - width;
    let choices = if popup.left > row.left {
        [right, left]
    } else {
        [left, right]
    };
    choices
        .into_iter()
        .find(|x| *x >= work.left && *x + width <= work.right)
        .unwrap_or(popup.left)
}

fn align(window: HWND, menu: HMENU) {
    let Some(root) = APP.with_borrow(|slot| slot.as_ref().map(|a| a.window.menu)) else {
        return;
    };
    unsafe {
        if menu == root {
            return;
        }
        let mut rect = RECT::default();
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetWindowRect(window, &mut rect).is_err()
            || !GetMonitorInfoW(
                MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                &mut info,
            )
            .as_bool()
        {
            return;
        }
        let view = GetSubMenu(root, 2);
        let parent = if menu == GetSubMenu(view, GetMenuItemCount(Some(view)) - 1) {
            view
        } else {
            root
        };
        let Some(index) =
            (0..GetMenuItemCount(Some(parent))).find(|&i| GetSubMenu(parent, i) == menu)
        else {
            return;
        };
        let mut row = RECT::default();
        // Direct Alt+letter menus have no visible parent to align against.
        if GetMenuItemRect(None, parent, index as u32, &mut row).is_err() || row.right <= row.left {
            return;
        }
        let dpi = GetDpiForWindow(window) as i32;
        let x = popup_x(row, rect, info.rcWork, 7 * dpi / 96);
        if x != rect.left {
            let _ = SetWindowPos(
                window,
                None,
                x,
                rect.top,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
    }
}

// TrackPopupMenu runs its own message loop. Filter only mouse motion on
// this UI thread while this particular command hierarchy is tracking.
#[derive(Default)]
struct Level {
    menu: HMENU,
    bounds: RECT,
    row: RECT,
    origin: Option<POINT>,
}
thread_local! {
    static STACK: std::cell::RefCell<Vec<Level>> = const { std::cell::RefCell::new(Vec::new()) };
    static TRACKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub struct Tracking(Option<HHOOK>);
impl Tracking {
    pub fn begin() -> Self {
        let hook = unsafe {
            SetWindowsHookExW(
                WH_MSGFILTER,
                Some(filter),
                None,
                windows::Win32::System::Threading::GetCurrentThreadId(),
            )
        }
        .ok();
        TRACKING.set(hook.is_some());
        Self(hook)
    }
}
impl Drop for Tracking {
    fn drop(&mut self) {
        TRACKING.set(false);
        STACK.with_borrow_mut(Vec::clear);
        if let Some(hook) = self.0 {
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
        }
    }
}

pub fn level(menu: HMENU, opening: bool) {
    if !TRACKING.get() {
        return;
    }
    STACK.with_borrow_mut(|stack| {
        if let Some(i) = stack.iter().position(|l| l.menu == menu) {
            stack.truncate(i);
        }
        if opening {
            stack.push(Level {
                menu,
                ..Default::default()
            });
        }
    });
}

// Compare slopes without division. Vertical travel and motion away from
// the opening edge are deliberately outside, even one pixel from the apex.
fn inside(origin: POINT, p: POINT, child: RECT) -> bool {
    if child.right <= child.left || child.bottom <= child.top {
        return false;
    }
    let edge = if origin.x < child.left {
        child.left
    } else if origin.x >= child.right {
        child.right
    } else {
        return false;
    };
    let width = i64::from(edge - origin.x);
    let dx = i64::from(p.x - origin.x);
    if dx.signum() != width.signum() || dx.abs() > width.abs() {
        return false;
    }
    let y = i64::from(p.y - origin.y) * width.abs();
    i64::from(child.top - origin.y) * dx.abs() <= y
        && y <= i64::from(child.bottom - origin.y) * dx.abs()
}

// Keep the apex fixed while approaching the near edge, even on the
// owning row. Re-anchoring every pixel shrank a valid diagonal into a
// vertical exit at the row boundary. Do not time out a slow crossing.
// Work from the deepest open menu so a third level has its own corridor.
fn protect(stack: &mut [Level], point: POINT) -> bool {
    for i in (1..stack.len()).rev() {
        let child = stack[i].bounds;
        let parent = &mut stack[i - 1];
        if unsafe { PtInRect(&child, point).as_bool() } {
            parent.origin = None;
            return false;
        }
        let on_row = unsafe { PtInRect(&parent.row, point).as_bool() };
        if parent.origin.is_some_and(|o| inside(o, point, child)) {
            return !on_row;
        }
        parent.origin = on_row.then_some(point);
        if on_row {
            return false;
        }
    }
    false
}

unsafe extern "system" fn filter(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code == MSGF_MENU as i32 && l.0 != 0 {
            let msg = &*(l.0 as *const MSG);
            if msg.message == WM_MOUSEMOVE && STACK.with_borrow_mut(|s| protect(s, msg.pt)) {
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

pub fn select(host: HWND, selection: WPARAM, source: LPARAM) {
    if !TRACKING.get() {
        return;
    }
    let flags = MENU_ITEM_FLAGS((selection.0 >> 16) as u32);
    let parent = HMENU(source.0 as _);
    if parent.0.is_null() || !flags.contains(MF_MOUSESELECT | MF_POPUP) {
        return;
    }
    let index = selection.0 as u16 as u32;
    unsafe {
        let mut row = RECT::default();
        let mut cursor = POINT::default();
        let child = GetSubMenu(parent, index as i32);
        if child.0.is_null()
            || GetMenuItemRect(None, parent, index, &mut row).is_err()
            || GetCursorPos(&mut cursor).is_err()
            || !PtInRect(&row, cursor).as_bool()
        {
            return;
        }
        let depth = STACK.with_borrow_mut(|stack| {
            let i = stack.iter().position(|l| l.menu == parent)?;
            stack[i].row = row;
            stack[i].origin = Some(cursor);
            if stack.get(i + 1).is_some_and(|l| l.menu == child) {
                return None;
            }
            Some(stack.len() - 1 - i)
        });
        if let Some(depth) = depth {
            // Unwind the old branch before entering its sibling. Sending
            // Right alone leaves USER waiting for the previous flyout timer.
            for _ in 0..depth {
                let _ = PostMessageW(Some(host), WM_KEYDOWN, WPARAM(0x25), LPARAM(1));
            }
            let _ = PostMessageW(Some(host), WM_KEYDOWN, WPARAM(0x27), LPARAM(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagonal_motion_is_protected_but_vertical_motion_switches() {
        let p = |x, y| POINT { x, y };
        for sign in [-1, 1] {
            let child = RECT {
                left: if sign == 1 { 100 } else { -300 },
                right: if sign == 1 { 300 } else { -100 },
                top: -80,
                bottom: 240,
            };
            let origin = p(0, 0);
            assert!(inside(origin, p(sign * 50, 120), child));
            assert!(inside(origin, p(sign * 50, -40), child));
            assert!(!inside(origin, p(sign * 50, 121), child));
            assert!(!inside(origin, p(sign * 50, -41), child));
            assert!(!inside(origin, p(0, 1), child));
            assert!(!inside(origin, p(-sign, 0), child));
        }
    }

    #[test]
    fn crossing_other_rows_and_the_gap_keeps_the_original_apex() {
        let p = |x, y| POINT { x, y };
        let mut stack = [
            Level {
                row: RECT {
                    left: 0,
                    right: 96,
                    top: 0,
                    bottom: 32,
                },
                ..Default::default()
            },
            Level {
                bounds: RECT {
                    left: 100,
                    right: 300,
                    top: 0,
                    bottom: 320,
                },
                ..Default::default()
            },
        ];
        assert!(!protect(&mut stack, p(20, 16)));
        assert!(protect(&mut stack, p(50, 70)));
        assert!(protect(&mut stack, p(98, 230)));
        assert!(protect(&mut stack, p(60, 80)));
        assert!(!protect(&mut stack, p(110, 155)));
        assert!(!protect(&mut stack, p(60, 80)));
    }

    #[test]
    fn small_steps_on_the_parent_row_do_not_shrink_the_triangle() {
        for direction in [-1, 1] {
            let child = if direction == 1 { 164 } else { -264 };
            let mut stack = [
                Level {
                    row: RECT {
                        left: 3,
                        right: 157,
                        top: 3,
                        bottom: 39,
                    },
                    ..Default::default()
                },
                Level {
                    bounds: RECT {
                        left: child,
                        right: child + 260,
                        top: 0,
                        bottom: 355,
                    },
                    ..Default::default()
                },
            ];
            for step in 0..=19 {
                let p = POINT {
                    x: 80 + direction * step.min(9),
                    y: 21 + step,
                };
                assert_eq!(protect(&mut stack, p), p.y >= 39);
            }
            assert!(!protect(&mut stack, POINT { x: 80, y: 41 }));
        }
    }

    #[test]
    fn cascade_fits_on_either_side_of_parent() {
        let span = |left, right| RECT {
            left,
            right,
            ..Default::default()
        };
        let work = span(-1920, 0);
        let parent = span(-417, -263);
        assert_eq!(popup_x(parent, span(-266, -6), work, 7), -684);
        assert_eq!(popup_x(parent, span(-684, -424), work, 7), -684);
        assert_eq!(
            popup_x(span(-1900, -1746), span(-1749, -1489), work, 7),
            -1739
        );
    }
}
