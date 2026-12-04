use std::{cell::RefCell, collections::HashMap, path::PathBuf};

use serde_json::json;
use wimd_markdown::{BlockContent, Layout};
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::InvalidateRect,
        UI::{Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};

use crate::{
    CLOSE_TIMER, PARSE_TIMER, Window,
    diagnostics::Diagnostics,
    dialog,
    document::{Failure, FileVersion},
    editor, layout,
    preview::Preview,
    settings::{Mode, Settings},
    wide,
    worker::{Response, Worker},
};

thread_local! {
    pub static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub struct App {
    pub window: Window,
    pub diagnostics: Diagnostics,
    pub worker: Worker,
    pub renderer: Option<Preview>,
    pub layout: Layout,
    pub preview_start: usize,
    pub revision: u64,
    pub drawn_revision: Option<u64>,
    pub parsed_revision: Option<u64>,
    pub settings: Settings,
    pub narrow_preview: bool,
    pub show_editor: bool,
    pub show_preview: bool,
    pub suppress_scroll: bool,
    pub editor_line: usize,
    pub wheel_remainder: i32,
    pub images: HashMap<String, Option<crate::images::Pixels>>,
    image_epoch: u64,
    image_loading: bool,
    options_origin: Settings,
    options_touched: bool,
    root: Option<PathBuf>,
    saved: Option<FileVersion>,
    pending_save: Option<SaveRequest>,
    saving_old_revision: Option<String>,
    active_open: Option<OpenRequest>,
    queued_open: Option<OpenRequest>,
    latest_open: Option<u64>,
    next_operation: u64,
    setting_text: bool,
    closing: bool,
    exporting: bool,
}

pub enum Intent {
    New,
    Open(PathBuf),
    Close,
}

struct OpenRequest {
    operation: u64,
    revision: u64,
    path: PathBuf,
}
struct SaveRequest {
    operation: u64,
    revision: u64,
    snapshot: String,
    after: Option<Intent>,
}

impl App {
    pub fn new(window: Window, diagnostics: Diagnostics, root: Option<PathBuf>) -> Self {
        let worker = Worker::new(window.host, diagnostics.log.clone());
        if let Some(root) = &root {
            worker.load_settings(root.clone());
        }
        Self {
            window,
            diagnostics,
            worker,
            renderer: None,
            layout: Layout::default(),
            preview_start: 0,
            revision: 0,
            drawn_revision: None,
            parsed_revision: None,
            settings: Settings::default(),
            narrow_preview: false,
            show_editor: true,
            show_preview: true,
            suppress_scroll: false,
            editor_line: 0,
            wheel_remainder: 0,
            images: HashMap::new(),
            image_epoch: 0,
            image_loading: false,
            options_origin: Settings::default(),
            options_touched: false,
            root,
            saved: None,
            pending_save: None,
            saving_old_revision: None,
            active_open: None,
            queued_open: None,
            latest_open: None,
            next_operation: 0,
            setting_text: false,
            closing: false,
            exporting: false,
        }
    }

    fn operation(&mut self) -> u64 {
        self.next_operation += 1;
        self.next_operation
    }

    pub fn ready_for_input(&self) {
        self.diagnostics
            .log
            .event("input_message_loop_ready", json!({}));
    }

    pub fn host() -> Option<HWND> {
        APP.with_borrow(|slot| slot.as_ref().map(|app| app.window.host))
    }
}

pub fn set_mode(mode: Mode) {
    let host = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        app.settings.mode = mode;
        app.options_touched = true;
        app.diagnostics
            .log
            .event("view_mode", json!({"mode": mode.key()}));
        Some(app.window.host)
    });
    if let Some(host) = host {
        layout(host);
        submit_preview();
    }
}

pub fn mark_layout_changed() {
    APP.with_borrow_mut(|slot| {
        if let Some(app) = slot.as_mut() {
            app.options_touched = true;
        }
    });
}

fn state_allows_edits() -> bool {
    APP.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|app| !app.closing && app.pending_save.is_none())
    })
}

pub fn command_open() {
    if !state_allows_edits() {
        status("正在保存，请稍候。");
        return;
    }
    let Some(host) = App::host() else { return };
    match dialog::file(host, false, false) {
        Ok(Some(path)) => request(Intent::Open(path)),
        Err(code) => dialog_failure(code),
        Ok(None) => (),
    }
}

