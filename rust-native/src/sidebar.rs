use crate::{
    Geometry,
    app::{self, Intent},
    appearance, chrome_paint,
    navigation::{Listing, same_recent},
    settings::SidebarMode,
    wide,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use wimd_markdown::Heading;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::*,
        UI::{
            Controls::*,
            Input::KeyboardAndMouse::{GetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::{PWSTR, w},
};

#[path = "sidebar_motion.rs"]
mod motion;
#[path = "sidebar_icons.rs"]
mod nav_icons;
#[path = "sidebar_tip.rs"]
mod tip;

pub fn dismiss_tip() {
    if let Some((tree, _, _)) = HOT_ROW.get() {
        tip::dismiss(tree);
    }
}

/// Corner radius for hovered and selected tree rows, in DIP.
const ROW_RADIUS: f32 = 4.0;

pub const WORKSPACE_TAB: usize = 150;
pub const RECENT_TAB: usize = 151;
pub const OUTLINE_TAB: usize = 152;
pub const COLLAPSED: i32 = 36;
pub const CLOSE_WIDTH: i32 = 28;
pub const SIDEBAR_TOGGLE: usize = 153;
pub const WORKSPACE_TREE: usize = 154;
pub const RECENT_TREE: usize = 155;
pub const OUTLINE_TREE: usize = 156;
pub const PANEL: usize = 157;

pub fn width(area: &Geometry, value: i32) -> i32 {
    let minimum_content = if area.width >= area.scale(900) {
        500
    } else {
        120
    };
    area.scale(value)
        .min(area.width - area.scale(minimum_content))
        .max(0)
}

thread_local! {
    static STATE: RefCell<Option<Sidebar>> = const { RefCell::new(None) };
    static DISCLOSURE: Cell<Option<HWND>>=const{Cell::new(None)};
    static HOT_ROW: Cell<Option<(HWND, HTREEITEM, Instant)>> = const { Cell::new(None) };
    /// What the sidebar last showed. Raising a window in the z-order
    /// invalidates it, so the stack is only rebuilt when this key changes;
    /// doing it on every layout made the whole sidebar repaint whenever the
    /// find bar opened or closed.
    static STACK: Cell<StackKey> = const { Cell::new(StackKey { drawn: false, mode: 0 }) };
    static RESTACK: Cell<bool> = const { Cell::new(true) };
}

/// Identity of the sidebar's stacking: whether it is on screen and which tree
/// is showing. Any change means the panel and the visible tree have to be
/// brought back above the editor panes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct StackKey {
    drawn: bool,
    mode: u8,
}
const HOVER_TIMER: usize = 0x5749;
const HOVER_DURATION: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub struct Controls {
    pub workspace_tab: HWND,
    pub recent_tab: HWND,
    pub outline_tab: HWND,
    pub toggle: HWND,
    pub workspace: HWND,
    pub recent: HWND,
    pub outline: HWND,
    pub panel: HWND,
    pub open_folder: HWND,
}

impl Controls {
    pub fn focus_order(self) -> [HWND; 8] {
        [
            self.workspace_tab,
            self.recent_tab,
            self.outline_tab,
            self.toggle,
            self.open_folder,
            self.workspace,
            self.recent,
            self.outline,
        ]
    }
}

struct WorkspaceNode {
    path: PathBuf,
    directory: bool,
    requested: bool,
}

struct Sidebar {
    controls: Controls,
    workspace_epoch: u64,
    root: Option<PathBuf>,
    workspace_nodes: HashMap<usize, WorkspaceNode>,
    pages: HashMap<usize, (HTREEITEM, std::vec::IntoIter<crate::navigation::Entry>)>,
    pending_directories: usize,
    recent: Vec<PathBuf>,
    recent_nodes: HashMap<usize, PathBuf>,
    outline: Vec<(Heading, HTREEITEM)>,
    revision: Option<u64>,
    following: Option<usize>,
    pending_reveal: bool,
    active: Option<PathBuf>,
    active_workspace: Option<HTREEITEM>,
    active_recent: Option<HTREEITEM>,
    icons: Option<nav_icons::Images>,
}

pub fn initialize(controls: Controls) {
    for tree in [controls.workspace, controls.recent, controls.outline] {
        handle(
            tree,
            TVM_SETEXTENDEDSTYLE,
            TVS_EX_DOUBLEBUFFER as usize,
            TVS_EX_DOUBLEBUFFER as isize,
        );
        handle(tree, CCM_SETVERSION, 5, 0);
        unsafe {
            let _ = SetWindowSubclass(
                tree,
                Some(row_hover),
                1,
                usize::from(tree != controls.recent),
            );
        }
    }
    unsafe {
        let _ = SetWindowSubclass(controls.panel, Some(panel_erase), 1, 0);
    }
    let mut sidebar = Sidebar {
        controls,
        workspace_epoch: 0,
        root: None,
        workspace_nodes: HashMap::new(),
        pages: HashMap::new(),
        pending_directories: 0,
        recent: Vec::new(),
        recent_nodes: HashMap::new(),
        outline: Vec::new(),
        revision: None,
        following: None,
        pending_reveal: false,
        active: None,
        active_workspace: None,
        active_recent: None,
        icons: None,
    };
    insert(controls.workspace, TVI_ROOT, "未打开工作区", false);
    insert(controls.outline, TVI_ROOT, "当前文档没有标题", false);
    sidebar.rebuild_recent();
    STATE.with_borrow_mut(|slot| *slot = Some(sidebar));
}

/// The three independent native controls keep their caret/scroll/expansion
/// state when hidden. The narrow overlay occupies the content rectangle only
/// while explicitly open and therefore leaves the split ratio untouched.
pub fn arrange(
    controls: Controls,
    area: &Geometry,
    toolbar: i32,
    footer: i32,
    mode: SidebarMode,
    drawn: bool,
    width: i32,
) -> i32 {
    let narrow = area.width < area.scale(900);
    let width = if drawn { width } else { 0 };
    let key = StackKey {
        drawn,
        mode: match mode {
            SidebarMode::Workspace => 0,
            SidebarMode::Recent => 1,
            SidebarMode::Outline => 2,
        },
    };
    let restack = STACK.with(|last| {
        let changed = last.get() != key;
        last.set(key);
        changed
    });
    RESTACK.with(|flag| flag.set(restack));
    let bar = area.scale(42);

    let put = |control, x, y, width, height, display| {
        crate::placement::place(
            control,
            RECT {
                left: x,
                top: y,
                right: x + width,
                bottom: y + height,
            },
            display,
            false,
        );
    };
    let padding = area.scale(10);
    put(
        controls.panel,
        0,
        toolbar,
        width,
        (area.height - toolbar - footer - area.scale(5)).max(0),
        drawn,
    );
    let close_width = area.scale(CLOSE_WIDTH);
    let button_width = (width - 2 * padding - close_width).max(0) / 3;
    for (index, (button, selected)) in [
        (controls.workspace_tab, mode == SidebarMode::Workspace),
        (controls.recent_tab, mode == SidebarMode::Recent),
        (controls.outline_tab, mode == SidebarMode::Outline),
    ]
    .into_iter()
    .enumerate()
    {
        put(
            button,
            index as i32 * button_width + padding,
            toolbar + area.scale(5),
            (button_width - area.scale(3)).max(0),
            area.scale(29),
            drawn,
        );
        crate::appearance::set_tab(button, selected);
    }
    let folder_height = area.scale(38);
    put(
        controls.open_folder,
        padding,
        toolbar + bar - area.scale(4),
        (width - 2 * padding).max(0),
        area.scale(31),
        drawn && mode == SidebarMode::Workspace,
    );
    for (tree, selected) in [
        (controls.workspace, mode == SidebarMode::Workspace),
        (controls.recent, mode == SidebarMode::Recent),
        (controls.outline, mode == SidebarMode::Outline),
    ] {
        let top = toolbar
            + bar
            + if tree == controls.workspace {
                folder_height
            } else {
                0
            };
        put(
            tree,
            padding,
            top,
            (width - 2 * padding).max(0),
            (area.height - top - footer - area.scale(10)).max(0),
            drawn && selected,
        );
    }
    // `SetWindowTextW` repaints the button, so only write a different label.
    let label = if drawn {
        w!("隐藏侧栏")
    } else {
        w!("展开侧栏")
    };
    unsafe {
        let mut current = [0_u16; 32];
        let length = GetWindowTextW(controls.toggle, &mut current).max(0) as usize;
        if current[..length] != label.as_wide()[..label.len()] {
            let _ = SetWindowTextW(controls.toggle, label);
        }
    }
    put(
        controls.toggle,
        if drawn {
            width - padding - close_width
        } else {
            area.scale(3)
        },
        toolbar + area.scale(if drawn { 5 } else { 4 }),
        if drawn { close_width } else { area.scale(30) },
        area.scale(if drawn { 29 } else { 34 }),
        true,
    );
    if drawn && !narrow {
        width + area.scale(4)
    } else {
        0
    }
}

/// The panel is an owner-draw static, so `WM_CTLCOLORSTATIC` hands it the
/// chrome brush and it erases to chrome before `paint_panel` fills the same
/// rectangle with the navigation colour. That one wrong-coloured frame is the
/// whole sidebar flashing, so the erase is suppressed: the draw covers every
/// pixel anyway.
unsafe extern "system" fn panel_erase(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if message == WM_ERASEBKGND {
            return LRESULT(1);
        }
        if message == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(window, Some(panel_erase), 1);
        }
        DefSubclassProc(window, message, wparam, lparam)
    }
}

