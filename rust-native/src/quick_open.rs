//! A dialog owns its search results. Closing it drops the receiver, stopping the scan.
use super::*;
use std::{
    cell::RefCell,
    sync::mpsc::{self, Receiver},
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};

struct Item {
    path: PathBuf,
    label: String,
    key: String,
}
struct State {
    rx: Receiver<Vec<Item>>,
    items: Vec<Item>,
    shown: Vec<usize>,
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
            group.push(Item {
                path: entry.path,
                key: label.to_lowercase(),
                label,
            });
        }
        if tx.send(group).is_err() {
            break;
        }
    }
}
fn paint_row(row: &DRAWITEMSTRUCT) {
    let Some(label) = DATA.with_borrow(|s| {
        let d = s.as_ref()?;
        Some(
            d.items
                .get(*d.shown.get(row.itemID as usize)?)?
                .label
                .clone(),
        )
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
fn refresh(h: HWND, preserve: bool) {
    unsafe {
        let mut buf = [0u16; 256];
        let n = GetDlgItemTextW(h, 10, &mut buf);
        let q = String::from_utf16_lossy(&buf[..n as usize])
            .to_lowercase()
            .replace('\\', "/");
        let previous = SendDlgItemMessageW(h, 11, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0 as usize;
        let Some((rows, status, selected)) = DATA.with_borrow_mut(|s| {
            let d = s.as_mut()?;
            let mut sorted = d
                .items
                .iter()
                .enumerate()
                .filter_map(|(i, v)| score(&v.key, &q).map(|k| (k, i)))
                .collect::<Vec<_>>();
            let count = sorted.len();
            if count > 100 {
                sorted.select_nth_unstable(100);
                sorted.truncate(100);
            }
            sorted.sort_unstable();
            // New directory batches can arrive between arrow-down and Enter.
            let selected = if preserve {
                d.shown
                    .get(previous)
                    .and_then(|old| sorted.iter().position(|e| e.1 == *old))
                    .unwrap_or(0)
            } else {
                0
            };
            d.shown = sorted.iter().map(|e| e.1).collect();
            let rows = d
                .shown
                .iter()
                .map(|&i| wide(OsStr::new(&d.items[i].label)))
                .collect::<Vec<_>>();
            let hint = if !d.done {
                "正在扫描…"
            } else if count > 100 {
                "显示前 100 项"
            } else {
                "↑ ↓ 选择，Enter 打开"
            };
            Some((rows, format!("{count} 个匹配　{hint}"), selected))
        }) else {
            return;
        };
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
                SetTimer(Some(h), 1, 50, None);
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
                    (len != d.items.len() || d.done, d.done)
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
                if id == 10 && code == 0x300 {
                    refresh(h, false);
                }
                if id == 2 {
                    let _ = EndDialog(h, 0);
                }
                if id == 1 || (id == 11 && code == 2) {
                    let n = SendDlgItemMessageW(h, 11, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                    if n >= 0 {
                        let _ = EndDialog(h, n + 1);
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
    let Some(root) = sidebar::current_root() else {
        app::status("请先打开工作区文件夹。");
        app::command_workspace();
        return;
    };
    let (tx, rx) = mpsc::sync_channel(16);
    let dir = root.clone();
    std::thread::spawn(move || scan(dir, tx));
    DATA.replace(Some(State {
        rx,
        items: Vec::new(),
        shown: Vec::new(),
        done: false,
    }));
    let controls = [
        (10, 0x81, 0x5001, 0x0080, 10, 10, 330, 16, ""),
        (11, 0x83, 0x5021, 0x0051, 10, 35, 330, 140, ""),
        (12, 0x82, 0x5000, 0, 10, 186, 190, 18, "正在扫描…"),
        (1, 0x80, 0x5001, 11, 208, 182, 63, 20, "打开"),
        (2, 0x80, 0x5001, 11, 277, 182, 63, 20, "取消"),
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
        212,
        0,
        0,
    ];
    t.extend("快速打开 · 输入文件名或路径".encode_utf16().chain([0, 9]));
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
        && let Some(&i) = s.shown.get(result as usize - 1)
    {
        app::request(Intent::Open(s.items[i].path.clone(), Some(root)));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefer_names_then_paths_and_allow_gaps() {
        assert!(score("a/笔记.md", "笔记") < score("笔记/a.md", "笔记"));
        assert!(score("目录/快速打开.md", "目录快开").is_some());
        assert!(score("资料/a.md", "aa").is_none());
    }
}
