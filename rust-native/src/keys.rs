//! One registry drives accelerators, menu labels and the settings dialog.
use super::*;
use std::collections::BTreeMap;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};

pub type Bindings = BTreeMap<usize, u16>;
const CTRL: u16 = 256;
const SHIFT: u16 = 512;
const BOTH: u16 = CTRL | SHIFT;
pub(crate) const ACTIONS: &[(usize, &str, u16)] = &[
    (NEW, "新建", CTRL | 78),
    (NEW_WINDOW, "新窗口", BOTH | 78),
    (QUICK, "快速跳转", CTRL | 80),
    (DUP, "复制当前行", CTRL | 68),
    (DELETE_LINE, "删除当前行", BOTH | 68),
    (STATS, "文档统计", 0),
    (HTML, "导出 HTML", 0),
    (OPEN, "打开", CTRL | 79),
    (SAVE, "保存", CTRL | 83),
    (SAVE_AS, "另存为", BOTH | 83),
    (RELOAD, "重新加载", 0x74),
    (FIND, "查找", CTRL | 70),
    (REPLACE_TEXT, "替换", CTRL | 72),
    (find_bar::NEXT, "查找下一个", 0x72),
    (find_bar::PREVIOUS, "查找上一个", SHIFT | 0x72),
    (CYCLE, "循环切换视图", 0x78),
    (COMMAND_MENU, "菜单", 0x79),
    (FOCUS_NEXT, "下一窗格", 0x75),
    (FOCUS_PREVIOUS, "上一窗格", SHIFT | 0x75),
    (sidebar::SIDEBAR_TOGGLE, "切换侧栏", BOTH | 66),
    (300, "一级标题", CTRL | 49),
    (301, "二级标题", CTRL | 50),
    (302, "三级标题", CTRL | 51),
    (303, "四级标题", CTRL | 52),
    (304, "五级标题", CTRL | 53),
    (305, "六级标题", CTRL | 54),
    (306, "粗体", CTRL | 66),
    (307, "斜体", CTRL | 73),
    (308, "删除线", BOTH | 88),
    (309, "引用", BOTH | 57),
    (310, "行内代码", CTRL | 69),
    (311, "代码块", BOTH | 75),
    (312, "链接", CTRL | 75),
    (313, "本地图片", BOTH | 73),
    (314, "无序列表", BOTH | 56),
    (315, "有序列表", BOTH | 55),
    (317, "任务列表", BOTH | 76),
    (318, "表格", 0),
    (319, "分割线", 0),
    (WORKSPACE, "打开工作区", 0),
    (APPEARANCE, "外观设置", 0),
    (EXPORT_PDF, "导出 PDF", 0),
];
fn canonical(id: usize) -> usize {
    match id {
        BOLD => 306,
        ITALIC => 307,
        STRIKE => 308,
        INLINE_CODE => 310,
        HEADING_ONE..=HEADING_THREE => 300 + id - HEADING_ONE,
        _ => id,
    }
}
fn valid(k: u16) -> bool {
    let vk = k & 255;
    k == 0
        || (k < 1024
            && ((0x70..=0x7b).contains(&vk) || k & CTRL != 0 && matches!(vk,48..=57|65..=90))
            && !(k & CTRL != 0 && matches!(vk, 65 | 67 | 86 | 88 | 89 | 90) && k & SHIFT == 0))
}
fn key(id: usize, default: u16, b: &Bindings) -> u16 {
    b.get(&id).copied().unwrap_or(default)
}
fn display(k: u16) -> String {
    if k == 0 {
        return "未设置".into();
    }
    let vk = k & 255;
    let name = if vk >= 0x70 {
        format!("F{}", vk - 0x6f)
    } else {
        char::from(vk as u8).to_string()
    };
    format!(
        "{}{}{name}",
        if k & CTRL != 0 { "Ctrl+" } else { "" },
        if k & SHIFT != 0 { "Shift+" } else { "" }
    )
}
fn conflict(b: &Bindings, id: usize, k: u16) -> Option<&'static str> {
    ACTIONS
        .iter()
        .find(|&&(i, _, d)| i != id && k != 0 && key(i, d, b) == k)
        .map(|a| a.1)
}
pub fn decode(v: &serde_json::Value) -> Bindings {
    let mut b: Bindings = serde_json::from_value(v.clone()).unwrap_or_default();
    b.retain(|i, k| ACTIONS.iter().any(|a| a.0 == *i) && valid(*k));
    // New defaults must yield to bindings saved by older versions.
    for &(id, _, default) in ACTIONS
        .iter()
        .filter(|a| matches!(a.0, QUICK | DUP | DELETE_LINE))
    {
        if !b.contains_key(&id) && conflict(&b, id, default).is_some() {
            b.insert(id, 0);
        }
    }
    if has_conflict(&b) {
        b.clear();
    }
    b
}
pub fn has_conflict(b: &Bindings) -> bool {
    ACTIONS
        .iter()
        .any(|&(id, _, d)| conflict(b, id, key(id, d, b)).is_some())
}