/// Reports whether the last [`arrange`] changed which sidebar windows are on
/// screen. Only then does the caller have to rebuild the z-order; raising the
/// same windows again would invalidate them for nothing.
pub fn restack() -> bool {
    RESTACK.with(Cell::get)
}

pub fn raise_panel(controls: Controls) {
    // No `IsWindowVisible` filter: it reports false for every child while the
    // host itself is still hidden, which is exactly when the first layout runs.
    // Filtering there made the whole raise a no-op, and because the stacking key
    // had already been recorded as handled it never ran again — leaving the
    // background panel above the trees, hiding every row while it stayed
    // clickable. Raising hidden siblings is harmless: their relative order is
    // what matters once they are shown.
    for control in std::iter::once(controls.panel).chain(controls.focus_order()) {
        unsafe {
            let _ = SetWindowPos(
                control,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
}

pub unsafe fn custom_draw(pointer: *mut NMHDR) -> u32 {
    let palette = appearance::current();
    if palette.high_contrast()
        || !matches!(
            unsafe { (*pointer).idFrom },
            WORKSPACE_TREE | RECENT_TREE | OUTLINE_TREE
        )
    {
        return CDRF_DODEFAULT;
    }
    let item = unsafe { &mut *pointer.cast::<NMTVCUSTOMDRAW>() };
    match item.nmcd.dwDrawStage {
        // TreeView can issue an item-only paint after selection or scrolling.
        // Clearing the client here would erase rows it will not call us for.
        CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW,
        CDDS_ITEMPREPAINT => {
            let tree = item.nmcd.hdr.hwndFrom;
            // TVM_SETITEM can synchronously request custom paint while rebuilding
            // a hidden recent tree. Its clipped DC cannot blend the icon or
            // active marker. ShowWindow will paint the current model in full.
            // TreeView can draw its caret directly to a window DC while
            // restoring redraw. That exposes the background before the label.
            // The buffered paint below the disclosure transaction owns all rows.
            if DISCLOSURE.get() == Some(tree) || !unsafe { IsWindowVisible(tree).as_bool() } {
                return CDRF_SKIPDEFAULT;
            }
            let row = HTREEITEM(item.nmcd.dwItemSpec as isize);
            let selected = item.nmcd.uItemState.0 & CDIS_SELECTED.0 != 0;
            let hover = HOT_ROW
                .with(Cell::get)
                .filter(|&(hwnd, item, _)| hwnd == tree && item == row);
            let strength = hover.map_or(0, |(_, _, since)| {
                (since.elapsed().as_millis().min(HOVER_DURATION.as_millis()) * 9
                    / HOVER_DURATION.as_millis()) as u16
            });
            if paint_row(tree, row, item.nmcd.hdc, palette, selected, strength) {
                CDRF_SKIPDEFAULT
            } else {
                CDRF_DODEFAULT
            }
        }
        _ => CDRF_DODEFAULT,
    }
}

fn paint_row(
    tree: HWND,
    row: HTREEITEM,
    dc: HDC,
    palette: appearance::Palette,
    selected: bool,
    strength: u16,
) -> bool {
    let mut label = [0u16; 1024];
    let mut item = TVITEMW {
        mask: TVIF_HANDLE | TVIF_TEXT | TVIF_STATE | TVIF_IMAGE | TVIF_CHILDREN,
        hItem: row,
        stateMask: TREE_VIEW_ITEM_STATE_FLAGS(TVIS_BOLD.0 | TVIS_EXPANDED.0),
        pszText: PWSTR(label.as_mut_ptr()),
        cchTextMax: label.len() as i32,
        ..Default::default()
    };
    if handle(
        tree,
        TVM_GETITEMW,
        0,
        std::ptr::from_mut(&mut item) as isize,
    ) == 0
    {
        return false;
    }
    let Some(mut rect) = item_bounds(tree, row) else {
        return false;
    };
    let Some(area) = Geometry::of(tree) else {
        return false;
    };
    let bounds = RECT {
        left: area.scale(2),
        top: rect.top + area.scale(2),
        right: row_width(tree, &area) - area.scale(3),
        bottom: rect.bottom - area.scale(2),
    };
    let background = palette.navigation().mix(
        palette.accent,
        if selected {
            17 + strength / 2
        } else {
            strength
        },
    );
    let outline = (selected && unsafe { GetFocus() } == tree).then_some(palette.accent);
    unsafe {
        let saved = SaveDC(dc);
        if saved == 0 {
            return false;
        }
        appearance::fill(
            dc,
            &RECT {
                left: 0,
                top: rect.top,
                right: area.width,
                bottom: rect.bottom,
            },
            palette.navigation(),
        );
        if selected || strength > 0 {
            chrome_paint::rounded(dc, &bounds, ROW_RADIUS, area.dpi, background, outline);
        }
        let _ = IntersectClipRect(dc, bounds.left, bounds.top, bounds.right, bounds.bottom);
        SetBkMode(dc, TRANSPARENT);
        // All three trees use TVIS_BOLD for the active file or chapter.
        // Keep glyph widths stable when the active row changes.
        let current = item.state.0 & TVIS_BOLD.0 != 0;
        let ink = if current {
            palette.ink.mix(palette.accent, 80)
        } else {
            palette.ink
        };
        SetTextColor(dc, ink.rgb());
        if current {
            let marker = RECT {
                left: bounds.left + area.scale(2),
                right: bounds.left + area.scale(4),
                top: bounds.top + area.scale(6),
                bottom: bounds.bottom - area.scale(6),
            };
            chrome_paint::rounded(dc, &marker, 1.0, area.dpi, palette.accent, None);
        }
        let font = crate::chrome::font(tree);
        SelectObject(dc, font);
        let images = HIMAGELIST(handle(tree, TVM_GETIMAGELIST, TVSIL_NORMAL as usize, 0));
        let mut icon_left = rect.left;
        if item.iImage >= 0 && !images.is_invalid() {
            let mut width = 0;
            let mut height = 0;
            if ImageList_GetIconSize(images, Some(&mut width), Some(&mut height)).as_bool() {
                icon_left -= width + area.scale(2);
                // The list keeps the slot geometry and the native high-contrast
                // path; the row itself composites the icon so the edges stay
                // anti-aliased at the current DPI.
                if let Some(asset) = nav_icons::asset(item.iImage) {
                    let slot = RECT {
                        left: icon_left,
                        top: (rect.top + rect.bottom - height) / 2,
                        right: icon_left + width,
                        bottom: (rect.top + rect.bottom - height) / 2 + height,
                    };
                    chrome_paint::icon(dc, &slot, asset, nav_icons::tint(item.iImage, palette));
                }
            }
        }
        if item.cChildren.0 != 0 {
            // Keep both directions clear of the active marker and inside the
            // native expand button slot reserved by TVM_SETINDENT.
            let x = icon_left - area.scale(9);
            let y = (rect.top + rect.bottom) / 2;
            let half = area.scale(8);
            let slot = RECT {
                left: x - half,
                right: x + half,
                top: y - half,
                bottom: y + half,
            };
            let icon = motion::icon(tree, row, item.state.0 & TVIS_EXPANDED.0 != 0);
            chrome_paint::icon(dc, &slot, icon, if current { ink } else { palette.muted });
        }
        rect.right = bounds.right - area.scale(7);
        rect.left = rect.left.max(bounds.left + area.scale(3));
        let len = label
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(label.len());
        if rect.left < rect.right {
            DrawTextW(
                dc,
                &mut label[..len],
                &mut rect,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }
        let _ = RestoreDC(dc, saved);
    }
    true
}

fn item_bounds(tree: HWND, row: HTREEITEM) -> Option<RECT> {
    if id(row) == 0 {
        return None;
    }
    let mut bounds = RECT::default();
    unsafe {
        std::ptr::addr_of_mut!(bounds)
            .cast::<HTREEITEM>()
            .write_unaligned(row);
    }
    (handle(
        tree,
        TVM_GETITEMRECT,
        1,
        std::ptr::from_mut(&mut bounds) as isize,
    ) != 0)
        .then_some(bounds)
}

fn repaint_row(tree: HWND, row: HTREEITEM) {
    let Some(bounds) = item_bounds(tree, row) else {
        return;
    };
    let mut area = RECT::default();
    unsafe {
        if GetClientRect(tree, &mut area).is_ok() {
            area.top = area.top.max(bounds.top);
            area.bottom = area.bottom.min(bounds.bottom);
            if area.top < area.bottom {
                crate::repaint::row(tree, &area);
            }
        }
    }
}

// Native TreeView adds and removes its non-client scrollbar immediately.
// Keep row text and selection geometry independent of that style change.
fn row_width(tree: HWND, area: &Geometry) -> i32 {
    unsafe {
        let mut r = RECT::default();
        if matches!(GetDlgCtrlID(tree) as usize, OUTLINE_TREE | WORKSPACE_TREE)
            && GetWindowRect(tree, &mut r).is_ok()
        {
            let gutter =
                windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXVSCROLL, area.dpi as u32);
            return area.width.min(r.right - r.left - gutter);
        }
    }
    area.width
}
fn sync_tree_rail(tree: HWND) {
    if unsafe { IsWindowVisible(tree) }.as_bool()
        && let Ok(host) = unsafe { GetParent(tree) }
    {
        crate::scrollbar::sync_sidebar(host, Some(tree), false);
    }
}

unsafe extern "system" fn row_hover(
    tree: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    expandable: usize,
) -> LRESULT {
    unsafe {
        if expandable != 0 {
            match msg {
                WM_TIMER if wparam.0 == motion::TIMER => {
                    motion::tick(tree);
                    return LRESULT(0);
                }
                WM_MOUSEWHEEL | WM_VSCROLL | WM_NCDESTROY | TVM_DELETEITEM | WM_SETREDRAW
                | WM_SHOWWINDOW | WM_THEMECHANGED => motion::stop(tree),
                _ => {}
            }
        }
        // Expanding a branch can add/remove the native scrollbar. TreeView
        // then erases even unchanged rows before NM_CUSTOMDRAW, despite
        // TVS_EX_DOUBLEBUFFER. Keep the erase and all row paints off screen.
        if matches!(msg, WM_ERASEBKGND | WM_PAINT)
            && (expandable != 0 || crate::sidebar_dragging())
            && !appearance::current().high_contrast()
        {
            if msg == WM_ERASEBKGND {
                return LRESULT(1);
            }
            let mut client = RECT::default();
            if GetClientRect(tree, &mut client).is_ok() {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(tree, &mut ps);
                if ps.rcPaint.right > ps.rcPaint.left && ps.rcPaint.bottom > ps.rcPaint.top {
                    chrome_paint::buffered(
                        dc,
                        &client,
                        appearance::current().navigation(),
                        |buffer| {
                            DefSubclassProc(
                                tree,
                                WM_PRINTCLIENT,
                                WPARAM(buffer.0 as usize),
                                LPARAM(PRF_CLIENT as isize),
                            );
                        },
                    );
                }
                let _ = EndPaint(tree, &ps);
                // The buffered path bypasses the normal WM_PAINT tail.
                sync_tree_rail(tree);
                return LRESULT(0);
            }
        }
        if matches!(
            msg,
            WM_MOUSELEAVE
                | WM_NCDESTROY
                | WM_MOUSEWHEEL
                | WM_VSCROLL
                | WM_KEYDOWN
                | WM_LBUTTONDOWN
                | WM_RBUTTONDOWN
                | WM_SHOWWINDOW
                | WM_WINDOWPOSCHANGING
                | WM_CANCELMODE
                | TVM_DELETEITEM
                | TVM_EXPAND
                | TVM_ENSUREVISIBLE
                | TVM_SELECTITEM
        ) {
            tip::dismiss(tree);
        }
        if msg == WM_TIMER && wparam.0 == tip::TIMER {
            tip::show(tree);
            return LRESULT(0);
        }
        match msg {
            // Handle the release at its own client coordinates. Native NM_RCLICK
            // depends on GetMessagePos and can lose empty-space clicks entirely.
            WM_RBUTTONDOWN => return LRESULT(0),
            WM_RBUTTONUP => {
                let mut point = POINT {
                    x: lparam.0 as i16 as i32,
                    y: (lparam.0 >> 16) as i16 as i32,
                };
                let row = pointer_hit(tree, point).hItem;
                if ClientToScreen(tree, &mut point).as_bool() {
                    let action = STATE.with_borrow(|s| {
                        let s = s.as_ref()?;
                        if id(row) == 0 && tree == s.controls.workspace {
                            Some(Action::Context(s.root.clone()?, s.root.clone(), true))
                        } else {
                            row_action(s, tree, row, NM_RCLICK)
                        }
                    });
                    if let Some(Action::Context(path, root, dir)) = action {
                        context(path, root, dir, point);
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let pt = POINT {
                    x: i32::from(lparam.0 as i16),
                    y: i32::from((lparam.0 >> 16) as i16),
                };
                let hit = pointer_hit(tree, pt);
                let row = (hit.hItem.0 != 0).then_some((tree, hit.hItem));
                let previous = HOT_ROW.with(Cell::get).map(|(hwnd, item, _)| (hwnd, item));
                let changed = previous != row;
                if changed {
                    HOT_ROW.with(|current| {
                        current.set(row.map(|(hwnd, item)| (hwnd, item, Instant::now())))
                    });
                    if let Some((owner, item)) = previous {
                        tip::dismiss(owner);
                        repaint_row(owner, item);
                    }
                    if let Some((owner, item)) = row {
                        repaint_row(owner, item);
                        SetTimer(Some(tree), HOVER_TIMER, 16, None);
                        SetTimer(Some(tree), tip::TIMER, 380, None);
                    }
                }
                if changed && hovered(tree) {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: tree,
                        ..Default::default()
                    };
                    let _ = TrackMouseEvent(&mut tracking);
                }
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let pt = POINT {
                    x: i32::from(lparam.0 as i16),
                    y: i32::from((lparam.0 >> 16) as i16),
                };
                let hit = pointer_hit(tree, pt);
                if (hit.flags & TVHT_ONITEMBUTTON).0 != 0 && id(hit.hItem) != 0 {
                    // Native expansion scrolls a long branch to the top. Preserve
                    // the disclosure target under the pointer for a second click.
                    let first = next(tree, TVGN_FIRSTVISIBLE, HTREEITEM::default());
                    // Do not enter TreeView's native click loop for the outline.
                    // It draws a transient focus border and can issue NM_CLICK at
                    // GetMessagePos after the target moved. Use the hit-tested row.
                    if GetDlgCtrlID(tree) == OUTLINE_TREE as i32 {
                        let expanding = !is_expanded(tree, hit.hItem);
                        // TreeView can scroll pixels directly when expanding a deep
                        // branch. Defer painting until its viewport is restored.
                        let old = DISCLOSURE.replace(Some(tree));
                        DefSubclassProc(tree, WM_SETREDRAW, WPARAM(0), LPARAM(0));
                        handle(tree, TVM_EXPAND, TVE_TOGGLE.0 as usize, hit.hItem.0);
                        if expanding
                            && id(first) != 0
                            && next(tree, TVGN_FIRSTVISIBLE, HTREEITEM::default()) != first
                        {
                            handle(tree, TVM_SELECTITEM, TVGN_FIRSTVISIBLE as usize, first.0);
                        }
                        DefSubclassProc(tree, WM_SETREDRAW, WPARAM(1), LPARAM(0));
                        DISCLOSURE.set(old);
                        motion::begin(tree, hit.hItem, expanding);
                        sync_tree_rail(tree);
                        crate::repaint::control(tree);
                        return LRESULT(0);
                    }
                    let result = DefSubclassProc(tree, msg, wparam, lparam);
                    if id(first) != 0
                        && is_expanded(tree, hit.hItem)
                        && next(tree, TVGN_FIRSTVISIBLE, HTREEITEM::default()) != first
                    {
                        handle(tree, TVM_SELECTITEM, TVGN_FIRSTVISIBLE as usize, first.0);
                        crate::repaint::control(tree);
                    }
                    return result;
                }
                // A continuation replaces its own tree item. Handle the whole row
                // here, before TreeView starts native selection on a disappearing item.
                let continuation = STATE.with_borrow(|s| {
                    s.as_ref().is_some_and(|s| {
                        tree == s.controls.workspace && s.pages.contains_key(&id(hit.hItem))
                    })
                });
                if id(hit.hItem) != 0
                    && (continuation || (hit.flags & (TVHT_ONITEMRIGHT | TVHT_ONITEMINDENT)).0 != 0)
                {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(tree));
                    handle(tree, TVM_SELECTITEM, TVGN_CARET as usize, hit.hItem.0);
                    let code = if msg == WM_LBUTTONDOWN {
                        NM_CLICK
                    } else {
                        NM_DBLCLK
                    };
                    let action = STATE
                        .with_borrow(|state| row_action(state.as_ref()?, tree, hit.hItem, code));
                    if action.is_none() && msg == WM_LBUTTONDBLCLK {
                        handle(tree, TVM_EXPAND, TVE_TOGGLE.0 as usize, hit.hItem.0);
                    }
                    perform_action(action);
                    return LRESULT(0);
                }
            }
            WM_TIMER if wparam.0 == HOVER_TIMER => {
                let active = HOT_ROW
                    .with(Cell::get)
                    .filter(|(owner, _, _)| *owner == tree);
                if let Some((_, item, _)) = active {
                    repaint_row(tree, item);
                }
                if active.is_none_or(|(_, _, started)| started.elapsed() >= HOVER_DURATION) {
                    let _ = KillTimer(Some(tree), HOVER_TIMER);
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE | WM_NCDESTROY => {
                let _ = KillTimer(Some(tree), HOVER_TIMER);
                let previous = HOT_ROW.with(|state| {
                    let previous = state.get().filter(|(window, _, _)| *window == tree);
                    if previous.is_some() {
                        state.set(None);
                    }
                    previous
                });
                if msg == WM_NCDESTROY {
                    let _ = RemoveWindowSubclass(tree, Some(row_hover), 1);
                } else if let Some((_, row, _)) = previous {
                    repaint_row(tree, row);
                }
            }
            _ => {}
        }
        let result = DefSubclassProc(tree, msg, wparam, lparam);
        if msg == WM_MOUSELEAVE && !hovered(tree) {
            STATE.with(|slot| {
                let Ok(mut slot) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(state) = slot.as_mut()
                    && tree == state.controls.outline
                    && std::mem::take(&mut state.pending_reveal)
                    && let Some(item) = state.following
                {
                    reveal_chapter(tree, HTREEITEM(item as isize));
                }
            });
        }
        if msg == WM_PAINT {
            sync_tree_rail(tree);
        }
        result
    }
}

pub fn paint_panel(item: &DRAWITEMSTRUCT) {
    let palette = appearance::current();
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(item.hwndItem) }.max(96) as i32;
    chrome_paint::buffered(item.hDC, &item.rcItem, palette.surround(), |dc| {
        let edge = 5 * dpi / 96;
        chrome_paint::frame(
            dc,
            RECT {
                left: edge,
                right: item.rcItem.right - edge,
                ..item.rcItem
            },
            dpi,
            palette.navigation(),
            palette.border.mix(palette.quiet_border(), 50),
        );
    });
}

pub fn update_icons(dpi: i32, palette: appearance::Palette) {
    STATE.with_borrow_mut(|slot| {
        let Some(sidebar) = slot.as_mut() else { return };
        if sidebar
            .icons
            .as_ref()
            .is_some_and(|icons| icons.dpi == dpi && icons.palette == palette)
        {
            return;
        }
        let Some(icons) = nav_icons::Images::new(sidebar.controls.workspace, dpi, palette) else {
            return;
        };
        for tree in [sidebar.controls.workspace, sidebar.controls.recent] {
            handle(
                tree,
                TVM_SETIMAGELIST,
                TVSIL_NORMAL as usize,
                icons.handle.0,
            );
        }
        sidebar.icons = Some(icons);
    });
}

pub fn clear_icons() {
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            for tree in [state.controls.workspace, state.controls.recent] {
                handle(tree, TVM_SETIMAGELIST, TVSIL_NORMAL as usize, 0);
            }
            state.icons = None;
        }
    });
}

pub fn current_root() -> Option<PathBuf> {
    STATE.with_borrow(|s| s.as_ref()?.root.clone())
}

pub fn start_workspace(path: PathBuf) {
    let epoch = STATE.with_borrow_mut(|slot| {
        let state = slot.as_mut()?;
        state.workspace_epoch += 1;
        state.pending_directories = 0;
        state.root = None;
        state.active_workspace = None;
        state.pages.clear();
        state.workspace_nodes.clear();
        clear(state.controls.workspace);
        insert(state.controls.workspace, TVI_ROOT, "正在读取工作区…", false);
        Some(state.workspace_epoch)
    });
    if let Some(epoch) = epoch {
        app::set_sidebar_mode(SidebarMode::Workspace);
        app::scan_workspace(path, epoch, None);
    }
}

pub fn finish_root(epoch: u64, listing: Result<Listing, crate::document::Failure>) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return };
        if state.workspace_epoch != epoch {
            return;
        }
        let tree = state.controls.workspace;
        clear(tree);
        match listing {
            Ok(value) => {
                let label = value
                    .directory
                    .file_name()
                    .unwrap_or(value.directory.as_os_str())
                    .to_string_lossy();
                let root = insert_icon(tree, TVI_ROOT, &label, true, nav_icons::FOLDER);
                state.root = Some(value.directory.clone());
                state.workspace_nodes.insert(
                    id(root),
                    WorkspaceNode {
                        path: value.directory.clone(),
                        directory: true,
                        requested: true,
                    },
                );
                state.add_children(root, value);
            }
            Err(_) => {
                insert(tree, TVI_ROOT, "无法读取工作区。可重新打开文件夹。", false);
            }
        }
    });
}