pub fn request(intent: Intent) {
    if !state_allows_edits() {
        status("正在保存或退出，请稍候。");
        return;
    }
    if dirty() {
        let Some(host) = App::host() else { return };
        let result = unsafe {
            MessageBoxW(
                Some(host),
                w!("当前文档有未保存的修改。\n是否保存后继续？"),
                w!("保存修改"),
                MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON3,
            )
        };
        match result {
            IDYES => save(false, Some(intent)),
            IDNO => perform(intent),
            _ => (),
        }
    } else {
        perform(intent);
    }
}

fn perform(intent: Intent) {
    match intent {
        Intent::New => {
            cancel_open();
            apply_text("", None);
            status("已新建文档。");
        }
        Intent::Open(path) => open(path),
        Intent::Close => close(),
    }
}

pub fn open(path: PathBuf) {
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else { return };
        let operation = app.operation();
        let request = OpenRequest {
            operation,
            revision: app.revision,
            path,
        };
        app.latest_open = Some(operation);
        app.diagnostics
            .log
            .event("open_requested", json!({"operation": operation}));
        if app.active_open.is_some() {
            app.queued_open = Some(request);
        } else {
            app.worker.open(operation, request.path.clone());
            app.active_open = Some(request);
        }
    });
    status("正在打开文档…");
}

fn cancel_open() {
    APP.with_borrow_mut(|slot| {
        if let Some(app) = slot.as_mut() {
            app.latest_open = None;
            app.queued_open = None;
        }
    });
}

pub fn save(as_new: bool, after: Option<Intent>) {
    if !state_allows_edits() {
        status("已有保存操作在运行。");
        return;
    }
    let Some((editor, host, saved)) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        Some((app.window.editor, app.window.host, app.saved.clone()))
    }) else {
        return;
    };
    let choose = as_new || saved.is_none();
    let target = if choose {
        match dialog::file(host, true, false) {
            Ok(Some(path)) => path,
            Err(code) => {
                dialog_failure(code);
                return;
            }
            Ok(None) => return,
        }
    } else {
        saved.as_ref().unwrap().path.clone()
    };
    let snapshot = editor::snapshot(editor);
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else { return };
        let operation = app.operation();
        // Opening and saving target the same host document. A load that
        // finishes after a save starts must never replace that document.
        app.latest_open = None;
        app.queued_open = None;
        app.diagnostics.log.event(
            "save_requested",
            json!({"operation": operation, "revision": app.revision}),
        );
        app.worker
            .save(operation, target, snapshot.clone(), saved, choose);
        app.pending_save = Some(SaveRequest {
            operation,
            revision: app.revision,
            snapshot,
            after,
        });
    });
    status("正在保存…");
}

fn dirty() -> bool {
    let Some((editor, previous)) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        Some((app.window.editor, app.saving_old_revision.clone()))
    }) else {
        return false;
    };
    match previous {
        Some(saved) => editor::snapshot(editor) != saved,
        None => editor::is_dirty(editor),
    }
}

fn apply_text(text: &str, saved: Option<FileVersion>) {
    let Some(editor) = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        app.setting_text = true;
        app.suppress_scroll = true;
        app.revision += 1;
        app.saved = saved;
        app.image_epoch += 1;
        app.images.clear();
        if let Some(renderer) = app.renderer.as_mut() {
            renderer.drop_images();
        }
        app.saving_old_revision = None;
        app.layout = Layout::default();
        app.preview_start = 0;
        app.parsed_revision = None;
        app.drawn_revision = None;
        Some(app.window.editor)
    }) else {
        return;
    };
    editor::set_text(editor, text);
    APP.with_borrow_mut(|slot| {
        if let Some(app) = slot.as_mut() {
            app.setting_text = false;
            app.suppress_scroll = false;
            app.editor_line = 0;
            app.diagnostics
                .log
                .event("editor_document_applied", json!({}));
        }
    });
    refresh_title();
    submit_preview();
    invalidate_preview();
}

pub fn edited() {
    let changed = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.setting_text {
            return None;
        }
        app.revision += 1;
        Some(app.window.host)
    });
    if let Some(host) = changed {
        unsafe {
            SetTimer(Some(host), PARSE_TIMER, 85, None);
        }
        refresh_title();
    }
}