pub fn current() -> Bindings {
    APP.with_borrow(|s| {
        s.as_ref()
            .map(|a| a.settings.bindings.clone())
            .unwrap_or_default()
    })
}
pub fn label(id: usize, b: &Bindings) -> Option<String> {
    let &(i, _, d) = ACTIONS.iter().find(|a| a.0 == canonical(id))?;
    let k = key(i, d, b);
    (k != 0).then(|| display(k))
}
// Windows sends even an unmodified F10 as a system key. Leave Alt shortcuts alone.
pub fn system_f10(m: u32, w: WPARAM, l: LPARAM) -> bool {
    m == WM_SYSKEYDOWN && w.0 == 0x79 && l.0 & (1 << 29) == 0
}
pub fn resolve(vk: usize, ctrl: bool, shift: bool, editor: bool) -> Option<usize> {
    if vk > 255 || (!ctrl && !(0x70..=0x7b).contains(&vk)) {
        return None;
    }
    let k = vk as u16 | if ctrl { CTRL } else { 0 } | if shift { SHIFT } else { 0 };
    APP.with_borrow(|s| {
        let b = &s.as_ref()?.settings.bindings;
        ACTIONS
            .iter()
            .find(|&&(i, _, d)| {
                (editor || !matches!(i, 300..320 | DUP | DELETE_LINE)) && key(i, d, b) == k
            })
            .map(|a| a.0)
    })
}

