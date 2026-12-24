use super::*;
use std::os::windows::ffi::OsStringExt;
use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
pub const QUICK: usize = 840;
pub const HTML: usize = 841;
pub const STATS: usize = 842;
pub const DUP: usize = 843;
pub const DELETE_LINE: usize = 844;
pub const UP_LINE: usize = 845;
pub const DOWN_LINE: usize = 846;

pub fn line(id: usize) {
    let Some(w) = app::editing_window() else {
        return;
    };
    let ed = w.editor;
    if !editor::single_selection(ed) || editor::composing(ed) {
        return;
    }
    // Keep each line command native so Scintilla owns the undo record and EOL mode.
    let msg = match id {
        DUP => 2404,
        DELETE_LINE => 2338,
        UP_LINE => 2620,
        DOWN_LINE => 2621,
        _ => return,
    };
    editor::call(ed, msg, 0, 0);
    unsafe {
        let _ = SetFocus(Some(ed));
    }
}

pub enum Reply {
    Drop(PathBuf, Option<bool>),
    Stats(u64, usize, usize),
    Export(ResultText),
}
pub type ResultText = std::result::Result<usize, String>;
pub fn background(task: impl FnOnce() -> Reply + Send + 'static) {
    APP.with_borrow(|s| {
        if let Some(a) = s.as_ref().filter(|a| a.can_search()) {
            a.worker
                .perform(move |_| worker::Response::Productivity(task()));
        }
    });
}
pub fn drop_files(value: WPARAM) {
    let drop = HDROP(value.0 as _);
    let path = unsafe {
        let count = DragQueryFileW(drop, u32::MAX, None);
        let path = if count == 1 {
            let n = DragQueryFileW(drop, 0, None) as usize;
            let mut buf = vec![0; n + 1];
            (n > 0 && DragQueryFileW(drop, 0, Some(&mut buf)) as usize == n)
                .then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
        } else {
            None
        };
        DragFinish(drop);
        path
    };
    let Some(path) = path else {
        app::status("请一次拖入一个 Markdown 文件或文件夹。");
        return;
    };
    // A dropped path may be slow or offline. Only inspect it on the worker.
    background(move || {
        let kind = path.metadata().ok().and_then(|m| {
            if m.is_dir() {
                Some(true)
            } else if m.is_file() && navigation::is_markdown(&path) {
                Some(false)
            } else {
                None
            }
        });
        Reply::Drop(path, kind)
    });
}
pub fn statistics() {
    let Some((ed, rev)) = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        Some((a.window.editor, a.revision))
    }) else {
        return;
    };
    let source = app::source_snapshot(ed);
    background(move || {
        let (words, chars) = footer::counts(&source);
        Reply::Stats(rev, words, chars)
    });
}
pub fn finish(reply: Reply) {
    let Some((host, revision)) = APP.with_borrow(|s| {
        let a = s.as_ref().filter(|a| a.can_search())?;
        Some((a.window.host, a.revision))
    }) else {
        return;
    };
    match reply {
        Reply::Drop(path, Some(true)) => sidebar::start_workspace(path),
        Reply::Drop(path, Some(false)) => app::request(Intent::Open(path, None)),
        Reply::Drop(_, None) => app::status("无法打开，请拖入可访问的 Markdown 文件或文件夹。"),
        Reply::Stats(rev, words, chars) => {
            if rev != revision {
                app::status("文档已变化，请重新统计。");
                return;
            }
            let text = wide(OsStr::new(&format!(
                "Markdown 源码\n\n字数　{words}\n字符　{chars}（不含换行）\n预计阅读　{} 分钟\n\n按每分钟 300 字估算",
                words.div_ceil(300)
            )));
            unsafe {
                MessageBoxW(Some(host), PCWSTR(text.as_ptr()), w!("文档统计"), MB_OK);
            }
        }
        Reply::Export(Ok(0)) => app::status("HTML 已导出。"),
        Reply::Export(Ok(n)) => {
            app::status(&format!("HTML 已导出，{n} 处图片无法嵌入，已保留说明。"))
        }
        Reply::Export(Err(e)) => app::status(&e),
    }
}
