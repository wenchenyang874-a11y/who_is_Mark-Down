use super::*;
use windows::Win32::{
    Foundation::FILETIME,
    System::{ProcessStatus::*, Threading::*},
};
pub const TIMER: usize = 905;
thread_local! {
 static PREVIOUS:std::cell::Cell<Option<(Instant,u64)>>=const{std::cell::Cell::new(None)};
 static POSITION:std::cell::Cell<Option<(usize,usize)>>=const{std::cell::Cell::new(None)};
}
pub fn cursor() {
    let Some(w) = APP.with_borrow(|s| s.as_ref().map(|a| a.window)) else {
        return;
    };
    let pos = editor::selection(w.editor).caret;
    let line = editor::call(w.editor, editor::SCI_LINEFROMPOSITION, pos, 0) as usize + 1;
    // SCI_GETCOLUMN accounts for tabs and multi-byte source characters.
    let col = editor::call(w.editor, 2129, pos, 0) as usize + 1;
    if POSITION.replace(Some((line, col))) != Some((line, col)) {
        repaint::text(w.cursor, &format!("行 {line}，列 {col}"));
    }
}

pub fn sample(host: HWND) {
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
