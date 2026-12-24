use super::*;
use windows::Win32::{
    Foundation::FILETIME,
    System::{ProcessStatus::*, Threading::*},
};
pub const TIMER: usize = 905;
pub const COUNT_TIMER: usize = 906;
type SourceKey = (u64, usize, usize);
thread_local! {
 static PREVIOUS:std::cell::Cell<Option<(Instant,u64)>>=const{std::cell::Cell::new(None)};
 static SOURCE:std::cell::Cell<Option<SourceKey>>=const{std::cell::Cell::new(None)};
 static COUNT:std::cell::Cell<Option<(usize,usize)>>=const{std::cell::Cell::new(None)};
 static PREVIEW:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
 static PANES:std::cell::Cell<(bool,bool)>=const{std::cell::Cell::new((false,false))};
 static GENERATION:std::cell::Cell<u64>=const{std::cell::Cell::new(0)};
 static POSITION:std::cell::Cell<Option<(usize,usize)>>=const{std::cell::Cell::new(None)};
}
pub fn cursor() {
    let Some(w) = APP.with_borrow(|s| s.as_ref().map(|a| a.window)) else {
        return;
    };
    let selection = editor::selection(w.editor);
    let pos = selection.caret;
    let key = (
        APP.with_borrow(|s| s.as_ref().map_or(0, |a| a.revision)),
        selection.anchor,
        pos,
    );
    let previous = SOURCE.replace(Some(key));
    if previous != Some(key)
        && (selection.anchor != pos || previous.is_some_and(|(_, a, b)| a != b) || PREVIEW.get())
    {
        schedule(false);
    }
    let line = editor::call(w.editor, editor::SCI_LINEFROMPOSITION, pos, 0) as usize + 1;
    // SCI_GETCOLUMN accounts for tabs and multi-byte source characters.
    let col = editor::call(w.editor, 2129, pos, 0) as usize + 1;
    if POSITION.replace(Some((line, col))) != Some((line, col)) {
        display();
    }
}

// Count CJK characters individually and other alphanumeric runs as words.
// Character count includes punctuation and spaces, excluding line endings.
pub(crate) fn counts(text: &str) -> (usize, usize) {
    let (mut words, mut chars, mut word) = (0, 0, false);
    for ch in text.chars() {
        chars += usize::from(!matches!(ch, '\r' | '\n'));
        let cjk =
            matches!(ch as u32,0x3400..=0x4dbf|0x4e00..=0x9fff|0xf900..=0xfaff|0x20000..=0x323af);
        let run = !cjk && ch.is_alphanumeric();
        words += usize::from(cjk || (run && !word));
        word = run;
    }
    (words, chars)
}

pub fn layout_changed(editor: bool, preview: bool) {
    // A hidden pane can retain a selection. Count only a visible pane,
    // including when resizing changes split mode into a single column.
    if PANES.replace((editor, preview)) != (editor, preview) {
        // Returning from preview-only must restore an existing source selection
        // when the preview pane has no selection of its own.
        let preview_selected =
            APP.with_borrow(|s| s.as_ref().is_some_and(|a| a.preview_selection.is_some()));
        schedule(preview && (!editor || (PREVIEW.get() && preview_selected)));
    }
    if COUNT.get().is_some() {
        display();
    }
}

fn display() {
    let Some(w) = APP.with_borrow(|s| s.as_ref().map(|a| a.window)) else {
        return;
    };
    let (line, col) = POSITION.get().unwrap_or((1, 1));
    let coords = format!("行 {line}，列 {col}");
    if let Some((words, chars)) = COUNT.get() {
        if unsafe { IsWindowVisible(w.stats).as_bool() } {
            repaint::text(w.stats, &format!("选中 {words} 字  ·  {chars} 字符"));
        } else {
            repaint::text(w.cursor, &format!("{words} 字 · {chars} 字符"));
            return;
        }
    }
    repaint::text(w.cursor, &coords);
}

pub fn schedule(preview: bool) {
    let Some(host) = App::host() else { return };
    PREVIEW.set(preview);
    GENERATION.set(GENERATION.get().wrapping_add(1));
    unsafe {
        SetTimer(Some(host), COUNT_TIMER, 90, None);
    }
}

pub fn measure() {
    let generation = GENERATION.get();
    let queued = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        if PREVIEW.get() && a.show_preview {
            let selection = a.preview_selection?;
            let layout = a.layout.clone();
            let (start, end) = selection.bounds();
            let rows = &a.visible_rows;
            let first = rows.partition_point(|&i| i < start.row);
            let last = rows.partition_point(|&i| i <= end.row);
            let rows = rows[first..last].to_vec();
            a.worker.perform(move |_| {
                let selected = crate::preview_selection::preview_text(
                    &layout,
                    &rows,
                    Some(selection),
                    usize::MAX,
                );
                crate::worker::Response::Counted(
                    generation,
                    selected.filter(|s| !s.is_empty()).map(|s| counts(&s)),
                )
            });
        } else if a.show_editor {
            let selected = editor::selected_text(a.window.editor)?;
            if selected.len() < 65536 {
                return Some(Some(counts(&selected)));
            }
            a.worker.perform(move |_| {
                crate::worker::Response::Counted(generation, Some(counts(&selected)))
            });
        } else {
            return None;
        }
        Some(None)
    });
    match queued {
        None => counted(generation, None),
        Some(Some(count)) => counted(generation, Some(count)),
        Some(None) => {}
    }
}

