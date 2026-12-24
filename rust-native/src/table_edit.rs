//! Source-table commands replace just one table in one Scintilla undo action.
use super::*;
use editing::{Edit, Selection};
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::ops::Range;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};

struct Table {
    span: Range<usize>,
    cells: Vec<Vec<String>>,
    row: usize,
    col: usize,
    eol: &'static str,
}
fn split(line: &str) -> Vec<Range<usize>> {
    let mut start = 0;
    let mut escaped = false;
    let mut cells = Vec::new();
    for (i, c) in line.char_indices() {
        if c == '|' && !escaped {
            if start > 0 || !line[..i].trim().is_empty() {
                cells.push(start..i);
            }
            start = i + 1;
        }
        escaped = c == '\\' && !escaped;
    }
    if !line[start..].trim().is_empty() {
        cells.push(start..line.len());
    }
    cells
}
impl Table {
    fn at(text: &str, pos: usize) -> Option<Self> {
        let line = text.get(..pos)?.rfind('\n').map_or(0, |i| i + 1);
        if !text[line..].lines().next()?.contains('|') {
            return None;
        }
        let mut span = Parser::new_ext(text, Options::ENABLE_TABLES)
            .into_offset_iter()
            .take_while(|(_, r)| r.start <= pos)
            .find_map(|(event, r)| {
                matches!(event, Event::Start(Tag::Table(_)))
                    .then_some(r)
                    .filter(|r| r.contains(&pos))
            })?;
        // Never flatten nested quote/list prefixes or irregular tables.
        if span.start > 0 && text.as_bytes()[span.start - 1] != b'\n' {
            return None;
        }
        let body = text[span.clone()].trim_end_matches(['\r', '\n']);
        span.end = span.start + body.len();
        let row = text[span.start..pos].matches('\n').count();
        let mut col = 0;
        let mut cells = Vec::new();
        for (i, s) in body.lines().enumerate() {
            let ranges = split(s);
            if ranges.is_empty() {
                return None;
            }
            if i == row {
                col = ranges
                    .partition_point(|r| r.end < pos - line)
                    .min(ranges.len() - 1);
            }
            cells.push(
                ranges
                    .into_iter()
                    .map(|r| s[r].trim().to_owned())
                    .collect::<Vec<_>>(),
            );
        }
        if cells.len() < 2 || row >= cells.len() || cells.iter().any(|v| v.len() != cells[0].len())
        {
            return None;
        }
        Some(Self {
            span,
            cells,
            row,
            col,
            eol: if body.contains("\r\n") { "\r\n" } else { "\n" },
        })
    }
    fn edit(mut self, cmd: i32) -> Option<Edit> {
        let width = self.cells[0].len();
        match cmd {
            850 | 851 => {
                self.row = (self.row + usize::from(cmd == 851)).max(2);
                self.cells.insert(self.row, vec![String::new(); width]);
            }
            852 if self.row >= 2 => {
                self.cells.remove(self.row);
                self.row = self.row.min(self.cells.len() - 1);
            }
            853 | 854 => {
                self.col += usize::from(cmd == 854);
                for (i, row) in self.cells.iter_mut().enumerate() {
                    row.insert(self.col, if i == 1 { "---".into() } else { String::new() });
                }
            }
            855 if width > 1 => {
                for row in &mut self.cells {
                    row.remove(self.col);
                }
                self.col = self.col.min(width - 2);
            }
            856..=858 => {
                self.cells[1][self.col] = [":---", ":---:", "---:"][(cmd - 856) as usize].into()
            }
            _ => return None,
        }
        let mut text = String::new();
        let mut caret = 0;
        for (i, row) in self.cells.iter().enumerate() {
            if i != 0 {
                text.push_str(self.eol);
            }
            text.push('|');
            for (j, cell) in row.iter().enumerate() {
                text.push(' ');
                if i == self.row && j == self.col {
                    caret = self.span.start + text.len();
                }
                text.push_str(cell);
                text.push_str(" |");
            }
        }
        Some(Edit {
            range: self.span,
            text,
            selection: Selection {
                anchor: caret,
                caret,
            },
        })
    }
}
pub fn attach(ed: HWND) -> Result<()> {
    unsafe { SetWindowSubclass(ed, Some(proc), 87, 0).ok() }
}
unsafe extern "system" fn proc(
    ed: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if m == WM_CONTEXTMENU
            && editor::single_selection(ed)
            && !editor::composing(ed)
            && let Some(host) = App::host()
        {
            let mut pt = POINT {
                x: l.0 as i16 as i32,
                y: (l.0 >> 16) as i16 as i32,
            };
            let pos = if l.0 == -1 {
                let pos = editor::selection(ed).caret;
                pt.x = editor::call(ed, 2164, 0, pos as isize) as i32;
                pt.y = editor::call(ed, 2165, 0, pos as isize) as i32;
                let _ = ClientToScreen(ed, &mut pt);
                pos
            } else {
                let mut local = pt;
                let _ = ScreenToClient(ed, &mut local);
                editor::call(ed, 2023, local.x as usize, local.y as isize) as usize
            };
            let source = app::source_snapshot(ed);
            if let Some(table) = Table::at(&source, pos)
                && let Ok(menu) = CreatePopupMenu()
            {
                for (i, label) in [
                    "上方插入行",
                    "下方插入行",
                    "删除当前行",
                    "左侧插入列",
                    "右侧插入列",
                    "删除当前列",
                    "列左对齐",
                    "列居中",
                    "列右对齐",
                    "剪切",
                    "复制",
                    "粘贴",
                ]
                .iter()
                .enumerate()
                {
                    if (i == 2 && table.row < 2)
                        || (i == 5 && table.cells[0].len() < 2)
                        || (i == 0 && table.row < 2)
                    {
                        continue;
                    }
                    let _ = AppendMenuW(
                        menu,
                        MF_STRING,
                        850 + i,
                        PCWSTR(wide(OsStr::new(label)).as_ptr()),
                    );
                }
                let cmd = command_menu::context(menu, host, pt);
                if cmd != 0 && std::sync::Arc::ptr_eq(&source, &app::source_snapshot(ed)) {
                    if (859..=861).contains(&cmd) {
                        editor::call(ed, 2177 + (cmd - 859) as u32, 0, 0);
                    } else if let Some(edit) = table.edit(cmd) {
                        editor::apply_edit(ed, &edit, true);
                    }
                }
                return LRESULT(0);
            }
        }
        DefSubclassProc(ed, m, w, l)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_operations_preserve_boundaries() {
        let s = "前\r\n\r\n| 甲 | 乙 |\r\n| --- | --- |\r\n| a\\|b | c |\r\n\r\n后";
        let p = s.find("c |").unwrap();
        let edit = |cmd| Table::at(s, p).unwrap().edit(cmd).unwrap();
        assert!(edit(857).text.contains("| --- | :---: |"));
        assert!(edit(855).text.contains("| a\\|b |"));
        assert!(edit(854).text.contains("| --- | --- | --- |"));
        assert!(edit(851).text.ends_with("\r\n|  |  |"));
        assert!(!edit(852).text.contains("a\\|b"));
        assert!(
            Table::at(s, s.find('甲').unwrap())
                .unwrap()
                .edit(852)
                .is_none()
        );
        assert!(Table::at(&format!("\x60\x60\x60\n{s}\n\x60\x60\x60"), p + 4).is_none());
    }
}
