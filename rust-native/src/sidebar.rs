use crate::{
    Geometry,
    app::{self, Intent},
    navigation::Listing,
    settings::SidebarMode,
    wide,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
};
use wimd_markdown::Heading;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Gdi::ScreenToClient,
        UI::{Controls::*, Input::KeyboardAndMouse::GetFocus, WindowsAndMessaging::*},
    },
    core::{PWSTR, w},
};

pub const WORKSPACE_TAB: usize = 150;
pub const RECENT_TAB: usize = 151;
pub const OUTLINE_TAB: usize = 152;
pub const SIDEBAR_TOGGLE: usize = 153;
pub const WORKSPACE_TREE: usize = 154;
pub const RECENT_TREE: usize = 155;
pub const OUTLINE_TREE: usize = 156;

thread_local! {
    static STATE: RefCell<Option<Sidebar>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
pub struct Controls {
    pub workspace_tab: HWND,
    pub recent_tab: HWND,
    pub outline_tab: HWND,
    pub toggle: HWND,
    pub workspace: HWND,
    pub recent: HWND,
    pub outline: HWND,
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
    pending_directories: usize,
    recent: Vec<PathBuf>,
    recent_nodes: HashMap<usize, PathBuf>,
    outline: Vec<(Heading, HTREEITEM)>,
    revision: Option<u64>,
    following: Option<usize>,
}

pub fn initialize(controls: Controls) {
    for tree in [controls.workspace, controls.recent, controls.outline] {
        handle(
            tree,
            TVM_SETEXTENDEDSTYLE,
            TVS_EX_DOUBLEBUFFER as usize,
            TVS_EX_DOUBLEBUFFER as isize,
        );
    }
    let mut sidebar = Sidebar {
        controls,
        workspace_epoch: 0,
        root: None,
        workspace_nodes: HashMap::new(),
        pending_directories: 0,
        recent: Vec::new(),
        recent_nodes: HashMap::new(),
        outline: Vec::new(),
        revision: None,
        following: None,
    };
    insert(
        controls.workspace,
        TVI_ROOT,
        "从「文件」打开工作区文件夹",
        false,
    );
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
    visible: bool,
    overlay: bool,
) -> i32 {
    let canonical_width = area.scale(232);
    let narrow = area.width < area.scale(900);
    let drawn = if narrow { overlay } else { visible };
    let width = if drawn {
        canonical_width.min(area.width)
    } else {
        0
    };
    let bar = area.scale(42);
    let toggle_width = area.scale(68);
    let put = |control, x, y, width, height, display| unsafe {
        let _ = MoveWindow(control, x, y, width, height, true);
        let _ = ShowWindow(control, if display { SW_SHOWNOACTIVATE } else { SW_HIDE });
        if display && narrow && overlay {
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
    };
    let padding = area.scale(8);
    let button_width = (width - 2 * padding).max(0) / 3;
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
    for (tree, selected) in [
        (controls.workspace, mode == SidebarMode::Workspace),
        (controls.recent, mode == SidebarMode::Recent),
        (controls.outline, mode == SidebarMode::Outline),
    ] {
        put(
            tree,
            padding,
            toolbar + bar,
            (width - 2 * padding).max(0),
            (area.height - toolbar - footer - bar - area.scale(7)).max(0),
            drawn && selected,
        );
    }
    put(
        controls.toggle,
        padding,
        toolbar + area.scale(5),
        toggle_width - padding,
        area.scale(29),
        !drawn,
    );
    if drawn && !narrow {
        width + area.scale(4)
    } else {
        0
    }
}

pub fn start_workspace(path: PathBuf) {
    let epoch = STATE.with_borrow_mut(|slot| {
        let state = slot.as_mut()?;
        state.workspace_epoch += 1;
        state.pending_directories = 0;
        state.root = None;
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
                let root = insert(tree, TVI_ROOT, &label, true);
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
        let tree = self.controls.workspace;
        let has_children = !listing.entries.is_empty() || listing.limited;
        for entry in listing.entries {
            let item = insert(tree, parent, &entry.name, entry.directory);
            if id(item) != 0 {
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
        if listing.limited {
            insert(tree, parent, "目录条目较多，仅显示首批", false);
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
        clear(tree);
        self.recent_nodes.clear();
        if self.recent.is_empty() {
            insert(
                tree,
                TVI_ROOT,
                "最近打开的 Markdown 文件会显示在这里",
                false,
            );
        }
        for path in &self.recent {
            let file = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            let item = insert(tree, TVI_ROOT, &file, false);
            self.recent_nodes.insert(id(item), path.clone());
            if top.as_ref() == Some(path) {
                handle(tree, TVM_SELECTITEM, TVGN_FIRSTVISIBLE as usize, item.0);
            }
        }
    }
}

pub fn recent_received(paths: Vec<PathBuf>) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return };
        let mut result = state.recent.clone();
        for path in paths {
            if !result.contains(&path) {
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
        if !state.recent.iter().any(|item| item == path) {
            state.recent.insert(0, path.to_owned());
            state.recent.truncate(40);
            state.rebuild_recent();
        }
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
    });
}

pub fn update_outline(revision: u64, headings: &[Heading]) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return };
        state.revision = Some(revision);
        if state.outline.len() == headings.len()
            && state
                .outline
                .iter()
                .zip(headings)
                .all(|((old, _), new)| old == new)
        {
            if headings.is_empty()
                && next(state.controls.outline, TVGN_ROOT, HTREEITEM::default()).0 == 0
            {
                insert(state.controls.outline, TVI_ROOT, "当前文档没有标题", false);
            } else if headings.is_empty() {
                clear(state.controls.outline);
                insert(state.controls.outline, TVI_ROOT, "当前文档没有标题", false);
            }
            return;
        }
        let tree = state.controls.outline;
        let selection = next(tree, TVGN_CARET, HTREEITEM::default());
        let top = next(tree, TVGN_FIRSTVISIBLE, HTREEITEM::default());
        let is_same_heading = |old: &Heading, new: &Heading| {
            old.anchor == new.anchor && old.depth == new.depth && old.title == new.title
        };
        let mut old_counts = HashMap::<&str, usize>::new();
        let mut new_counts = HashMap::<&str, usize>::new();
        for (heading, _) in &state.outline {
            *old_counts.entry(&heading.title).or_default() += 1;
        }
        for heading in headings {
            *new_counts.entry(&heading.title).or_default() += 1;
        }
        let reusable = |old: &Heading, new: &Heading| {
            is_same_heading(old, new)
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
            let label = if heading.title.trim().is_empty() {
                "无标题文本"
            } else {
                heading.title.as_str()
            };
            let item = insert(tree, parent, label, has_children);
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
        handle(tree, WM_SETREDRAW, 1, 0);
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(tree), None, false);
        }
    });
}