pub fn counted(generation: u64, result: Option<(usize, usize)>) {
    // A slow large selection must never replace a newer or cleared count.
    if generation != GENERATION.get() || COUNT.replace(result) == result {
        return;
    }
    display();
    if result.is_none()
        && let Some(host) = App::host()
    {
        if let Some(stats) = APP.with_borrow(|s| s.as_ref().map(|a| a.window.stats)) {
            repaint::text(stats, "");
        }
        sample(host);
    }
}

pub fn sample(host: HWND) {
    if COUNT.get().is_some() {
        return;
    }
    let Some(stats) = APP.with_borrow(|s| s.as_ref().map(|a| a.window.stats)) else {
        return;
    };
    unsafe {
        if IsIconic(host).as_bool() || !IsWindowVisible(stats).as_bool() {
            PREVIOUS.set(None);
            return;
        }
        let process = GetCurrentProcess();
        let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        if GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user).is_err() {
            return;
        }
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        let time = ticks(kernel) + ticks(user);
        let now = Instant::now();
        let cpu = if let Some((last, prev)) = PREVIOUS.replace(Some((now, time))) {
            let elapsed = now.duration_since(last).as_secs_f64();
            let percent = time.saturating_sub(prev) as f64
                / 100000.0
                / elapsed
                / f64::from(GetActiveProcessorCount(u16::MAX).max(1));
            format!("{:.1}%", percent.min(100.))
        } else {
            "—".to_owned()
        };
        let mut info = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let size = info.cb;
        if K32GetProcessMemoryInfo(process, &mut info, size).as_bool() {
            repaint::text(
                stats,
                &format!(
                    "CPU {cpu}   ·   内存 {:.1} MiB",
                    info.WorkingSetSize as f64 / 1048576.
                ),
            );
        }
    }
}

pub fn help(id: usize) {
    let Some((host, path)) = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        Some((a.window.host, a.diagnostics.path.clone()))
    }) else {
        return;
    };
    if id == 825 {
        let body=wide(format!("WIMD   v{}   ·   原生 Rust 版\n\nWindows x64 Markdown 编辑与实时预览\n\n状态栏每秒采样当前窗口所属进程。CPU 按全部逻辑处理器归一化，内存为进程工作集，不包含独立子进程。",env!("CARGO_PKG_VERSION")).as_ref());
        unsafe {
            MessageBoxW(
                Some(host),
                PCWSTR(body.as_ptr()),
                w!("关于 WIMD"),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    } else if let Some(dir) = path.and_then(|p| p.parent().map(PathBuf::from)) {
        let result = std::env::var_os("SystemRoot").and_then(|r| {
            std::process::Command::new(PathBuf::from(r).join("explorer.exe"))
                .arg(dir)
                .spawn()
                .ok()
        });
        if result.is_none() {
            app::status("无法打开日志文件夹。");
        }
    } else {
        app::status("本次运行没有可用的日志文件夹。");
    }
}

pub(super) fn widths(area: &Geometry, total: i32) -> [i32; 4] {
    let coords = area.scale(150).min(total / 2);
    let available = total - coords;
    let pair = area.scale(380);
    let stats = area.scale(224);
    // Reserve space for both labels before introducing CPU/memory. A separate
    // threshold made the path disappear again while widening the window.
    let resources = if available >= pair + stats { stats } else { 0 };
    let space = available - resources;
    let info = if space >= pair {
        space * 46 / 100
    } else {
        space
    };
    [info, space - info, resources, coords]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_counts_unicode_and_crlf() {
        assert_eq!(counts("中文 Rust 42!\r\n🙂"), (4, 12));
        assert_eq!(counts("𠀀A  B"), (3, 5));
        assert_eq!(counts("  \t"), (0, 3));
    }
    #[test]
    fn wider_footer_never_hides_a_visible_field() {
        for dpi in [96, 120, 144, 192] {
            let area = Geometry {
                width: 0,
                height: 0,
                dpi,
            };
            let mut previous = [0; 4];
            for width in 0..=area.scale(1920) {
                let fields = widths(&area, width);
                assert_eq!(fields.iter().sum::<i32>(), width);
                for (old, new) in previous.into_iter().zip(fields) {
                    assert!(new >= 0 && (old == 0 || new > 0), "{dpi} dpi, {width} px");
                }
                previous = fields;
            }
            assert!(previous.iter().all(|v| *v > 0));
        }
    }
}