pub fn finish_node(item: usize, epoch: u64, listing: Result<Listing, crate::document::Failure>) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return };
        if state.workspace_epoch != epoch || !state.workspace_nodes.contains_key(&item) {
            return;
        }
        state.pending_directories = state.pending_directories.saturating_sub(1);
        let parent = HTREEITEM(item as isize);
        match listing {
            Ok(value) => state.add_children(parent, value),
            Err(_) => {
                if let Some(node) = state.workspace_nodes.get_mut(&item) {
                    node.requested = false;
                }
                app::status("无法读取这个文件夹，可收起后重试。");
            }
        }
    });
}

impl Sidebar {
    fn add_children(&mut self, parent: HTREEITEM, listing: Listing) {
        if !listing.entries.is_empty() {
            motion::begin(self.controls.workspace, parent, true);
        }
        self.append_page(parent, listing.entries.into_iter());
    }

    // Keep the worker's sorted snapshot. Re-enumerating a mutable directory
    // by offset would skip or duplicate files across pages.
    fn append_page(
        &mut self,
        parent: HTREEITEM,
        mut entries: std::vec::IntoIter<crate::navigation::Entry>,
    ) {
        let tree = self.controls.workspace;
        let has_children = entries.len() > 0;
        for entry in entries.by_ref().take(crate::navigation::WORKSPACE_PAGE) {
            let current = self.active.as_ref() == Some(&entry.path) && !entry.directory;
            let icon = if entry.directory {
                nav_icons::FOLDER
            } else if current {
                nav_icons::CURRENT
            } else {
                nav_icons::DOCUMENT
            };
            let item = insert_icon(tree, parent, &entry.name, entry.directory, icon);
            if id(item) != 0 {
                if current {
                    self.active_workspace = Some(item);
                    bold(tree, item, true);
                }
                self.workspace_nodes.insert(
                    id(item),
                    WorkspaceNode {
                        path: entry.path,
                        directory: entry.directory,
                        requested: false,
                    },
                );
            }
        }
        if entries.len() > 0 {
            let more = insert(tree, parent, "加载更多", false);
            if id(more) != 0 {
                self.pages.insert(id(more), (parent, entries));
            }
        }
        children_hint(tree, parent, has_children);
        if has_children {
            handle(tree, TVM_EXPAND, TVE_EXPAND.0 as usize, parent.0);
        }
    }

