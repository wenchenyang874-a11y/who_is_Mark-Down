//! A dialog owns its search results. Closing it drops the receiver, stopping the scan.
use super::*;
use std::{
    cell::RefCell,
    sync::mpsc::{self, Receiver},
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};

#[derive(Clone, PartialEq, Eq)]
enum Action {
    File(PathBuf),
    Location {
        revision: u64,
        line: usize,
        heading: bool,
    },
    Command(usize),
    Prefix(&'static str),
}

#[derive(Clone)]
struct Item {
    action: Action,
    label: String,
    detail: String,
    key: String,
}

impl Item {
    fn new(action: Action, label: impl Into<String>, detail: impl Into<String>) -> Self {
        let label = label.into();
        let key = label.to_lowercase();
        Self {
            action,
            label,
            key,
            detail: detail.into(),
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum Kind {
    File,
    Heading,
    Line,
    Command,
}
const MODES: [(Kind, &str); 4] = [
    (Kind::File, ""),
    (Kind::Heading, "@"),
    (Kind::Line, ":"),
    (Kind::Command, ">"),
];

fn switch_mode(h: HWND, prefix: &str) {
    unsafe {
        let Ok(input) = GetDlgItem(Some(h), 10) else {
            return;
        };
        if editor::composing(input) {
            return;
        }
        let mut buf = [0u16; 256];
        let len = GetDlgItemTextW(h, 10, &mut buf);
        let raw = String::from_utf16_lossy(&buf[..len as usize]);
        let (_, query) = split(&raw);
        let value = if prefix == ":" && !query.bytes().all(|c| c.is_ascii_digit()) {
            prefix.to_owned()
        } else {
            format!("{prefix}{query}")
        };
        let _ = SetDlgItemTextW(h, 10, PCWSTR(wide(OsStr::new(&value)).as_ptr()));
        let _ = SetFocus(Some(input));
        let end = value.encode_utf16().count();
        SendMessageW(input, 0xb1, Some(WPARAM(end)), Some(LPARAM(end as isize))); // EM_SETSEL
    }
}

fn paint_header(item: &DRAWITEMSTRUCT) {
    let p = appearance::current();
    let dpi = unsafe { GetDpiForWindow(item.hwndItem) }.max(96) as i32;
    let r = item.rcItem;
    let px = |v| v * dpi / 96;
    chrome_paint::buffered(item.hDC, &r, p.chrome, |dc| {
        if item.CtlID == 13 {
            chrome_paint::rounded(dc, &r, 7., dpi, p.editor, Some(p.accent));
            let top = (r.top + r.bottom - px(17)) / 2;
            let icon = RECT {
                left: px(9),
                top,
                right: px(26),
                bottom: top + px(17),
            };
            chrome_paint::icon(dc, &icon, chrome_paint::Icon::Search, p.muted);
            return;
        }
        let kind = MODES[(item.CtlID - 20) as usize].0;
        let selected = DATA.with_borrow(|s| s.as_ref().is_some_and(|d| d.mode == kind));
        let focused = item.itemState.0 & windows::Win32::UI::Controls::ODS_FOCUS.0 != 0;
        if selected || focused {
            chrome_paint::rounded(
                dc,
                &r,
                6.,
                dpi,
                if selected { p.selection } else { p.chrome },
                focused.then_some(p.accent),
            );
        }
        unsafe {
            let mut label = [0u16; 40];
            let len = GetWindowTextW(item.hwndItem, &mut label);
            let mut area = r;
            // The backing bitmap gets a stock bitmap font unless the button's
            // actual dialog font is explicitly selected into the memory DC.
            let saved = SaveDC(dc);
            SelectObject(dc, GetCurrentObject(item.hDC, OBJ_FONT));
            SetTextColor(dc, if selected { p.selected_ink } else { p.ink }.rgb());
            SetBkMode(dc, TRANSPARENT);
            DrawTextW(
                dc,
                &mut label[..len.max(0) as usize],
                &mut area,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = RestoreDC(dc, saved);
        }
    });
}

fn split(value: &str) -> (Kind, &str) {
    let value = value.trim();
    let mut chars = value.chars();
    let kind = match chars.next() {
        Some('@' | '＠') => Kind::Heading,
        Some(':' | '：') => Kind::Line,
        Some('>' | '＞') => Kind::Command,
        _ => return (Kind::File, value),
    };
    (kind, chars.as_str().trim_start())
}

fn line_number(value: &str, count: usize) -> Option<usize> {
    if !value.bytes().all(|v| v.is_ascii_digit()) {
        return None;
    }
    let n = value.parse::<usize>().ok()?;
    (1..=count).contains(&n).then(|| n - 1)
}

struct State {
    dialog: HWND,
    root: Option<PathBuf>,
    rx: Receiver<Vec<Item>>,
    items: Vec<Item>,
    chapters: Option<(u64, Vec<Item>)>,
    commands: Vec<Item>,
    shown: Vec<Item>,
    mode: Kind,
    done: bool,
}
thread_local! {static DATA:RefCell<Option<State>>=const{RefCell::new(None)};}

fn score(key: &str, query: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(key.len());
    }
    let name = key.rsplit('/').next()?;
    let mut rest = key;
    let mut skipped = 0;
    for c in query.chars() {
        let pos = rest.find(c)?;
        skipped += pos;
        rest = &rest[pos + c.len_utf8()..];
    }
    Some(if name.starts_with(query) {
        0
    } else if name.contains(query) {
        1
    } else if key.contains(query) {
        2
    } else {
        3 + skipped
    })
}
fn scan(root: PathBuf, tx: mpsc::SyncSender<Vec<Item>>) {
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        let Ok(list) = navigation::list(&root, &dir) else {
            continue;
        };
        let mut group = Vec::new();
        for entry in list.entries {
            if entry.directory {
                dirs.push(entry.path);
                continue;
            }
            let label = entry
                .path
                .strip_prefix(&root)
                .unwrap_or(&entry.path)
                .to_string_lossy()
                .replace('\\', "/");
            group.push(Item::new(Action::File(entry.path), label, ""));
        }
        if tx.send(group).is_err() {
            break;
        }
    }
}
fn paint_row(row: &DRAWITEMSTRUCT) {
    let Some((label, detail)) = DATA.with_borrow(|s| {
        let d = s.as_ref()?;
        let item = d.shown.get(row.itemID as usize)?;
        Some((item.label.clone(), item.detail.clone()))
    }) else {
        return;
    };
    let p = appearance::current();
    let active = row.itemState.0 & windows::Win32::UI::Controls::ODS_SELECTED.0 != 0;
    let mut r = row.rcItem;
    let dc = row.hDC;
    unsafe {
        let saved = SaveDC(dc);
        let dpi = GetDpiForWindow(row.hwndItem).max(96) as i32;
        appearance::fill(dc, &r, p.editor);
        r.left += 2;
        r.right -= 2;
        r.top += 1;
        r.bottom -= 1;
        if active {
            chrome_paint::rounded(dc, &r, 5., dpi, p.selection, None);
        }
        r.left += 8 * dpi / 96;
        r.right -= 8 * dpi / 96;
        SetBkMode(dc, TRANSPARENT);
        if !detail.is_empty() {
            let mut meta = r;
            SetTextColor(dc, if active { p.selected_ink } else { p.muted }.rgb());
            let mut text = detail.encode_utf16().collect::<Vec<_>>();
            DrawTextW(
                dc,
                &mut text,
                &mut meta,
                DT_NOPREFIX | DT_SINGLELINE | DT_CALCRECT,
            );
            r.right -= meta.right - meta.left + 14 * dpi / 96;
            meta = row.rcItem;
            meta.right -= 10 * dpi / 96;
            DrawTextW(
                dc,
                &mut text,
                &mut meta,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        SetTextColor(dc, if active { p.selected_ink } else { p.ink }.rgb());
        DrawTextW(
            dc,
            &mut label.encode_utf16().collect::<Vec<_>>(),
            &mut r,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_PATH_ELLIPSIS,
        );
        let _ = RestoreDC(dc, saved);
    }
}
fn command_items() -> Vec<Item> {
    use app::jump::{Direction, has_target};
    let bindings = keys::current();
    let mut entries: Vec<_> = keys::ACTIONS
        .iter()
        .filter(|(id, ..)| *id != QUICK)
        .map(|&(id, name, _)| {
            Item::new(
                Action::Command(id),
                name,
                keys::label(id, &bindings).unwrap_or_default(),
            )
        })
        .collect();
    for (id, name, shortcut) in [
        (SPLIT, "编辑 + 预览（分栏）", ""),
        (EDITOR, "仅编辑", ""),
        (PREVIEW, "仅预览", ""),
        (sidebar::OUTLINE_TAB, "目录", ""),
        (sidebar::WORKSPACE_TAB, "工作区", ""),
        (sidebar::RECENT_TAB, "最近打开", ""),
        (format_bar::TOGGLE, "显示或隐藏格式栏", ""),
        (ACCESSIBLE_PREVIEW, "辅助阅读预览", ""),
        (UP_LINE, "上移选中行", "Alt+↑"),
        (DOWN_LINE, "下移选中行", "Alt+↓"),
        (BACK, "后退", "Alt+←"),
        (FORWARD, "前进", "Alt+→"),
        (824, "快捷键设置", ""),
    ] {
        if (id == BACK && !has_target(Direction::Back))
            || (id == FORWARD && !has_target(Direction::Forward))
        {
            continue;
        }
        entries.push(Item::new(Action::Command(id), name, shortcut));
    }
    entries
}

fn matches(items: &[Item], q: &str, files: bool) -> (Vec<Item>, usize) {
    // Non-file lists preserve document/registry order until a query is typed.
    if q.is_empty() && !files {
        return (items.iter().take(100).cloned().collect(), items.len());
    }
    let mut sorted = items
        .iter()
        .enumerate()
        .filter_map(|(i, v)| score(&v.key, q).map(|k| (k, i)))
        .collect::<Vec<_>>();
    let count = sorted.len();
    if count > 100 {
        sorted.select_nth_unstable(100);
        sorted.truncate(100);
    }
    sorted.sort_unstable();
    (
        sorted.into_iter().map(|(_, i)| items[i].clone()).collect(),
        count,
    )
}

impl State {
    fn results(&mut self, mode: Kind, q: &str, rev: u64, lines: usize) -> (Vec<Item>, String) {
        let (rows, count) = match mode {
            Kind::Line => {
                let Some(line) = line_number(q, lines) else {
                    let hint = if q.is_empty() {
                        "输入行号"
                    } else {
                        "行号超出范围或格式无效"
                    };
                    return (vec![], format!("{hint}　1 – {lines}"));
                };
                return (
                    vec![Item::new(
                        Action::Location {
                            revision: rev,
                            line,
                            heading: false,
                        },
                        format!("跳到第 {} 行", line + 1),
                        format!("共 {lines} 行"),
                    )],
                    "Enter 跳转到源文".into(),
                );
            }
            Kind::Heading => {
                if self.chapters.as_ref().is_none_or(|(r, _)| *r != rev) {
                    self.chapters = APP.with_borrow(|s| {
                        let a = s.as_ref()?;
                        let rows = a
                            .chapters()?
                            .iter()
                            .map(|h| {
                                Item::new(
                                    Action::Location {
                                        revision: rev,
                                        line: h.source.start_line,
                                        heading: true,
                                    },
                                    if h.title.is_empty() {
                                        "（无标题）"
                                    } else {
                                        &h.title
                                    },
                                    format!("H{}　行 {}", h.depth, h.source.start_line + 1),
                                )
                            })
                            .collect();
                        Some((a.revision, rows))
                    });
                }
                let Some((_, chapters)) = &self.chapters else {
                    return (vec![], "正在读取章节…".into());
                };
                if chapters.is_empty() {
                    return (vec![], "当前文档没有标题".into());
                }
                matches(chapters, q, false)
            }
            Kind::Command => matches(&self.commands, q, false),
            Kind::File if self.root.is_none() => {
                let mut rows = Vec::new();
                if q.is_empty() {
                    rows.extend([
                        Item::new(Action::Prefix("@"), "搜索当前文档的章节", "@"),
                        Item::new(Action::Prefix(":"), "跳到指定行", ":"),
                        Item::new(Action::Prefix(">"), "查找并运行命令", ">"),
                    ]);
                }
                rows.push(Item::new(
                    Action::Command(WORKSPACE),
                    "打开工作区文件夹…",
                    "搜索文件",
                ));
                return (rows, "未打开工作区　可直接跳转当前文档".into());
            }
            Kind::File => matches(&self.items, &q.replace('\\', "/"), true),
        };
        let hint = if mode == Kind::File && !self.done {
            "正在扫描…"
        } else if count > 100 {
            "显示前 100 项"
        } else if count == 0 {
            "请调整关键词"
        } else {
            "↑ ↓ 选择　Enter 确认"
        };
        (rows, format!("{count} 个匹配　{hint}"))
    }
}

const PARSED: u32 = WM_APP + 42;

pub fn parsed() {
    // The modal dialog continues pumping worker completions. Refresh a pending
    // heading query without polling the editor or keeping a second parser.
    if let Some(dialog) = DATA.with_borrow(|s| {
        let d = s.as_ref()?;
        (d.mode == Kind::Heading).then_some(d.dialog)
    }) {
        unsafe {
            let _ = PostMessageW(Some(dialog), PARSED, WPARAM(0), LPARAM(0));
        }
    }
}

fn refresh(h: HWND, preserve: bool) {
    unsafe {
        let mut buf = [0u16; 256];
        let n = GetDlgItemTextW(h, 10, &mut buf);
        let input = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
        let (mode, q) = split(&input);
        let Some((rev, ed)) =
            APP.with_borrow(|s| s.as_ref().map(|a| (a.revision, a.window.editor)))
        else {
            return;
        };
        let lines = if mode == Kind::Line {
            editor::call(ed, 2154, 0, 0).max(1) as usize
        } else {
            0
        };
        let previous = SendDlgItemMessageW(h, 11, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0 as usize;
        let Some((rows, status, selected, waiting, changed)) = DATA.with_borrow_mut(|s| {
            let d = s.as_mut()?;
            let changed = d.mode != mode;
            d.mode = mode;
            let (items, status) = d.results(mode, q, rev, lines);
            // Preserve the actual action, not a row number, as files arrive.
            let selected = if preserve {
                d.shown
                    .get(previous)
                    .and_then(|old| items.iter().position(|i| i.action == old.action))
                    .unwrap_or(0)
            } else {
                0
            };
            d.shown = items;
            let rows = d
                .shown
                .iter()
                .map(|item| wide(OsStr::new(&item.label)))
                .collect::<Vec<_>>();
            Some((
                rows,
                status,
                selected,
                mode == Kind::Heading && d.chapters.is_none(),
                changed,
            ))
        }) else {
            return;
        };
        if waiting {
            app::submit_preview();
        }
        if changed {
            for id in 20..=23 {
                if let Ok(btn) = GetDlgItem(Some(h), id) {
                    crate::repaint::control(btn);
                }
            }
        }
        let Ok(list) = GetDlgItem(Some(h), 11) else {
            return;
        };
        SendMessageW(list, WM_SETREDRAW, Some(WPARAM(0)), None);
        SendMessageW(list, LB_RESETCONTENT, None, None);
        for row in rows {
            SendMessageW(
                list,
                LB_ADDSTRING,
                None,
                Some(LPARAM(row.as_ptr() as isize)),
            );
        }
        SendMessageW(list, LB_SETCURSEL, Some(WPARAM(selected)), None);
        SendMessageW(list, WM_SETREDRAW, Some(WPARAM(1)), None);
        crate::repaint::control(list);
        let _ = SetDlgItemTextW(h, 12, PCWSTR(wide(OsStr::new(&status)).as_ptr()));
    }
}
unsafe extern "system" fn query(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if matches!(w.0, 0x26 | 0x28 | 13) && !editor::composing(h) {
            if m == WM_GETDLGCODE {
                return LRESULT(4);
            }
            if m == WM_KEYDOWN
                && let Ok(parent) = GetParent(h)
            {
                if w.0 == 13 {
                    let _ = PostMessageW(Some(parent), WM_COMMAND, WPARAM(1), LPARAM(0));
                } else {
                    SendDlgItemMessageW(parent, 11, m, w, l);
                }
                return LRESULT(0);
            }
            if m == WM_CHAR && w.0 == 13 {
                return LRESULT(0);
            }
        }
        DefSubclassProc(h, m, w, l)
    }
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    unsafe {
        match m {
            WM_INITDIALOG => {
                appearance::window_frame(h);
                // Center on the owner, including a non-primary monitor.
                if let Some(owner) = App::host() {
                    let (mut dialog, mut parent) = (RECT::default(), RECT::default());
                    let mut monitor = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetWindowRect(h, &mut dialog).is_ok()
                        && GetWindowRect(owner, &mut parent).is_ok()
                        && GetMonitorInfoW(
                            MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
                            &mut monitor,
                        )
                        .as_bool()
                    {
                        let work = monitor.rcWork;
                        let (w, hgt) = (dialog.right - dialog.left, dialog.bottom - dialog.top);
                        let x = ((parent.left + parent.right - w) / 2)
                            .clamp(work.left, (work.right - w).max(work.left));
                        let y = ((parent.top + parent.bottom - hgt) / 2)
                            .clamp(work.top, (work.bottom - hgt).max(work.top));
                        let _ = SetWindowPos(
                            h,
                            None,
                            x,
                            y,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    }
                }
                for i in [1, 2] {
                    if let Ok(b) = GetDlgItem(Some(h), i) {
                        appearance::initialize_child(b, appearance::BUTTON);
                    }
                }
                if let Ok(e) = GetDlgItem(Some(h), 10) {
                    let _ = SetWindowSubclass(e, Some(query), 1, 0);
                    SendMessageW(e, 0xc5, Some(WPARAM(255)), None);
                }
                SendDlgItemMessageW(
                    h,
                    11,
                    LB_SETITEMHEIGHT,
                    WPARAM(0),
                    LPARAM((GetDpiForWindow(h).max(96) * 30 / 96) as isize),
                );
                let scanning = DATA.with_borrow_mut(|s| {
                    s.as_mut().is_some_and(|d| {
                        d.dialog = h;
                        !d.done
                    })
                });
                if scanning {
                    SetTimer(Some(h), 1, 50, None);
                }
                refresh(h, false);
                1
            }
            PARSED => {
                refresh(h, true);
                1
            }
            WM_TIMER => {
                let (dirty, done) = DATA.with_borrow_mut(|s| {
                    let Some(d) = s.as_mut() else {
                        return (false, true);
                    };
                    let len = d.items.len();
                    for _ in 0..64 {
                        match d.rx.try_recv() {
                            Ok(v) => d.items.extend(v),
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(_) => {
                                d.done = true;
                                break;
                            }
                        }
                    }
                    (
                        (len != d.items.len() || d.done) && d.mode == Kind::File,
                        d.done,
                    )
                });
                if done {
                    let _ = KillTimer(Some(h), 1);
                }
                if dirty {
                    refresh(h, true);
                }
                1
            }
            WM_COMMAND => {
                let id = w.0 & 65535;
                let code = w.0 >> 16;
                if (20..=23).contains(&id) && code == 0 {
                    switch_mode(h, MODES[id - 20].1);
                    return 1;
                }
                if id == 10 && code == 0x300 {
                    refresh(h, false);
                }
                if id == 2 {
                    let _ = EndDialog(h, 0);
                }
                if id == 1 || (id == 11 && code == 2) {
                    let n = SendDlgItemMessageW(h, 11, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                    if n >= 0 {
                        let prefix = DATA.with_borrow(|s| {
                            match &s.as_ref()?.shown.get(n as usize)?.action {
                                Action::Prefix(p) => Some(*p),
                                _ => None,
                            }
                        });
                        if let Some(prefix) = prefix {
                            switch_mode(h, prefix);
                        } else {
                            let _ = EndDialog(h, n + 1);
                        }
                    }
                }
                1
            }
            WM_CTLCOLORDLG => appearance::brush(false).0 as isize,
            WM_CTLCOLORSTATIC => appearance::control_color(HDC(w.0 as _), false).0,
            WM_CTLCOLORLISTBOX | WM_CTLCOLOREDIT => {
                appearance::control_color(HDC(w.0 as _), true).0
            }
            WM_CTLCOLORBTN => appearance::button_background().0,
            WM_DRAWITEM if matches!(w.0, 13 | 20..=23) => {
                paint_header(&*(l.0 as *const DRAWITEMSTRUCT));
                1
            }
            WM_DRAWITEM if w.0 == 11 => {
                paint_row(&*(l.0 as *const DRAWITEMSTRUCT));
                1
            }
            WM_DRAWITEM => appearance::paint_button(l).0,
            _ => 0,
        }
    }
}
pub fn show() {
    let Some(owner) = App::host() else { return };
    if DATA.with_borrow(Option::is_some) {
        return;
    }
    let root = sidebar::current_root();
    let (tx, rx) = mpsc::sync_channel(16);
    if let Some(dir) = root.clone() {
        std::thread::spawn(move || scan(dir, tx));
    }
    DATA.replace(Some(State {
        dialog: HWND::default(),
        rx,
        items: Vec::new(),
        shown: Vec::new(),
        done: root.is_none(),
        root,
        mode: Kind::File,
        chapters: None,
        commands: command_items(),
    }));
    let controls = [
        (10, 0x81, 0x5401, 0x0080, 30, 15, 303, 11, ""),
        (13, 0x82, 0x5400, 13, 10, 9, 330, 20, ""),
        (20, 0x80, 0x5001, 11, 10, 33, 81, 15, "文件名或路径"),
        (21, 0x80, 0x5001, 11, 93, 33, 81, 15, "@  章节"),
        (22, 0x80, 0x5001, 11, 176, 33, 81, 15, ":  行号"),
        (23, 0x80, 0x5001, 11, 259, 33, 81, 15, ">  命令"),
        (11, 0x83, 0x5021, 0x0051, 10, 53, 330, 132, ""),
        (12, 0x82, 0x5000, 0, 10, 196, 190, 18, ""),
        (1, 0x80, 0x5001, 11, 208, 192, 63, 20, "确定"),
        (2, 0x80, 0x5001, 11, 277, 192, 63, 20, "取消"),
    ];
    let mut t: Vec<u16> = vec![
        0x08c0,
        0x80c8,
        0,
        0,
        controls.len() as u16,
        0,
        0,
        350,
        222,
        0,
        0,
    ];
    t.extend("快速跳转".encode_utf16().chain([0, 9]));
    t.extend("Microsoft YaHei UI".encode_utf16().chain([0]));
    for (id, class, hi, lo, x, y, width, height, label) in controls {
        if !t.len().is_multiple_of(2) {
            t.push(0);
        }
        t.extend([lo, hi, 0, 0, x, y, width, height, id, 0xffff, class]);
        t.extend(label.encode_utf16().chain([0, 0]));
    }
    let mut data = vec![0u32; t.len().div_ceil(2)];
    let result = unsafe {
        std::ptr::copy_nonoverlapping(t.as_ptr(), data.as_mut_ptr().cast(), t.len());
        DialogBoxIndirectParamW(
            None,
            data.as_ptr().cast(),
            Some(owner),
            Some(proc),
            LPARAM(0),
        )
    };
    if let Some(s) = DATA.take()
        && result > 0
        && let Some(item) = s.shown.get(result as usize - 1)
    {
        match &item.action {
            Action::File(path) => app::request(Intent::Open(path.clone(), s.root)),
            Action::Location {
                revision,
                line,
                heading,
            } => app::jump::line(*revision, *line, *heading),
            Action::Command(id) => command(*id),
            Action::Prefix(_) => (),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefixes_and_line_limits_are_unambiguous() {
        assert_eq!(split(" ＠ 第三章 "), (Kind::Heading, "第三章"));
        assert_eq!(split("＞ 查找"), (Kind::Command, "查找"));
        assert_eq!(split("：123"), (Kind::Line, "123"));
        assert_eq!(split("D:/@test.md"), (Kind::File, "D:/@test.md"));
        assert_eq!(line_number("1", 10), Some(0));
        assert_eq!(line_number("010", 10), Some(9));
        for invalid in ["0", "-1", "11", "12.5", "", "＋2", "18446744073709551617"] {
            assert_eq!(line_number(invalid, 10), None);
        }
    }
    #[test]
    fn duplicate_titles_stay_in_document_order_and_remain_distinct() {
        let items = (0..140)
            .map(|line| {
                Item::new(
                    Action::Location {
                        revision: 3,
                        line,
                        heading: true,
                    },
                    "调音",
                    line.to_string(),
                )
            })
            .collect::<Vec<_>>();
        for q in ["", "调"] {
            let (rows, total) = matches(&items, q, false);
            assert_eq!((rows.len(), total), (100, 140));
            assert_eq!(rows[99].detail, "99");
            assert!(rows[0].action != rows[1].action);
        }
    }
    #[test]
    fn prefer_names_then_paths_and_allow_gaps() {
        assert!(score("a/笔记.md", "笔记") < score("笔记/a.md", "笔记"));
        assert!(score("目录/快速打开.md", "目录快开").is_some());
        assert!(score("资料/a.md", "aa").is_none());
    }
}