pub fn refresh() {
    let Some(w) = APP.with_borrow(|s| s.as_ref().map(|a| a.window)) else {
        return;
    };
    let b = current();
    w.formats.update_keys(w.host, &b);
    if let Some(controls) = APP.with_borrow(|s| s.as_ref()?.find.controls) {
        controls.update_keys(w.host, &b);
    }
    // Change only the string. Replacing menu items would lose owner-draw data.
    unsafe {
        let view = GetSubMenu(w.menu, 2);
        let panes = GetSubMenu(view, GetMenuItemCount(Some(view)) - 1);
        for menu in [GetSubMenu(w.menu, 0), GetSubMenu(w.menu, 1), view, panes] {
            for row in 0..GetMenuItemCount(Some(menu)) {
                let id = GetMenuItemID(menu, row) as usize;
                if !ACTIONS.iter().any(|a| a.0 == canonical(id)) {
                    continue;
                }
                let mut buf = [0u16; 160];
                let len = GetMenuStringW(menu, row as u32, Some(&mut buf), MF_BYPOSITION);
                let name = String::from_utf16_lossy(&buf[..len.max(0) as usize]);
                let mut name = name.split('\t').next().unwrap().to_owned();
                if let Some(k) = label(id, &b) {
                    name.push('\t');
                    name.push_str(&k);
                }
                let mut units = wide(name.as_ref());
                let _ = SetMenuItemInfoW(
                    menu,
                    row as u32,
                    true,
                    &MENUITEMINFOW {
                        cbSize: size_of::<MENUITEMINFOW>() as u32,
                        fMask: MIIM_STRING,
                        dwTypeData: windows::core::PWSTR(units.as_mut_ptr()),
                        ..Default::default()
                    },
                );
            }
        }
    }
}
thread_local! {static DRAFT:std::cell::RefCell<Bindings>=const{std::cell::RefCell::new(Bindings::new())};}
fn item(h: HWND, i: i32) -> HWND {
    unsafe { GetDlgItem(Some(h), i).unwrap_or_default() }
}
fn selected(h: HWND) -> usize {
    unsafe { SendMessageW(item(h, 10), LB_GETCURSEL, None, None).0.max(0) as usize }
}
fn sync(h: HWND, row: usize) {
    let list = item(h, 10);
    let b = DRAFT.with_borrow(Clone::clone);
    unsafe {
        let top = SendMessageW(list, LB_GETTOPINDEX, None, None);
        SendMessageW(list, WM_SETREDRAW, Some(WPARAM(0)), None);
        SendMessageW(list, LB_RESETCONTENT, None, None);
        for &(id, name, d) in ACTIONS {
            let text = wide(format!("{name}\t{}", display(key(id, d, &b))).as_ref());
            SendMessageW(
                list,
                LB_ADDSTRING,
                None,
                Some(LPARAM(text.as_ptr() as isize)),
            );
        }
        SendMessageW(list, LB_SETCURSEL, Some(WPARAM(row)), None);
        SendMessageW(list, LB_SETTOPINDEX, Some(WPARAM(top.0 as usize)), None);
        SendMessageW(list, WM_SETREDRAW, Some(WPARAM(1)), None);
        repaint::control(list);
    }
    describe(h);
}
fn describe(h: HWND) {
    let (i, name, d) = ACTIONS[selected(h)];
    repaint::text(item(h, 11), name);
    repaint::text(item(h, 12), &display(DRAFT.with_borrow(|b| key(i, d, b))));
    repaint::text(item(h, 13), "点击上方输入框，按下组合键。");
}
fn change(h: HWND, k: u16) {
    let index = selected(h);
    let (i, _, default) = ACTIONS[index];
    if !valid(k) {
        repaint::text(item(h, 13), "组合键无效或为保留键。");
        return;
    }
    if let Some(name) = DRAFT.with_borrow(|b| conflict(b, i, k)) {
        repaint::text(item(h, 13), &format!("已被「{name}」占用。"));
        return;
    }
    DRAFT.with_borrow_mut(|b| {
        if k == default {
            b.remove(&i);
        } else {
            b.insert(i, k);
        }
    });
    sync(h, index);
    repaint::text(item(h, 13), "已修改，保存后生效。");
}
unsafe extern "system" fn record(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    parent: usize,
) -> LRESULT {
    unsafe {
        if (m == WM_KEYDOWN || system_f10(m, w, l)) && !matches!(w.0, 9 | 13 | 27) {
            if !matches!(w.0, 16..=18) && w.0 < 256 {
                let key = w.0 as u16
                    | if GetKeyState(17) < 0 { CTRL } else { 0 }
                    | if GetKeyState(16) < 0 { SHIFT } else { 0 };
                change(HWND(parent as *mut _), key);
            }
            return LRESULT(0);
        }
        if m == WM_CHAR {
            return LRESULT(0);
        }
        DefSubclassProc(h, m, w, l)
    }
}
fn paint_row(row: &DRAWITEMSTRUCT) {
    use windows::Win32::UI::Controls::ODS_SELECTED;
    let Some(&(id, name, d)) = ACTIONS.get(row.itemID as usize) else {
        return;
    };
    let binding = DRAFT.with_borrow(|b| display(key(id, d, b)));
    let pal = appearance::current();
    let active = row.itemState.0 & ODS_SELECTED.0 != 0;
    let dc = row.hDC;
    let mut rect = row.rcItem;
    unsafe {
        let dpi = GetDpiForWindow(row.hwndItem).max(96) as i32;
        let pad = 10 * dpi / 96;
        let saved = SaveDC(dc);
        appearance::fill(dc, &rect, pal.editor);
        if active {
            rect.left += 2;
            rect.right -= 2;
            chrome_paint::rounded(dc, &rect, 5., dpi, pal.selection, None);
        }
        rect.left = row.rcItem.left + pad;
        rect.right = row.rcItem.right - pad;
        SetBkMode(dc, TRANSPARENT);
        for (label, align, color) in [
            (name, DT_LEFT, pal.ink),
            (binding.as_str(), DT_RIGHT, pal.muted),
        ] {
            SetTextColor(dc, if active { pal.selected_ink } else { color }.rgb());
            DrawTextW(
                dc,
                &mut label.encode_utf16().collect::<Vec<_>>(),
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | align,
            );
        }
        let _ = RestoreDC(dc, saved);
    }
}