    fn rebuild_recent(&mut self) {
        let tree = self.controls.recent;
        let first = id(next(tree, TVGN_FIRSTVISIBLE, HTREEITEM::default()));
        let top = self.recent_nodes.get(&first).cloned();
        let caret = id(next(tree, TVGN_CARET, HTREEITEM::default()));
        let selected = self.recent_nodes.get(&caret).cloned();
        let mut restore_top = None;
        let mut restore_selection = None;
        clear(tree);
        self.recent_nodes.clear();
        self.active_recent = None;
        if self.recent.is_empty() {
            insert(tree, TVI_ROOT, "暂无最近文件", false);
        }
        for path in &self.recent {
            let file = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            let duplicate = self
                .recent
                .iter()
                .any(|other| other != path && other.file_name() == path.file_name());
            let label = match path.parent().and_then(Path::file_name) {
                Some(folder) if duplicate => {
                    format!("{file}  ·  {}", folder.to_string_lossy()).into()
                }
                _ => file,
            };
            let current = self.active.as_ref().is_some_and(|a| same_recent(a, path));
            let icon = if current {
                nav_icons::CURRENT
            } else {
                nav_icons::DOCUMENT
            };
            let item = insert_icon(tree, TVI_ROOT, &label, false, icon);
            if current && id(item) != 0 {
                self.active_recent = Some(item);
                bold(tree, item, true);
            }
            self.recent_nodes.insert(id(item), path.clone());
            if top.as_ref().is_some_and(|p| same_recent(p, path)) {
                restore_top = Some(item);
            }
            if selected.as_ref().is_some_and(|p| same_recent(p, path)) {
                restore_selection = Some(item);
            }
        }
        // TreeView clamps the scroll position to rows already inserted.
        if let Some(item) = restore_selection.or(self.active_recent) {
            handle(tree, TVM_SELECTITEM, TVGN_CARET as usize, item.0);
        }
        if let Some(item) = restore_top {
            handle(tree, TVM_SELECTITEM, TVGN_FIRSTVISIBLE as usize, item.0);
        }
    }
}