pub fn submit_preview() {
    let requested = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        if !app.show_preview || app.closing || app.parsed_revision == Some(app.revision) {
            return None;
        }
        Some((app.window.editor, app.revision))
    });
    if let Some((editor, revision)) = requested {
        let text = editor::snapshot(editor);
        APP.with_borrow(|slot| {
            if let Some(app) = slot.as_ref() {
                app.diagnostics.log.event(
                    "preview_requested",
                    json!({"revision": revision, "bytes": text.len()}),
                );
                app.worker.submit(revision, text);
            }
        });
    }
}

pub fn receive_work() {
    loop {
        let Some(reply) = APP.with_borrow(|slot| {
            slot.as_ref()
                .and_then(|app| app.worker.receiver.try_recv().ok())
        }) else {
            return;
        };
        match reply {
            Response::Parsed {
                revision,
                layout,
                elapsed_ms,
            } => {
                let redraw = APP.with_borrow_mut(|slot| {
                    let Some(app) = slot.as_mut() else { return false };
                    if app.revision != revision || app.closing {
                        app.diagnostics.log.event("preview_superseded", json!({"revision": revision}));
                        return false;
                    }
                    let anchor = app.layout.blocks.get(app.preview_start).map_or(app.editor_line, |block| block.source.start_line);
                    app.preview_start = layout.row_at_line(anchor);
                    app.diagnostics.log.event("markdown_parsed", json!({"revision": revision, "blocks": layout.blocks.len(), "parse_ms": elapsed_ms}));
                    app.parsed_revision = Some(revision);
                    app.layout = layout;
                    app.show_preview
                });
                if redraw {
                    invalidate_preview();
                    queue_images();
                }
            }
            Response::Loaded(operation, loaded) => {
                let current = APP.with_borrow_mut(|slot| {
                    let app = slot.as_mut()?;
                    let request = app.active_open.take()?;
                    if let Some(next) = app.queued_open.take() {
                        app.worker.open(next.operation, next.path.clone());
                        app.active_open = Some(next);
                    }
                    if app.latest_open != Some(operation) || app.closing {
                        return None;
                    }
                    app.latest_open = None;
                    Some(request.revision == app.revision)
                });
                match (current, loaded) {
                    (Some(true), Ok(value)) => {
                        apply_text(&value.text, Some(value.version));
                        status("文档已打开。");
                    }
                    (Some(true), Err(error)) => report("打开失败", operation, &error),
                    (Some(false), _) => status("打开期间文档已有新的编辑，保留当前内容。"),
                    (None, _) => (),
                }
            }
            Response::Saved(operation, result) => saved(operation, result),
            Response::SettingsLoaded(result) => match result {
                Ok((value, fallback)) => {
                    let apply = APP.with_borrow_mut(|slot| {
                        let app = slot.as_mut()?;
                        app.options_origin = value;
                        if fallback {
                            app.diagnostics.log.event("settings_fallback", json!({}));
                        }
                        if app.options_touched || app.closing {
                            return None;
                        }
                        app.settings = value;
                        Some(app.window.host)
                    });
                    if let Some(host) = apply {
                        crate::restore_dimensions(host, value);
                        set_view_after_restore(host);
                    }
                }
                Err(error) => report("无法读取窗口设置", 0, &error),
            },
            Response::SettingsSaved(result) => {
                if let Err(error) = result {
                    report("窗口设置保存失败", 0, &error);
                }
                finish_close();
            }
            Response::LogExported(result) => {
                APP.with_borrow_mut(|slot| {
                    if let Some(app) = slot.as_mut() {
                        app.exporting = false;
                    }
                });
                match result {
                    Ok(()) => status("本次诊断日志已导出。"),
                    Err(error) => report("诊断导出失败", 0, &error),
                }
            }
            Response::Images(epoch, images) => {
                let redraw = APP.with_borrow_mut(|slot| {
                    let Some(app) = slot.as_mut() else {
                        return false;
                    };
                    app.image_loading = false;
                    if epoch != app.image_epoch {
                        return false;
                    }
                    let decoded = images.iter().filter(|(_, image)| image.is_some()).count();
                    app.diagnostics.log.event(
                        "local_images_completed",
                        json!({"decoded": decoded, "failed": images.len()-decoded}),
                    );
                    app.images.extend(images);
                    app.show_preview
                });
                if redraw {
                    invalidate_preview();
                }
                queue_images();
            }
        }
    }
}