unsafe extern "system" fn dialog_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    unsafe {
        match m {
            WM_INITDIALOG => {
                appearance::window_frame(h);
                for id in [1, 2, 14, 15, 16] {
                    appearance::initialize_child(item(h, id), appearance::BUTTON);
                }
                appearance::set_button_role(item(h, 1), appearance::ButtonRole::Primary);
                let _ = SetWindowSubclass(item(h, 12), Some(record), 1, h.0 as usize);
                SendMessageW(
                    item(h, 10),
                    LB_SETITEMHEIGHT,
                    None,
                    Some(LPARAM((GetDpiForWindow(h).max(96) * 28 / 96) as isize)),
                );
                sync(h, 0);
                1
            }
            WM_CTLCOLORDLG => appearance::brush(false).0 as isize,
            WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLOREDIT => {
                appearance::control_color(
                    HDC(w.0 as *mut _),
                    m != WM_CTLCOLORSTATIC || HWND(l.0 as *mut _) == item(h, 12),
                )
                .0
            }
            WM_CTLCOLORBTN => appearance::button_background().0,
            WM_DRAWITEM if w.0 == 10 => {
                paint_row(&*(l.0 as *const DRAWITEMSTRUCT));
                1
            }
            WM_DRAWITEM => appearance::paint_button(l).0,
            WM_COMMAND => {
                match w.0 & 65535 {
                    1 | 2 => {
                        let _ = EndDialog(h, (w.0 & 65535) as isize);
                    }
                    10 if w.0 >> 16 == 1 => describe(h),
                    14 => change(h, 0),
                    15 => change(h, ACTIONS[selected(h)].2),
                    16 => {
                        DRAFT.with_borrow_mut(Bindings::clear);
                        sync(h, selected(h));
                    }
                    _ => return 0,
                }
                1
            }
            _ => 0,
        }
    }
}
pub fn show() {
    let Some(owner) = App::host() else { return };
    DRAFT.with_borrow_mut(|b| *b = current());
    // Standard Win32 dialog units keep font sizing and focus navigation native.
    // LBS_OWNERDRAWFIXED needs WM_DRAWITEM above. Keep LBS_HASSTRINGS for accessibility.
    let controls = [
        (10, 0x83, 0x5021, 0x0051, 10, 10, 206, 211, ""),
        (11, 0x82, 0x5000, 0, 230, 14, 148, 16, ""),
        (12, 0x81, 0x5001, 0x0880, 230, 36, 145, 20, ""),
        (13, 0x82, 0x5000, 0, 230, 63, 150, 34, ""),
        (
            17,
            0x82,
            0x5000,
            0,
            230,
            100,
            148,
            49,
            "支持 Ctrl 或 Ctrl+Shift 配合字母、数字，以及 F1–F12。常用剪贴板和撤销键保留。",
        ),
        (14, 0x80, 0x5001, 11, 230, 158, 66, 19, "清除"),
        (15, 0x80, 0x5001, 11, 300, 158, 75, 19, "恢复此项"),
        (16, 0x80, 0x5001, 11, 10, 234, 84, 20, "恢复全部默认"),
        (1, 0x80, 0x5001, 11, 240, 234, 64, 20, "保存"),
        (2, 0x80, 0x5001, 11, 311, 234, 64, 20, "取消"),
    ];
    let mut t: Vec<u16> = vec![
        0x08c0,
        0x80c8,
        0,
        0,
        controls.len() as u16,
        0,
        0,
        386,
        265,
        0,
        0,
    ];
    t.extend("快捷键设置".encode_utf16().chain([0, 9]));
    t.extend("Microsoft YaHei UI".encode_utf16().chain([0]));
    for (id, class, hi, lo, x, y, width, height, title) in controls {
        if !t.len().is_multiple_of(2) {
            t.push(0);
        }
        t.extend([lo, hi, 0, 0, x, y, width, height, id, 0xffff, class]);
        t.extend(title.encode_utf16().chain([0, 0]));
    }
    let mut data = vec![0u32; t.len().div_ceil(2)];
    let result = unsafe {
        std::ptr::copy_nonoverlapping(t.as_ptr(), data.as_mut_ptr().cast(), t.len());
        DialogBoxIndirectParamW(
            None,
            data.as_ptr().cast(),
            Some(owner),
            Some(dialog_proc),
            LPARAM(0),
        )
    };
    if result == 1 {
        APP.with_borrow_mut(|s| {
            if let Some(a) = s.as_mut() {
                a.settings.bindings = DRAFT.with_borrow(Clone::clone);
                a.persist_settings();
            }
        });
        refresh();
        app::status("快捷键已更新。");
    } else if result == -1 {
        app::status("无法打开快捷键设置。");
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry() {
        for &(id, _, k) in ACTIONS {
            assert!(valid(k));
            assert_eq!(conflict(&Bindings::new(), id, k), None);
        }
        assert_eq!(decode(&json!({"101":368})).get(&NEW), Some(&368));
        assert!(decode(&json!({"101":339})).is_empty());
        assert!(decode(&json!({"101":342})).is_empty());
        let migrated = decode(&json!({"101":336}));
        assert_eq!(migrated.get(&QUICK), Some(&0));
        assert_eq!(label(BOLD, &Bindings::new()).unwrap(), "Ctrl+B");
    }
}