pub fn recent_received(paths: Vec<PathBuf>) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return };
        // Preserve the current visual order, but disk membership wins.
        // Union would resurrect entries removed from another window.
        let mut result = state.recent.clone();
        result.retain(|old| paths.iter().any(|p| same_recent(p, old)));
        for path in paths {
            if !result.iter().any(|item| same_recent(item, &path)) {
                result.push(path);
            }
        }
        result.truncate(40);
        if state.recent != result {
            state.recent = result;
            state.rebuild_recent();
        }
    });
}

pub fn record_open(path: &Path) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return };
        if !state.recent.iter().any(|item| same_recent(item, path)) {
            state.recent.insert(0, path.to_owned());
            state.recent.truncate(40);
            state.rebuild_recent();
        }
    });
}

// TreeView moves its caret before the asynchronous open can fail.
// Restore the caret only on a failed open, preserving keyboard navigation.
pub fn restore_recent_selection() {
    let target = STATE.with_borrow(|slot| {
        let s = slot.as_ref()?;
        Some((s.controls.recent, s.active_recent.unwrap_or_default()))
    });
    if let Some((tree, row)) = target
        && handle(tree, TVM_GETNEXTITEM, TVGN_CARET as usize, 0) != row.0
    {
        handle(tree, TVM_SELECTITEM, TVGN_CARET as usize, row.0);
    }
}

pub fn active_document(path: Option<&Path>) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return };
        if state.active.as_deref() == path {
            return;
        }
        let workspace = path.and_then(|path| {
            state.workspace_nodes.iter().find_map(|(&item, node)| {
                (!node.directory && node.path == path).then_some(HTREEITEM(item as isize))
            })
        });
        let recent = path.and_then(|path| {
            state.recent_nodes.iter().find_map(|(&item, file)| {
                same_recent(file, path).then_some(HTREEITEM(item as isize))
            })
        });
        for (tree, previous, current) in [
            (state.controls.workspace, state.active_workspace, workspace),
            (state.controls.recent, state.active_recent, recent),
        ] {
            if let Some(item) = previous {
                set_file_active(tree, item, false);
            }
            if let Some(item) = current {
                set_file_active(tree, item, true);
            }
        }
        state.active_workspace = workspace;
        state.active_recent = recent;
        state.active = path.map(Path::to_owned);
    });
}

pub fn reset_document() {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return };
        clear(state.controls.outline);
        insert(
            state.controls.outline,
            TVI_ROOT,
            "正在生成当前文档的目录…",
            false,
        );
        state.outline.clear();
        state.revision = None;
        state.following = None;
        state.pending_reveal = false;
    });
}

fn same_heading(old: &Heading, new: &Heading) -> bool {
    old.anchor == new.anchor && old.depth == new.depth && old.title == new.title
}

fn heading_label(heading: &Heading) -> &str {
    if heading.title.trim().is_empty() {
        "无标题文本"
    } else {
        &heading.title
    }
}

// Retyping a single title used to tear down the entire TreeView (seconds
// for thousands of siblings). Never reuse a handle if depth, line identity
// or any other anchor changed, e.g. renumbered duplicate heading slugs.
fn single_rename(rows: &[(Heading, HTREEITEM)], headings: &[Heading]) -> Option<usize> {
    if rows.len() != headings.len() {
        return None;
    }
    let mut renamed = None;
    for (i, ((old, _), new)) in rows.iter().zip(headings).enumerate() {
        if old.depth != new.depth || old.source.start_line != new.source.start_line {
            return None;
        }
        if !same_heading(old, new) {
            if renamed.is_some() || old.title == new.title {
                return None;
            }
            renamed = Some(i);
        }
    }
    renamed
}

fn rename_heading(tree: HWND, rows: &mut [(Heading, HTREEITEM)], headings: &[Heading]) -> bool {
    let Some(i) = single_rename(rows, headings) else {
        return false;
    };
    let mut text = wide(heading_label(&headings[i]).as_ref());
    let item = TVITEMW {
        hItem: rows[i].1,
        mask: TVIF_TEXT,
        pszText: PWSTR(text.as_mut_ptr()),
        ..Default::default()
    };
    if handle(tree, TVM_SETITEMW, 0, std::ptr::from_ref(&item) as isize) == 0 {
        return false;
    }
    // Commit only after the native control accepted the change. All following
    // UTF-8 byte offsets may shift even though source line numbers are stable.
    rows[i].0.clone_from(&headings[i]);
    for ((old, _), new) in rows.iter_mut().zip(headings) {
        old.source.clone_from(&new.source);
    }
    repaint_row(tree, rows[i].1);
    true
}

#[derive(Debug, PartialEq, Eq)]
enum OutlineChange {
    SameLines,
    MovedLines,
    Rebuild,
}

fn refresh_outline_sources(
    rows: &mut [(Heading, HTREEITEM)],
    headings: &[Heading],
) -> OutlineChange {
    // Body edits shift later byte offsets without changing the tree. Rebuilding
    // it exposes incomplete rows and discards selection and hover state.
    if rows.len() != headings.len()
        || !rows
            .iter()
            .zip(headings)
            .all(|((old, _), new)| same_heading(old, new))
    {
        return OutlineChange::Rebuild;
    }
    // Validate the entire sequence first: the rebuild path needs the old
    // positions to distinguish duplicate headings if any row changed.
    let mut change = OutlineChange::SameLines;
    for ((old, _), new) in rows.iter_mut().zip(headings) {
        if old.source.start_line != new.source.start_line {
            change = OutlineChange::MovedLines;
        }
        old.source.clone_from(&new.source);
    }
    change
}