fn set_view_after_restore(host: HWND) {
    layout(host);
    if APP.with_borrow(|slot| slot.as_ref().is_some_and(|app| app.show_preview)) {
        submit_preview();
    } else {
        APP.with_borrow(|slot| {
            if let Some(app) = slot.as_ref() {
                app.diagnostics
                    .log
                    .event("startup_summary", json!({"preview": "deferred"}));
            }
        });
    }
}

fn saved(operation: u64, result: Result<FileVersion, Failure>) {
    let pending = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.pending_save.as_ref()?.operation != operation {
            return None;
        }
        app.pending_save.take()
    });
    let Some(pending) = pending else { return };
    let version = match result {
        Ok(version) => version,
        Err(error) => {
            report("保存失败", operation, &error);
            return;
        }
    };
    let Some((editor, current)) = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        let current = pending.revision == app.revision;
        if app.saved.as_ref().and_then(|old| old.path.parent()) != version.path.parent() {
            app.image_epoch += 1;
            app.images.clear();
            if let Some(renderer) = app.renderer.as_mut() {
                renderer.drop_images();
            }
        }
        app.saved = Some(version);
        app.saving_old_revision = (!current).then_some(pending.snapshot);
        app.diagnostics.log.event(
            "save_completed",
            json!({"operation": operation, "current": current}),
        );
        Some((app.window.editor, current))
    }) else {
        return;
    };
    if current {
        editor::mark_saved(editor);
    }
    status(if current {
        "已保存。"
    } else {
        "已保存先前版本，保留之后的修改。"
    });
    refresh_title();
    queue_images();
    if current && let Some(intent) = pending.after {
        perform(intent);
    }
}

fn close() {
    cancel_open();
    let pending = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        let host = app.window.host;
        app.closing = true;
        if let Some(root) = app.root.clone() {
            let placement = crate::normal_dimensions(host);
            if let Some((width, height)) = placement {
                app.settings.width = width;
                app.settings.height = height;
            }
            if app.settings != app.options_origin {
                app.worker
                    .save_settings(root, app.options_origin, app.settings);
                unsafe {
                    SetTimer(Some(host), CLOSE_TIMER, 2000, None);
                }
                return Some(true);
            }
        }
        Some(false)
    });
    if pending == Some(true) {
        status("正在保存窗口设置…");
    } else {
        finish_close();
    }
}

pub fn finish_close() {
    if let Some(host) = App::host() {
        APP.with_borrow(|slot| {
            if let Some(app) = slot.as_ref() {
                app.diagnostics.log.event("window_closed", json!({}));
            }
        });
        unsafe {
            let _ = DestroyWindow(host);
        }
    }
}

pub fn export_log() {
    let available = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        if app.exporting || app.diagnostics.log.failed() {
            return None;
        }
        app.diagnostics.path.clone()
    });
    let Some(source) = available else {
        status("当前日志不可用或正在导出。");
        return;
    };
    let Some(host) = App::host() else { return };
    match dialog::file(host, true, true) {
        Ok(Some(target)) => {
            APP.with_borrow_mut(|slot| {
                if let Some(app) = slot.as_mut() {
                    app.exporting = true;
                    app.worker.export_log(source, target);
                }
            });
            status("正在导出诊断日志…");
        }
        Err(code) => dialog_failure(code),
        Ok(None) => (),
    }
}

pub fn editor_scrolled() {
    let Some(editor) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        if app.suppress_scroll || !app.show_editor {
            return None;
        }
        Some(app.window.editor)
    }) else {
        return;
    };
    let line = editor::first_source_line(editor);
    let moved = APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return false;
        };
        if app.editor_line == line {
            return false;
        }
        app.editor_line = line;
        if !app.show_preview || app.parsed_revision != Some(app.revision) {
            return false;
        }
        let row = app.layout.row_at_line(line);
        if row == app.preview_start {
            return false;
        }
        app.preview_start = row;
        app.diagnostics
            .log
            .event("editor_scroll_mapped", json!({"line": line, "row": row}));
        true
    });
    if moved {
        invalidate_preview();
        queue_images();
    }
}