pub fn follow(line: usize) {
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
        if next_item.is_some() {
            bold(tree, item, true);
            if unsafe { GetFocus() != tree && !hovered(tree) } {
                handle(tree, TVM_ENSUREVISIBLE, 0, item.0);
            }
        }
    });
}

enum Action {
    Expand(PathBuf, u64, usize, PathBuf),
    Open(PathBuf, Option<PathBuf>),
    Jump(u64, usize),
    Context(PathBuf, Option<PathBuf>),
}

pub fn notification(header: &NMHDR) {
    let action = STATE.with(|state| {
        // Tree-view messages can synchronously reenter the host. UI updates
        // performed while replacing model data must never become user actions.
        let mut slot = state.try_borrow_mut().ok()?;
        let state = slot.as_mut()?;
        let tree = header.hwndFrom;
        if header.code == TVN_ITEMEXPANDINGW && tree == state.controls.workspace {
            let details = unsafe { &*(std::ptr::from_ref(header).cast::<NMTREEVIEWW>()) };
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
        if id(item) == 0 {
            return None;
        }
        if tree == state.controls.outline && header.code != NM_RCLICK && header.code != NM_DBLCLK {
            let (heading, _) = state.outline.iter().find(|(_, handle)| *handle == item)?;
            return Some(Action::Jump(state.revision?, heading.source.start_line));
        }
        if tree == state.controls.recent && header.code != NM_DBLCLK {
            let path = state.recent_nodes.get(&id(item))?.clone();
            return Some(if header.code == NM_RCLICK {
                Action::Context(path, None)
            } else {
                Action::Open(path, None)
            });
        }
        if tree == state.controls.workspace && header.code != NM_CLICK {
            let item = state.workspace_nodes.get(&id(item))?;
            if item.directory {
                return None;
            }
            let path = item.path.clone();
            let root = state.root.clone();
            return Some(if header.code == NM_RCLICK {
                Action::Context(path, root)
            } else {
                Action::Open(path, root)
            });
        }
        None
    });
    match action {
        Some(Action::Expand(directory, epoch, item, path)) => {
            app::scan_workspace(directory, epoch, Some((item, path)))
        }
        Some(Action::Open(path, boundary)) => app::request(Intent::Open(path, boundary)),
        Some(Action::Jump(revision, line)) => app::navigate_heading(revision, line),
        Some(Action::Context(path, boundary)) => context(path, boundary),
        None => (),
    }
}

fn context(path: PathBuf, boundary: Option<PathBuf>) {
    let Some(owner) = app::App::host() else {
        return;
    };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("打开"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("在新窗口中打开"));
        let location = message_position();
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            location.x,
            location.y,
            None,
            owner,
            None,
        );
        let _ = DestroyMenu(menu);
        match selected.0 {
            1 => app::request(Intent::Open(path, boundary)),
            2 => app::new_window(Some(path), boundary),
            _ => (),
        }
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
    let mut hit = TVHITTESTINFO {
        pt: message_position(),
        ..Default::default()
    };
    if !unsafe { ScreenToClient(tree, &mut hit.pt).as_bool() } {
        return HTREEITEM::default();
    }
    handle(tree, TVM_HITTEST, 0, std::ptr::from_mut(&mut hit) as isize);
    if (hit.flags & (TVHT_ONITEMLABEL | TVHT_ONITEMICON | TVHT_ONITEMSTATEICON)).0 != 0 {
        hit.hItem
    } else {
        HTREEITEM::default()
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
    let mut text = wide(label.as_ref());
    let input = TVINSERTSTRUCTW {
        hParent: parent,
        hInsertAfter: TVI_LAST,
        Anonymous: TVINSERTSTRUCTW_0 {
            item: TVITEMW {
                mask: TVIF_TEXT | TVIF_CHILDREN,
                pszText: PWSTR(text.as_mut_ptr()),
                cChildren: TVITEMEXW_CHILDREN(i32::from(has_children)),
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