/// Returns whether chapter tracking needs a fresh source-line lookup.
pub fn update_outline(revision: u64, headings: &[Heading]) -> bool {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else {
            return false;
        };
        // After reset_document the empty model still has a loading placeholder.
        let published = state.revision.replace(revision).is_some();
        if published {
            match refresh_outline_sources(&mut state.outline, headings) {
                OutlineChange::SameLines => return false,
                OutlineChange::MovedLines => return true,
                OutlineChange::Rebuild => {
                    if rename_heading(state.controls.outline, &mut state.outline, headings) {
                        return false;
                    }
                }
            }
        }
        let tree = state.controls.outline;
        let selection = next(tree, TVGN_CARET, HTREEITEM::default());
        let top = next(tree, TVGN_FIRSTVISIBLE, HTREEITEM::default());
        let mut old_counts = HashMap::<&str, usize>::new();
        let mut new_counts = HashMap::<&str, usize>::new();
        for (heading, _) in &state.outline {
            *old_counts.entry(&heading.title).or_default() += 1;
        }
        for heading in headings {
            *new_counts.entry(&heading.title).or_default() += 1;
        }
        let reusable = |old: &Heading, new: &Heading| {
            same_heading(old, new)
                && (old_counts.get(old.title.as_str()) == Some(&1)
                    && new_counts.get(new.title.as_str()) == Some(&1)
                    || old.source.start_line == new.source.start_line)
        };
        let tracked: HashMap<_, _> = state
            .outline
            .iter()
            .map(|(heading, handle)| {
                (
                    heading.anchor.as_str(),
                    (heading, *handle, is_expanded(tree, *handle)),
                )
            })
            .collect();
        handle(tree, WM_SETREDRAW, 0, 0);
        clear(tree);
        let mut next_outline = Vec::with_capacity(headings.len());
        let mut parents = Vec::<(u8, HTREEITEM)>::new();
        let mut expand = Vec::new();
        let mut restored_selection = None;
        let mut restored_top = None;
        for (index, heading) in headings.iter().enumerate() {
            while parents
                .last()
                .is_some_and(|(depth, _)| *depth >= heading.depth)
            {
                parents.pop();
            }
            let parent = parents.last().map_or(TVI_ROOT, |(_, item)| *item);
            let has_children = headings
                .get(index + 1)
                .is_some_and(|next| next.depth > heading.depth);
            let item = insert(tree, parent, heading_label(heading), has_children);
            parents.push((heading.depth, item));
            let previous = tracked
                .get(heading.anchor.as_str())
                .filter(|(old, _, _)| reusable(old, heading));
            if has_children && previous.is_none_or(|(_, _, expanded)| *expanded) {
                expand.push(item);
            }
            if let Some((_, old_item, _)) = previous {
                if *old_item == selection {
                    restored_selection = Some(item);
                }
                if *old_item == top {
                    restored_top = Some(item);
                }
            }
            next_outline.push((heading.clone(), item));
        }
        if headings.is_empty() {
            insert(tree, TVI_ROOT, "当前文档没有标题", false);
        }
        for item in expand {
            handle(tree, TVM_EXPAND, TVE_EXPAND.0 as usize, item.0);
        }
        if let Some(item) = restored_selection {
            handle(tree, TVM_SELECTITEM, TVGN_CARET as usize, item.0);
        }
        if let Some(item) = restored_top {
            handle(tree, TVM_SELECTITEM, TVGN_FIRSTVISIBLE as usize, item.0);
        }
        state.outline = next_outline;
        state.following = None;
        state.pending_reveal = false;
        handle(tree, WM_SETREDRAW, 1, 0);
        crate::repaint::control(tree);
        true
    })
}

pub fn follow(line: usize) {
    update_follow(line, false);
}

pub fn chapter_marker() -> Option<RECT> {
    let (tree, item) = STATE.with_borrow(|slot| {
        let s = slot.as_ref()?;
        Some((s.controls.outline, HTREEITEM(s.following? as isize)))
    })?;
    let area = Geometry::of(tree)?;
    let r = item_bounds(tree, item)?;
    if r.top < 0 || r.bottom > area.height || !unsafe { IsWindowVisible(tree) }.as_bool() {
        return None;
    }
    Some(RECT {
        left: area.scale(4),
        right: area.scale(6),
        top: r.top + area.scale(8),
        bottom: r.bottom - area.scale(8),
    })
}

pub fn follow_preview(line: usize) {
    update_follow(line, true);
}

fn reveal_chapter(tree: HWND, item: HTREEITEM) {
    // Ensuring visibility alone leaves the selection and Enter key on the
    // previous chapter. Select only when scrolling is allowed: the native
    // tree can scroll as a side effect of changing its caret.
    if next(tree, TVGN_CARET, HTREEITEM::default()) != item {
        handle(tree, TVM_SELECTITEM, TVGN_CARET as usize, item.0);
    }
    handle(tree, TVM_ENSUREVISIBLE, 0, item.0);
}

fn update_follow(line: usize, preview: bool) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return };
        let tree = state.controls.outline;
        let index = state
            .outline
            .partition_point(|(heading, _)| heading.source.start_line <= line)
            .checked_sub(1);
        let mut item = index.map_or(HTREEITEM::default(), |index| state.outline[index].1);
        let mut cursor = item;
        loop {
            let parent = next(tree, TVGN_PARENT, cursor);
            if id(parent) == 0 {
                break;
            }
            if !is_expanded(tree, parent) {
                item = parent;
            }
            cursor = parent;
        }
        let next_item = (id(item) != 0).then_some(id(item));
        if state.following == next_item {
            return;
        }
        if let Some(last) = state.following {
            bold(tree, HTREEITEM(last as isize), false);
        }
        state.following = next_item;
        state.pending_reveal = false;
        if next_item.is_some() {
            bold(tree, item, true);
            // Preview wheel input can leave focus on the tree. Defer while
            // browsing with the pointer and reveal only the latest target.
            if hovered(tree) {
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: tree,
                    ..Default::default()
                };
                state.pending_reveal = unsafe { TrackMouseEvent(&mut tracking).is_ok() };
            }
            if !state.pending_reveal && (preview || unsafe { GetFocus() != tree }) {
                reveal_chapter(tree, item);
            }
        }
    });
}

enum Action {
    More(HTREEITEM),
    Expand(PathBuf, u64, usize, PathBuf),
    Open(PathBuf, Option<PathBuf>),
    Jump(u64, usize),
    Context(PathBuf, Option<PathBuf>, bool),
}

pub unsafe fn notification(raw: *mut NMHDR) {
    let header = unsafe { raw.read() };
    // Ignore programmatic rebuilds, including initial expansion of the outline.
    if header.code == TVN_ITEMEXPANDINGW
        && DISCLOSURE.get() != Some(header.hwndFrom)
        && matches!(header.idFrom, OUTLINE_TREE | WORKSPACE_TREE)
        && STATE.with(|s| s.try_borrow().is_ok())
    {
        let info = unsafe { &*raw.cast::<NMTREEVIEWW>() };
        if matches!(info.action, TVE_EXPAND | TVE_COLLAPSE) {
            motion::begin(
                header.hwndFrom,
                info.itemNew.hItem,
                info.action == TVE_EXPAND,
            );
        }
    }
    if header.code == TVN_SELCHANGEDW
        && matches!(header.idFrom, WORKSPACE_TREE | RECENT_TREE | OUTLINE_TREE)
    {
        let change = unsafe { &*raw.cast::<NMTREEVIEWW>() };
        repaint_row(header.hwndFrom, change.itemOld.hItem);
        repaint_row(header.hwndFrom, change.itemNew.hItem);
        return;
    }
    let action = STATE.with(|state| {
        // Tree-view messages can synchronously reenter the host. UI updates
        // performed while replacing model data must never become user actions.
        let mut slot = state.try_borrow_mut().ok()?;
        let state = slot.as_mut()?;
        let tree = header.hwndFrom;
        if header.code == TVN_ITEMEXPANDINGW && tree == state.controls.workspace {
            let details = unsafe { &*raw.cast::<NMTREEVIEWW>() };
            if details.action != TVE_EXPAND || state.pending_directories >= 4 {
                return None;
            }
            let item = id(details.itemNew.hItem);
            let node = state.workspace_nodes.get_mut(&item)?;
            if node.requested || !node.directory {
                return None;
            }
            node.requested = true;
            state.pending_directories += 1;
            return Some(Action::Expand(
                state.root.clone()?,
                state.workspace_epoch,
                item,
                node.path.clone(),
            ));
        }
        let by_click =
            header.code == NM_CLICK || header.code == NM_DBLCLK || header.code == NM_RCLICK;
        let item = if by_click {
            hit(tree)
        } else if header.code == NM_RETURN {
            next(tree, TVGN_CARET, HTREEITEM::default())
        } else {
            return None;
        };
        if id(item) == 0 && tree == state.controls.workspace && header.code == NM_RCLICK {
            return Some(Action::Context(
                state.root.clone()?,
                state.root.clone(),
                true,
            ));
        }
        if id(item) == 0 {
            return None;
        }
        row_action(state, tree, item, header.code)
    });
    perform_action(action);
}