pub fn wheel(delta: i16) {
    let target = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        app.wheel_remainder += i32::from(delta);
        let ticks = app.wheel_remainder / 120;
        app.wheel_remainder %= 120;
        if ticks == 0 {
            return None;
        }
        let maximum = app.layout.blocks.len().saturating_sub(1);
        let row = app
            .preview_start
            .saturating_add_signed(-3 * ticks as isize)
            .min(maximum);
        if row == app.preview_start {
            return None;
        }
        app.preview_start = row;
        let line = app.layout.blocks.get(row)?.source.start_line;
        if app.parsed_revision != Some(app.revision) {
            return None;
        }
        app.diagnostics
            .log
            .event("preview_scroll_mapped", json!({"line": line, "row": row}));
        app.suppress_scroll = true;
        Some((app.window.editor, line))
    });
    if let Some((editor, line)) = target {
        editor::scroll_to_source(editor, line);
        let actual = editor::first_source_line(editor);
        APP.with_borrow_mut(|slot| {
            if let Some(app) = slot.as_mut() {
                app.editor_line = actual;
                app.suppress_scroll = false;
            }
        });
    }
    invalidate_preview();
    queue_images();
}

fn queue_images() {
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else { return };
        if app.image_loading || !app.show_preview || app.closing {
            return;
        }
        let Some(root) = app
            .saved
            .as_ref()
            .and_then(|saved| saved.path.parent())
            .map(|root| root.to_owned())
        else {
            return;
        };
        let mut visible = Vec::new();
        for block in app.layout.blocks.iter().skip(app.preview_start).take(18) {
            if let BlockContent::Image { destination, .. } = &block.content
                && !visible.contains(destination)
            {
                visible.push(destination.clone());
                if visible.len() == 6 {
                    break;
                }
            }
        }
        app.images.retain(|key, _| visible.contains(key));
        visible.retain(|key| !app.images.contains_key(key));
        if visible.is_empty() {
            return;
        }
        app.image_loading = true;
        app.worker.load_images(app.image_epoch, root, visible);
    });
}

pub fn focus_current() {
    let target = APP.with_borrow(|slot| {
        slot.as_ref().map(|app| {
            if app.show_editor {
                app.window.editor
            } else {
                app.window.preview
            }
        })
    });
    if let Some(target) = target {
        unsafe {
            let _ = SetFocus(Some(target));
        }
    }
}

pub fn invalidate_preview() {
    let preview = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window.preview));
    if let Some(preview) = preview {
        unsafe {
            let _ = InvalidateRect(Some(preview), None, false);
        }
    }
}

pub fn refresh_title() {
    let dirty = dirty();
    let Some((host, title)) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        let name = app
            .saved
            .as_ref()
            .and_then(|file| file.path.file_name())
            .map_or_else(|| "未命名".into(), |name| name.to_string_lossy());
        Some((
            app.window.host,
            format!(
                "{name}{} - WIMD 原生便携原型",
                if dirty { " *" } else { "" }
            ),
        ))
    }) else {
        return;
    };
    text(host, &title);
}

pub fn status(value: &str) {
    let label = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window.status));
    if let Some(label) = label {
        text(label, value);
    }
}

fn text(hwnd: HWND, value: &str) {
    let units = wide(value.as_ref());
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(units.as_ptr()));
    }
}

fn report(title: &str, operation: u64, failure: &Failure) {
    APP.with_borrow(|slot| {
        if let Some(app) = slot.as_ref() {
            app.diagnostics.log.event("operation_failed", json!({"operation": operation, "phase": failure.phase,
                "kind": format!("{:?}", failure.error.kind()), "os_error": failure.error.raw_os_error(),
                "cleanup_error": failure.cleanup_error}));
        }
    });
    let reason = if failure.conflict() {
        "文件已在外部修改，当前内容保留，可另存为。".to_string()
    } else {
        format!("{}，阶段 {}。", failure.error, failure.phase)
    };
    status(&format!("{title}（操作 {operation:04X}） · {reason}"));
}

fn dialog_failure(code: u32) {
    APP.with_borrow(|slot| {
        if let Some(app) = slot.as_ref() {
            app.diagnostics
                .log
                .event("dialog_failed", json!({"code": code}));
        }
    });
    status(&format!("无法打开文件对话框（{code:08X}）。"));
}