fn row_action(state: &Sidebar, tree: HWND, item: HTREEITEM, code: u32) -> Option<Action> {
    if tree == state.controls.outline && code != NM_RCLICK && code != NM_DBLCLK {
        let (heading, _) = state.outline.iter().find(|(_, handle)| *handle == item)?;
        return Some(Action::Jump(state.revision?, heading.source.start_line));
    }
    if tree == state.controls.recent && code != NM_DBLCLK {
        let path = state.recent_nodes.get(&id(item))?.clone();
        return Some(if code == NM_RCLICK {
            Action::Context(path, None, false)
        } else {
            Action::Open(path, None)
        });
    }
    if tree == state.controls.workspace && state.pages.contains_key(&id(item)) {
        return matches!(code, NM_CLICK | NM_RETURN).then_some(Action::More(item));
    }
    if tree == state.controls.workspace && code != NM_CLICK {
        let item = state.workspace_nodes.get(&id(item))?;
        if item.directory && code != NM_RCLICK {
            return None;
        }
        let path = item.path.clone();
        let root = state.root.clone();
        return Some(if code == NM_RCLICK {
            Action::Context(path, root, item.directory)
        } else {
            Action::Open(path, root)
        });
    }
    None
}

fn perform_action(action: Option<Action>) {
    match action {
        Some(Action::More(item)) => STATE.with_borrow_mut(|slot| {
            let Some(s) = slot.as_mut() else { return };
            let Some((parent, page)) = s.pages.remove(&id(item)) else {
                return;
            };
            let tree = s.controls.workspace;
            let previous = next(tree, TVGN_PREVIOUS, item);
            handle(tree, TVM_DELETEITEM, 0, item.0);
            s.append_page(parent, page);
            let first = next(tree, TVGN_NEXT, previous);
            if id(first) != 0 {
                handle(tree, TVM_SELECTITEM, TVGN_CARET as usize, first.0);
            }
        }),
        Some(Action::Expand(directory, epoch, item, path)) => {
            app::scan_workspace(directory, epoch, Some((item, path)))
        }
        Some(Action::Open(path, boundary)) => app::request(Intent::Open(path, boundary)),
        Some(Action::Jump(revision, line)) => app::navigate_heading(revision, line),
        Some(Action::Context(path, boundary, dir)) => {
            context(path, boundary, dir, message_position())
        }
        None => (),
    }
}

pub fn refresh_workspace(root: PathBuf) {
    if STATE.with_borrow(|s| s.as_ref().is_some_and(|s| s.root.as_ref() == Some(&root))) {
        start_workspace(root)
    }
}
fn display(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\UNC\")
        .map(|v| format!(r"\\{v}"))
        .unwrap_or_else(|| s.trim_start_matches(r"\\?\").to_owned())
}

fn context(path: PathBuf, boundary: Option<PathBuf>, dir: bool, location: POINT) {
    use crate::{dialog::input, navigation::Change};
    use windows::core::PCWSTR;
    let Some(owner) = app::App::host() else {
        return;
    };
    let id = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let add = |id, label| {
            let _ = AppendMenuW(menu, MF_STRING, id, label);
        };
        if !dir {
            add(1, w!("打开"));
            add(2, w!("在新窗口中打开"));
        }
        add(3, w!("在资源管理器中定位"));
        add(4, w!("复制完整路径"));
        add(5, w!("复制所在目录"));
        add(6, w!("复制名称"));
        if let Some(root) = &boundary {
            add(7, w!("新建 Markdown 文件…"));
            add(8, w!("新建文件夹…"));
            if root != &path {
                add(9, w!("重命名…"));
                add(10, w!("删除…"));
            }
            add(11, w!("刷新工作区"));
        } else {
            add(12, w!("从最近记录移除"));
        }
        crate::command_menu::context(menu, owner, location)
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match id {
        1 => app::request(Intent::Open(path, boundary)),
        2 => app::new_window(Some(path), boundary),
        3 => {
            let Ok(system) = std::env::var("SystemRoot") else {
                return;
            };
            if std::process::Command::new(Path::new(&system).join("explorer.exe"))
                .arg("/select,")
                .arg(display(&path))
                .spawn()
                .is_err()
            {
                app::status("无法打开资源管理器。");
            }
        }
        4..=6 => {
            let text = match id {
                4 => display(&path),
                5 => display(path.parent().unwrap_or(&path)),
                _ => name.into_owned(),
            };
            app::status(if crate::preview_actions::copy_text(owner, &text).is_ok() {
                "已复制。"
            } else {
                "无法访问剪贴板。"
            });
        }
        12 => app::forget_recent(path),
        7..=11 => {
            let Some(root) = boundary else { return };
            if id == 11 {
                return refresh_workspace(root);
            }
            let action = match id {
                7 => input(owner, "新建 Markdown 文件", "未命名.md").map(Change::File),
                8 => input(owner, "新建文件夹", "新建文件夹").map(Change::Directory),
                9 => input(owner, "重命名", &name).map(Change::Rename),
                _ => {
                    let what = if dir {
                        "文件夹及其全部内容（包括未显示的文件）"
                    } else {
                        "文件"
                    };
                    let question = wide(
                        format!(
                            "确定永久删除以下{what}？\n\n{}\n\n此操作无法撤销。",
                            display(&path)
                        )
                        .as_ref(),
                    );
                    (unsafe {
                        MessageBoxW(
                            Some(owner),
                            PCWSTR(question.as_ptr()),
                            w!("确认删除"),
                            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                        )
                    } == IDYES)
                        .then_some(Change::Delete)
                }
            };
            if let Some(action) = action {
                if id <= 8 && !dir {
                    if let Some(parent) = path.parent() {
                        app::workspace_change(root, parent.to_owned(), true, action)
                    }
                } else {
                    app::workspace_change(root, path, dir, action)
                }
            }
        }
        _ => (),
    }
}
fn message_position() -> POINT {
    let value = unsafe { GetMessagePos() };
    POINT {
        x: i32::from(value as i16),
        y: i32::from((value >> 16) as i16),
    }
}

fn hit(tree: HWND) -> HTREEITEM {
    let mut pt = message_position();
    if !unsafe { ScreenToClient(tree, &mut pt).as_bool() } {
        return HTREEITEM::default();
    }
    let hit = pointer_hit(tree, pt);
    if (hit.flags
        & (TVHT_ONITEMLABEL
            | TVHT_ONITEMICON
            | TVHT_ONITEMSTATEICON
            | TVHT_ONITEMRIGHT
            | TVHT_ONITEMINDENT))
        .0
        != 0
    {
        hit.hItem
    } else {
        HTREEITEM::default()
    }
}

fn pointer_hit(tree: HWND, pt: POINT) -> TVHITTESTINFO {
    let mut hit = TVHITTESTINFO {
        pt,
        ..Default::default()
    };
    handle(tree, TVM_HITTEST, 0, std::ptr::from_mut(&mut hit) as isize);
    hit
}

fn native_scroll(tree: HWND) -> SCROLLINFO {
    let mut state = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL,
        ..Default::default()
    };
    unsafe {
        let _ = GetScrollInfo(tree, SB_VERT, &mut state);
    }
    state
}

pub fn scroll_state(tree: HWND) -> (usize, usize, usize) {
    let state = native_scroll(tree);
    let count = (state.nMax - state.nMin + 1).max(0) as usize;
    let page = (state.nPage as usize).max(1);
    (
        (state.nPos - state.nMin).max(0) as usize,
        count.saturating_sub(page),
        page,
    )
}

pub fn scroll_display(tree: HWND, position: usize) {
    let (start, maximum, _) = scroll_state(tree);
    let target = position.min(maximum);
    if start == target {
        return;
    }
    let state = native_scroll(tree);
    let value = target + state.nMin.max(0) as usize;
    if target == 0 || target == maximum || value <= u16::MAX as usize {
        let command = if target == 0 {
            SB_TOP.0 as usize
        } else if target == maximum {
            SB_BOTTOM.0 as usize
        } else {
            SB_THUMBPOSITION.0 as usize | (value << 16)
        };
        handle(tree, WM_VSCROLL, command, 0);
    }
    // Tree-view messages carry only 16 bits for a thumb position. Use the
    // first visible item for larger ranges or a control that ignored the message.
    let (actual, _, _) = scroll_state(tree);
    if actual != target {
        let mut row = next(tree, TVGN_FIRSTVISIBLE, HTREEITEM::default());
        let relation = if target < actual {
            TVGN_PREVIOUSVISIBLE
        } else {
            TVGN_NEXTVISIBLE
        };
        for _ in 0..target.abs_diff(actual) {
            let adjacent = next(tree, relation, row);
            if id(adjacent) == 0 {
                break;
            }
            row = adjacent;
        }
        if id(row) != 0 {
            handle(tree, TVM_SELECTITEM, TVGN_FIRSTVISIBLE as usize, row.0);
        }
    }
}

fn hovered(tree: HWND) -> bool {
    let mut rect = RECT::default();
    let mut point = POINT::default();
    unsafe {
        GetCursorPos(&mut point).is_ok()
            && GetWindowRect(tree, &mut rect).is_ok()
            && point.x >= rect.left
            && point.x < rect.right
            && point.y >= rect.top
            && point.y < rect.bottom
    }
}

fn insert(tree: HWND, parent: HTREEITEM, label: &str, has_children: bool) -> HTREEITEM {
    insert_icon(tree, parent, label, has_children, I_IMAGENONE)
}

fn insert_icon(
    tree: HWND,
    parent: HTREEITEM,
    label: &str,
    has_children: bool,
    icon: i32,
) -> HTREEITEM {
    let mut text = wide(label.as_ref());
    let input = TVINSERTSTRUCTW {
        hParent: parent,
        hInsertAfter: TVI_LAST,
        Anonymous: TVINSERTSTRUCTW_0 {
            item: TVITEMW {
                mask: TVIF_TEXT | TVIF_CHILDREN | TVIF_IMAGE | TVIF_SELECTEDIMAGE,
                pszText: PWSTR(text.as_mut_ptr()),
                cChildren: TVITEMEXW_CHILDREN(i32::from(has_children)),
                iImage: icon,
                iSelectedImage: icon,
                ..Default::default()
            },
        },
    };
    HTREEITEM(handle(
        tree,
        TVM_INSERTITEMW,
        0,
        std::ptr::from_ref(&input) as isize,
    ))
}

fn set_file_active(tree: HWND, item: HTREEITEM, active: bool) {
    let icon = if active {
        nav_icons::CURRENT
    } else {
        nav_icons::DOCUMENT
    };
    let input = TVITEMW {
        hItem: item,
        mask: TVIF_IMAGE | TVIF_SELECTEDIMAGE,
        iImage: icon,
        iSelectedImage: icon,
        ..Default::default()
    };
    handle(tree, TVM_SETITEMW, 0, std::ptr::from_ref(&input) as isize);
    bold(tree, item, active);
}

fn bold(tree: HWND, item: HTREEITEM, value: bool) {
    let input = TVITEMW {
        hItem: item,
        mask: TVIF_STATE,
        stateMask: TVIS_BOLD,
        state: if value {
            TVIS_BOLD
        } else {
            TREE_VIEW_ITEM_STATE_FLAGS(0)
        },
        ..Default::default()
    };
    handle(tree, TVM_SETITEMW, 0, std::ptr::from_ref(&input) as isize);
}

fn children_hint(tree: HWND, item: HTREEITEM, has_children: bool) {
    let input = TVITEMW {
        hItem: item,
        mask: TVIF_CHILDREN,
        cChildren: TVITEMEXW_CHILDREN(i32::from(has_children)),
        ..Default::default()
    };
    handle(tree, TVM_SETITEMW, 0, std::ptr::from_ref(&input) as isize);
}

fn id(item: HTREEITEM) -> usize {
    item.0 as usize
}

fn clear(tree: HWND) {
    HOT_ROW.with(|hot| {
        if hot.get().is_some_and(|(owner, _, _)| owner == tree) {
            hot.set(None);
            unsafe {
                let _ = KillTimer(Some(tree), HOVER_TIMER);
            }
        }
    });
    handle(tree, TVM_DELETEITEM, 0, TVI_ROOT.0);
}

fn is_expanded(tree: HWND, item: HTREEITEM) -> bool {
    handle(tree, TVM_GETITEMSTATE, id(item), TVIS_EXPANDED.0 as isize) & TVIS_EXPANDED.0 as isize
        != 0
}

fn next(tree: HWND, relation: u32, item: HTREEITEM) -> HTREEITEM {
    HTREEITEM(handle(tree, TVM_GETNEXTITEM, relation as usize, item.0))
}

fn handle(tree: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    unsafe { SendMessageW(tree, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wimd_markdown::SourceSpan;

    fn heading(line: usize) -> Heading {
        Heading {
            title: "目录".into(),
            depth: 2,
            anchor: "目录".into(),
            source: SourceSpan {
                bytes: line * 10..line * 10 + 9,
                start_line: line,
                end_line: line,
            },
        }
    }

    #[test]
    fn body_edits_keep_tree_handles_and_refresh_jump_targets() {
        let mut rows = [(heading(3), HTREEITEM(7))];
        let mut shifted = heading(3);
        shifted.source.bytes = 34..43;
        assert_eq!(
            refresh_outline_sources(&mut rows, std::slice::from_ref(&shifted)),
            OutlineChange::SameLines
        );
        assert_eq!(rows[0], (shifted, HTREEITEM(7)));
        assert_eq!(
            refresh_outline_sources(&mut rows, &[heading(4)]),
            OutlineChange::MovedLines
        );
        assert_eq!(rows[0], (heading(4), HTREEITEM(7)));
        assert_eq!(
            refresh_outline_sources(&mut [], &[]),
            OutlineChange::SameLines
        );
    }

    #[test]
    fn single_title_reuses_only_an_unchanged_outline_structure() {
        let rows = [(heading(1), HTREEITEM(5)), (heading(3), HTREEITEM(9))];
        let new = Heading {
            title: "改名🙂".into(),
            anchor: "改名".into(),
            ..heading(1)
        };
        assert_eq!(single_rename(&rows, &[new.clone(), heading(3)]), Some(0));
        assert_eq!(single_rename(&rows, std::slice::from_ref(&new)), None);
        for other in [
            heading(4),
            Heading {
                depth: 3,
                ..heading(3)
            },
            Heading {
                title: "第二处".into(),
                ..heading(3)
            },
            Heading {
                anchor: "目录-2".into(),
                ..heading(3)
            },
        ] {
            assert_eq!(single_rename(&rows, &[new.clone(), other]), None);
        }
        assert_eq!(
            heading_label(&Heading {
                title: "   ".into(),
                ..new
            }),
            "无标题文本"
        );
    }

    #[test]
    fn structural_changes_leave_old_positions_intact_for_rebuild() {
        let mut rows = [(heading(1), HTREEITEM(1)), (heading(3), HTREEITEM(2))];
        assert_eq!(
            refresh_outline_sources(&mut rows, &[heading(2)]),
            OutlineChange::Rebuild
        );
        for changed in [
            Heading {
                depth: 3,
                ..heading(4)
            },
            Heading {
                title: "正文".into(),
                ..heading(4)
            },
            Heading {
                anchor: "目录-2".into(),
                ..heading(4)
            },
        ] {
            assert_eq!(
                refresh_outline_sources(&mut rows, &[heading(2), changed]),
                OutlineChange::Rebuild
            );
            assert_eq!(rows[0].0, heading(1));
        }
    }
}
