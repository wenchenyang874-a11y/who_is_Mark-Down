use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::json;
use wimd_markdown::{BlockContent, Graphic, Layout};
use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        UI::{Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
    },
    core::w,
};

use crate::{
    CLOSE_TIMER, PARSE_TIMER, Window,
    appearance::{self, Appearance},
    appearance_window, background,
    diagnostics::Diagnostics,
    dialog,
    document::{Failure, FileVersion},
    editing, editor, find_bar, images, layout,
    preview::{CodeHover, CodeRail, Frame, Interaction, Preview},
    preview_actions,
    preview_assets::Assets,
    preview_selection::{self, Position, Selection},
    repaint::text,
    settings::{Mode, PictureWindow, Settings, SidebarMode},
    sidebar, viewer,
    worker::{Response, Worker},
};

thread_local! {
    pub static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub(crate) mod jump;
#[path = "picture_scroll.rs"]
mod picture_scroll;
pub use picture_scroll::SCROLL_TIMER;
pub const PREVIEW_SCROLL_STEPS: usize = 64;
const PREVIEW_DEFAULT_ROW_EXTENT: f32 = 34.0;
pub const CODE_HOVER_TIMER: usize = 1;
pub const CODE_COPY_TIMER: usize = 2;

pub struct App {
    pub window: Window,
    pub find: find_bar::State,
    pub diagnostics: Diagnostics,
    pub worker: Worker,
    pub renderer: Option<Preview>,
    pub layout: Arc<Layout>,
    editor_headings: Vec<wimd_markdown::Heading>,
    history: jump::History,
    pub preview_start: usize,
    pub preview_offset: f32,
    preview_extents: HashMap<usize, f32>,
    picture_scroll: picture_scroll::Scroll,
    pub preview_size_key: (u32, i32),
    pub preview_height: f32,
    pub preview_fits: bool,
    pub visible_rows: Vec<usize>,
    pub folded: HashSet<String>,
    pub details: HashSet<usize>,
    pub preview_frame: Frame,
    pub revision: u64,
    pub drawn_revision: Option<u64>,
    pub layout_reuse_revision: Option<u64>,
    pub parsed_revision: Option<u64>,
    pub settings: Settings,

    pub appearance: Appearance,
    pub background_image: Option<images::Pixels>,
    pub background_revision: u64,
    pub appearance_paint: Option<(&'static str, Option<u64>, std::time::Instant)>,
    pub narrow_preview: bool,
    pub sidebar_overlay: bool,
    pub drawn_blocks: usize,
    pub drawn_graphics: usize,
    pub drawn_pending: usize,
    pub show_editor: bool,
    pub show_preview: bool,
    pub suppress_scroll: bool,
    pub editor_line: usize,
    caret_line: Option<usize>,
    pub assets: Assets,
    originals: images::Originals,
    picture_copy: Option<(u64, u64)>,
    pub image_revision: u64,
    pub code_offsets: HashMap<usize, f32>,
    pub code_hover: CodeHover,
    pub code_copied: HashMap<usize, Instant>,
    pub code_drag: Option<(CodeRail, f32)>,
    pub preview_selection: Option<Selection>,
    pub preview_keyboard: Option<usize>,
    preview_drag: Option<(Position, f32, f32)>,
    pub source_click: Option<(u64, f32, f32)>,
    image_epoch: u64,
    options_origin: Settings,
    options_touched: bool,
    picture_window_touched: bool,
    root: Option<PathBuf>,
    pub(crate) saved: Option<FileVersion>,
    pending_fragment: Option<String>,
    pending_reader: bool,
    pending_save: Option<SaveRequest>,
    recovered_draft: bool,
    restart_source: Option<(PathBuf, std::fs::File)>,
    source_cache: Option<Arc<String>>,
    source_styles: Option<Rc<crate::source_style::Viewport>>,
    draft_active: bool,
    draft_jobs: usize,
    draft_timer: bool,
    saving_old_revision: Option<Arc<String>>,
    active_open: Option<OpenRequest>,
    queued_open: Option<OpenRequest>,
    latest_open: Option<u64>,
    next_operation: u64,
    setting_text: bool,
    closing: bool,
    exporting: bool,
    pub(crate) html_exporting: bool,
    pdf_export: Option<(u64, Arc<AtomicBool>)>,
    file_epoch: u64,
    external_pending: bool,
    direct_load: Option<(u64, images::SaveFormat, u64, u64)>,
    direct_save: Option<u64>,
    workspace_busy: bool,
    external_reported: Option<u64>,
    recent_writes: usize,
    settings_pending: Option<Settings>,
    options_loaded: bool,
    appearance_ready: bool,
    appearance_pending: Option<(u64, bool)>,
}

pub enum Intent {
    New,
    Open(PathBuf, Option<PathBuf>),
    Link(PathBuf, String),
    History(jump::Direction),
    Reload(PathBuf),
    Close,
}

struct OpenRequest {
    operation: u64,
    revision: u64,
    path: PathBuf,
    boundary: Option<PathBuf>,
    restore_view: Option<editor::View>,
    fragment: Option<String>,
    travel: Option<jump::Direction>,
}
struct SaveRequest {
    operation: u64,
    revision: u64,
    snapshot: String,
    after: Option<Intent>,
}

impl App {
    pub(crate) fn chapters(&self) -> Option<&[wimd_markdown::Heading]> {
        if self.parsed_revision == Some(self.revision) {
            Some(self.layout.headings())
        } else {
            self.source_styles
                .as_ref()
                .map(|_| self.editor_headings.as_slice())
        }
    }

    pub fn new(window: Window, diagnostics: Diagnostics, root: Option<PathBuf>) -> Self {
        let appearance_ready = root.is_none();
        let worker = Worker::new(window.host, diagnostics.log.clone());
        if let Some(root) = &root {
            worker.load_settings(root.clone());
            worker.recent(root.clone(), None, false);
        }
        Self {
            window,
            find: find_bar::State::default(),
            diagnostics,
            worker,
            renderer: None,
            layout: Arc::default(),
            editor_headings: Vec::new(),
            history: jump::History::default(),
            preview_start: 0,
            preview_offset: 0.0,
            preview_extents: HashMap::new(),
            picture_scroll: Default::default(),
            preview_size_key: (0, 0),
            preview_height: 1.0,
            preview_fits: false,
            visible_rows: Vec::new(),
            folded: HashSet::new(),
            details: HashSet::new(),
            preview_frame: Frame::default(),
            revision: 0,
            drawn_revision: None,
            layout_reuse_revision: None,
            parsed_revision: None,
            settings: Settings::default(),

            appearance: Appearance::default(),
            background_image: None,
            background_revision: 0,
            appearance_paint: None,
            narrow_preview: false,
            sidebar_overlay: false,
            drawn_blocks: 0,
            drawn_graphics: 0,
            drawn_pending: 0,
            show_editor: true,
            show_preview: true,
            suppress_scroll: false,
            editor_line: 0,
            caret_line: None,
            assets: Assets::default(),
            originals: images::Originals::default(),
            picture_copy: None,
            image_revision: 0,
            code_offsets: HashMap::new(),
            code_hover: CodeHover::default(),
            code_copied: HashMap::new(),
            code_drag: None,
            preview_selection: None,
            preview_keyboard: None,
            preview_drag: None,
            source_click: None,
            image_epoch: 0,
            options_origin: Settings::default(),
            options_touched: false,
            picture_window_touched: false,
            root,
            saved: None,
            pending_fragment: None,
            pending_reader: false,
            pending_save: None,
            recovered_draft: false,
            restart_source: None,
            source_cache: None,
            source_styles: None,
            draft_active: false,
            draft_jobs: 0,
            draft_timer: false,
            saving_old_revision: None,
            active_open: None,
            queued_open: None,
            latest_open: None,
            next_operation: 0,
            setting_text: false,
            closing: false,
            exporting: false,
            html_exporting: false,
            pdf_export: None,
            file_epoch: 0,
            external_pending: false,
            direct_load: None,
            direct_save: None,
            workspace_busy: false,
            external_reported: None,
            recent_writes: 0,
            settings_pending: None,
            options_loaded: appearance_ready,
            appearance_ready,
            appearance_pending: None,
        }
    }

    fn draft_job(&mut self, job: crate::draft::Job) {
        if self.worker.drafts.send(job).is_ok() {
            self.draft_jobs += 1;
        }
    }
    fn retire_restart(&mut self) {
        if let Some((path, lock)) = self.restart_source.take() {
            self.draft_job(crate::draft::Job::Retire(path, lock));
        }
    }
    fn clear_draft(&mut self) {
        self.retire_restart();
        if self.draft_timer {
            unsafe {
                let _ = KillTimer(Some(self.window.host), crate::draft::TIMER);
            }
            self.draft_timer = false;
        }
        if self.draft_active {
            self.draft_active = false;
            self.draft_job(crate::draft::Job::Clear);
        }
    }
    fn schedule_draft(&mut self) {
        if self.root.is_some() && !self.closing && !self.draft_timer {
            // Do not reset on each key: continuous typing also needs checkpoints.
            self.draft_timer = unsafe {
                SetTimer(
                    Some(self.window.host),
                    crate::draft::TIMER,
                    crate::draft::INTERVAL,
                    None,
                )
            } != 0;
        }
    }
    // Serialize confirmations and the close-time update. A late worker must
    // never overwrite a newer file override or the final window dimensions.
    pub(crate) fn persist_settings(&mut self) {
        if self.settings_pending.is_some() {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let mut next = self.options_origin.clone();
        if self.closing {
            next = self.settings.clone();
        } else {
            next.open_mode = self.settings.open_mode;
            next.bindings.clone_from(&self.settings.bindings);
            next.image_dir.clone_from(&self.settings.image_dir);
            next.reading.clone_from(&self.settings.reading);
            next.startup_updates = self.settings.startup_updates;
            next.auto_reload = self.settings.auto_reload;
            next.file_reload.clone_from(&self.settings.file_reload);
            next.number_style = self.settings.number_style;
            next.file_styles.clone_from(&self.settings.file_styles);
        }
        if next != self.options_origin {
            self.worker
                .save_settings(root, self.options_origin.clone(), next.clone());
            self.settings_pending = Some(next);
        }
    }
    pub fn numbering(&self) -> (u8, Option<String>, Option<u8>) {
        let key = self
            .saved
            .as_ref()
            .map(|f| f.path.to_string_lossy().into_owned());
        let style = key
            .as_ref()
            .and_then(|k| self.settings.file_styles.get(k))
            .copied();
        (self.settings.number_style, key, style)
    }
    pub fn effective_number_style(&self) -> u8 {
        self.saved
            .as_ref()
            .and_then(|file| {
                self.settings
                    .file_styles
                    .get(file.path.to_string_lossy().as_ref())
            })
            .copied()
            .unwrap_or(self.settings.number_style)
    }

    pub(crate) fn operation(&mut self) -> u64 {
        self.next_operation += 1;
        self.next_operation
    }

    fn visible_anchor(&self, model_row: usize) -> usize {
        let rank = self.visible_rows.partition_point(|row| *row <= model_row);
        self.visible_rows
            .get(rank.saturating_sub(1))
            .copied()
            .unwrap_or(0)
    }

    fn update_preview_rows(&mut self) {
        self.visible_rows = self
            .layout
            .visible_rows_with_details(&self.folded, &self.details);
        self.picture_scroll
            .rebuild(&self.visible_rows, &self.layout);
        let anchor = self.visible_anchor(self.preview_start);
        if anchor != self.preview_start {
            self.preview_offset = 0.0;
        }
        self.preview_start = anchor;
        self.preview_extents.clear();
        self.preview_fits = false;
        self.assets.replan();
        self.preview_frame = Frame::default();
        self.preview_keyboard = None;
    }

    fn preview_rank(&self) -> usize {
        self.visible_rows
            .partition_point(|&row| row < self.preview_start)
            .min(self.visible_rows.len().saturating_sub(1))
    }

    fn preview_extent(&self, rank: usize) -> f32 {
        let row = self.visible_rows[rank];
        self.preview_extents.get(&row).copied().unwrap_or_else(|| {
            match &self.layout.blocks()[row].content {
                BlockContent::Graphic {
                    graphic: Graphic::Math { .. },
                    ..
                } => 82.0,
                BlockContent::Graphic { .. } => 218.0,
                BlockContent::Code { .. } => 110.0,
                _ => PREVIEW_DEFAULT_ROW_EXTENT,
            }
        })
    }

    fn last_preview_offset(&self) -> f32 {
        self.visible_rows
            .last()
            .and_then(|row| self.preview_extents.get(row))
            .map_or(0.0, |&extent| {
                (extent - self.preview_height + crate::preview::VERTICAL_SPACE)
                    .clamp(0.0, (extent - 1.0).max(0.0))
            })
    }

    pub fn preview_scroll_state(&self) -> (usize, usize, usize) {
        let page = if self.picture_scroll.has_pictures() {
            self.preview_grip_page()
        } else {
            self.drawn_blocks.max(1) * PREVIEW_SCROLL_STEPS
        };
        let Some(last) = self.visible_rows.len().checked_sub(1) else {
            return (0, 0, page);
        };
        if self.preview_fits && self.preview_start == 0 && self.preview_offset == 0.0 {
            return (0, 0, page);
        }
        let rank = self.preview_rank();
        let fraction = |offset: f32, rank: usize| {
            let units = self.picture_scroll.span(rank);
            (units as f32 * offset / self.preview_extent(rank))
                .round()
                .clamp(0.0, (units - 1) as f32) as usize
        };
        let start = self.picture_scroll.base(rank) + fraction(self.preview_offset, rank);
        let maximum = self.picture_scroll.base(last) + fraction(self.last_preview_offset(), last);
        (start.min(maximum), maximum, page)
    }

    pub fn preview_grip_page(&self) -> usize {
        // A frame can contain one tall block or many short ones. Using its
        // block count as the grip size makes the grip pulse as those blocks
        // enter and leave the viewport. Estimate the page in the same logical
        // row units as the rail, using viewport height and the nominal row
        // extent. For weighted picture rows, page steps also use this estimate.
        // A single tall block (for example, a long code block) occupies only
        // one logical row. Its measured extent gives the true viewport share.
        let (extent, units) = if self.visible_rows.len() == 1 {
            (self.preview_extent(0), self.picture_scroll.span(0))
        } else {
            (PREVIEW_DEFAULT_ROW_EXTENT, PREVIEW_SCROLL_STEPS)
        };
        let rows = self.preview_height / extent;
        (rows * units as f32).round().max(1.0) as usize
    }

    pub fn record_preview_geometry(&mut self, frame: &Frame) -> bool {
        self.preview_extents
            .extend(frame.row_extents.iter().copied());
        self.preview_fits = frame.content_fits;
        let Some(&first) = self.preview_extents.get(&self.preview_start) else {
            return false;
        };
        let clamped = self.preview_offset.min((first - 1.0).max(0.0));
        let changed = clamped != self.preview_offset;
        self.preview_offset = clamped;
        changed
    }

    pub fn update_preview_size(&mut self, width: u32, dpi: i32, height: f32) {
        self.preview_height = height;
        if self.preview_size_key != (width, dpi) {
            self.picture_scroll.motion = None;
            self.preview_size_key = (width, dpi);
            self.preview_extents.clear();
            self.preview_fits = false;
        }
    }

    pub fn first_frame_ready(&self) -> bool {
        self.appearance_ready
            && self.latest_open.is_none()
            && (self.saved.is_none()
                || !self.show_preview
                || self.parsed_revision == Some(self.revision))
    }

    pub fn ready_for_input(&self) {
        self.diagnostics
            .log
            .event("input_message_loop_ready", json!({}));
    }

    pub fn host() -> Option<HWND> {
        APP.with_borrow(|slot| slot.as_ref().map(|app| app.window.host))
    }

    pub fn exporting_pdf(&self) -> bool {
        self.pdf_export.is_some()
    }

    pub fn can_search(&self) -> bool {
        !self.closing && !self.setting_text
    }
}

pub fn editing_window() -> Option<Window> {
    let (window, mode, need_editor) = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if !app.can_search() {
            return None;
        }
        if !app.show_editor {
            app.narrow_preview = false;
        }
        Some((app.window, app.settings.mode, !app.show_editor))
    })?;
    if mode == Mode::Preview {
        set_mode(Mode::Split);
    } else if need_editor {
        layout(window.host);
    }
    Some(window)
}

pub fn toggle_formats() {
    let w = APP.with_borrow_mut(|s| {
        let a = s.as_mut()?;
        a.options_touched = true;
        a.settings.formats = !a.settings.formats;
        Some(a.window)
    });
    if let Some(w) = w {
        layout(w.host);
        focus_current();
    }
}

pub fn set_number_style(default: u8, key: Option<String>, current: Option<u8>) {
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            a.settings.number_style = default;
            if let Some(key) = key {
                if let Some(n) = current {
                    a.settings.file_styles.insert(key, n);
                } else {
                    a.settings.file_styles.remove(&key);
                }
            }
            a.options_touched = true;
            a.persist_settings();
            a.preview_fits = false;
            a.preview_extents.clear();
            a.preview_frame = Frame::default();
        }
    });
    invalidate_preview();
}

pub fn paste_image(input: images::Import) {
    let Some(w) = editing_window() else { return };
    let selection = editor::selection(w.editor);
    let started = APP.with_borrow_mut(|s| {
        let a = s.as_mut()?;
        let doc = a.saved.as_ref()?.path.clone();
        let op = a.operation();
        a.worker.import_image(
            op,
            a.revision,
            selection,
            doc,
            input,
            a.settings.image_dir.clone(),
        );
        Some(())
    });
    status(if started.is_some() {
        "正在粘贴图片…"
    } else {
        "请先保存文档，再粘贴图片。"
    });
}

pub fn insert_image() {
    let Some((w, doc, revision)) = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        Some((a.window, a.saved.as_ref()?.path.clone(), a.revision))
    }) else {
        status("请先保存文档，再插入本地图片。");
        return;
    };
    let selection = editor::selection(w.editor);
    match dialog::file(w.host, false, dialog::FileKind::Image) {
        Ok(Some(path)) => {
            APP.with_borrow_mut(|s| {
                if let Some(a) = s.as_mut() {
                    let op = a.operation();
                    a.worker.import_image(
                        op,
                        revision,
                        selection,
                        doc,
                        images::Import::File(path),
                        a.settings.image_dir.clone(),
                    );
                }
            });
            status("正在复制本地图片…");
        }
        Ok(None) => (),
        Err(code) => dialog_failure(code),
    }
}

pub fn format_editor(format: editing::Format) {
    let Some(window) = editing_window() else {
        return;
    };
    if editor::composing(window.editor) || !editor::single_selection(window.editor) {
        return;
    }
    let text = editor::snapshot(window.editor);
    if let Some(edit) = editing::format(&text, editor::selection(window.editor), format)
        && text[edit.range.clone()] != edit.text
    {
        editor::apply_edit(window.editor, &edit, false);
        APP.with_borrow(|slot| {
            if let Some(app) = slot.as_ref() {
                app.diagnostics.log.event(
                    "editor_format_applied",
                    json!({"format": format.key(), "revision": app.revision}),
                );
            }
        });
    }
    unsafe {
        let _ = SetFocus(Some(window.editor));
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
        crate::layout_window(host, crate::LayoutCause::Mode);
        submit_preview();
        queue_images();
    }
}

pub fn set_sidebar_mode(mode: SidebarMode) {
    if mode == SidebarMode::Recent {
        sync_recent();
    }
    let host = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        app.settings.sidebar = mode;
        app.settings.sidebar_visible = true;
        app.sidebar_overlay =
            crate::Geometry::of(app.window.host).is_some_and(|area| area.width < area.scale(900));
        app.options_touched = true;
        app.diagnostics
            .log
            .event("sidebar_mode", json!({"mode": mode.key()}));
        Some(app.window.host)
    });
    if let Some(host) = host {
        layout(host);
        // Evidence for the repaint scope: a same-size tab switch must leave
        // every toolbar button where it was and must not invalidate the band.
        let report = crate::placement::last();
        log_event(
            "sidebar_switch_layout",
            json!({"mode": mode.key(), "moved": report.moved, "band": report.band}),
        );
        if mode == SidebarMode::Outline {
            publish_outline();
            submit_preview();
        }
    }
}

pub fn toggle_sidebar() {
    let host = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        let area = crate::Geometry::of(app.window.host)?;
        let overlay = area.width < area.scale(900);
        let visible = if overlay {
            app.sidebar_overlay = !app.sidebar_overlay;
            app.sidebar_overlay
        } else {
            app.settings.sidebar_visible = !app.settings.sidebar_visible;
            app.options_touched = true;
            app.settings.sidebar_visible
        };
        app.diagnostics.log.event(
            "sidebar_visibility",
            json!({"overlay": overlay, "visible": visible}),
        );
        Some((
            app.window,
            visible,
            sidebar::width(&area, app.settings.sidebar_width),
        ))
    });
    if let Some((window, visible, width)) = host {
        crate::motion::sidebar(window, visible, width);
        crate::layout_window(window.host, crate::LayoutCause::Sidebar);
        publish_outline();
        submit_preview();
    }
}

pub fn resize_sidebar(host: HWND, width: i32) -> bool {
    let changed = APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return false;
        };
        if app.settings.sidebar_width == width {
            return false;
        }
        app.settings.sidebar_width = width;
        app.options_touched = true;
        true
    });
    if changed {
        layout(host);
    }
    changed
}

pub fn publish_outline() {
    APP.with_borrow(|slot| {
        let Some(app) = slot.as_ref() else {
            return;
        };
        if app.settings.sidebar == SidebarMode::Outline
            && app.parsed_revision == Some(app.revision)
            && unsafe { IsWindowVisible(app.window.sidebar.outline).as_bool() }
        {
            // A byte-only edit must not replace the viewport's current
            // chapter with the one at the first visible editor line.
            if sidebar::update_outline(app.revision, app.layout.headings()) {
                sidebar::follow(app.editor_line);
            }
        }
    });
}

pub fn command_workspace() {
    let Some(host) = App::host() else {
        return;
    };
    match dialog::folder(host) {
        Ok(Some(path)) => sidebar::start_workspace(path),
        Ok(None) => (),
        Err(error) => {
            APP.with_borrow(|slot| {
                if let Some(app) = slot.as_ref() {
                    app.diagnostics
                        .log
                        .event("folder_dialog_failed", json!({"hresult": error.code().0}));
                }
            });
            status("无法打开工作区文件夹选择窗口。");
        }
    }
}

pub fn scan_workspace(root: PathBuf, epoch: u64, node: Option<(usize, PathBuf)>) {
    APP.with_borrow(|slot| {
        if let Some(app) = slot.as_ref() {
            app.worker.scan_workspace(root, epoch, node);
        }
    });
}

pub fn new_window(document: Option<PathBuf>, boundary: Option<PathBuf>) {
    APP.with_borrow(|slot| {
        if let Some(app) = slot.as_ref() {
            app.worker.new_window(
                if crate::restart::active() {
                    None
                } else {
                    app.root.clone()
                },
                document,
                boundary,
            );
        }
    });
}

pub fn reload() {
    let path = APP.with_borrow(|slot| {
        slot.as_ref()
            .and_then(|app| app.saved.as_ref().map(|file| file.path.clone()))
    });
    if let Some(path) = path {
        request(Intent::Reload(path));
    } else {
        status("先保存文档，再重新加载。");
    }
}

pub fn toggle_startup_updates() {
    let enabled = APP.with_borrow_mut(|s| {
        let a = s.as_mut()?;
        if !a.options_loaded || a.root.is_none() || a.closing {
            return None;
        }
        a.settings.startup_updates = !a.settings.startup_updates;
        a.persist_settings();
        Some(a.settings.startup_updates)
    });
    status(match enabled {
        Some(true) => "已开启启动时检查更新，下次启动时检查 GitHub 正式版。",
        Some(false) => "已关闭启动时检查更新。",
        None => "窗口设置尚不可用。",
    });
}

pub fn sync_recent() {
    APP.with_borrow(|slot| {
        if let Some(app) = slot.as_ref().filter(|a| !a.closing)
            && let Some(root) = &app.root
        {
            app.worker.recent(root.clone(), None, false);
        }
    });
}

pub fn check_external() {
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return;
        };
        if app.external_pending
            || app.closing
            || app.pending_save.is_some()
            || app.latest_open.is_some()
        {
            return;
        }
        if let Some(file) = app.saved.clone() {
            app.external_pending = true;
            app.worker.check_external(app.file_epoch, file);
        }
    });
}

fn history_current(write: bool) -> bool {
    APP.with_borrow(|s| {
        s.as_ref()
            .is_some_and(|a| a.recent_writes <= usize::from(write))
    })
}

fn record_recent(path: PathBuf) {
    sidebar::active_document(Some(&path));
    sidebar::record_open(&path);
    APP.with_borrow_mut(|slot| {
        if let Some(app) = slot.as_mut()
            && let Some(root) = app.root.clone()
        {
            app.recent_writes += 1;
            app.worker.recent(root, Some(path), false);
        }
    });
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
            .is_some_and(|app| !app.closing && !app.workspace_busy && app.pending_save.is_none())
    })
}

pub fn command_open() {
    if !state_allows_edits() {
        status("正在保存，请稍候。");
        return;
    }
    let Some(host) = App::host() else { return };
    match dialog::file(host, false, dialog::FileKind::Markdown) {
        Ok(Some(path)) => request(Intent::Open(path, None)),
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
            jump::leave_document(None, None, None);
            apply_text("", None, None, None);
            status("已新建文档。");
        }
        Intent::Open(path, boundary) => open(path, boundary),
        Intent::Link(path, fragment) => load(path, None, false, Some(fragment), None),
        Intent::History(direction) => jump::open_target(direction),
        Intent::Reload(path) => load(path, None, true, None, None),
        Intent::Close => close(),
    }
}

pub fn open(path: PathBuf, boundary: Option<PathBuf>) {
    load(path, boundary, false, None, None);
}

fn load(
    path: PathBuf,
    boundary: Option<PathBuf>,
    restore: bool,
    fragment: Option<String>,
    travel: Option<jump::Direction>,
) {
    let saved_view = if restore {
        APP.with_borrow(|slot| slot.as_ref().map(|app| app.window.editor))
            .map(editor::view)
    } else {
        None
    };
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else { return };
        let operation = app.operation();
        let request = OpenRequest {
            operation,
            revision: app.revision,
            path,
            boundary,
            restore_view: saved_view,
            fragment,
            travel,
        };
        app.latest_open = Some(operation);
        app.diagnostics
            .log
            .event("open_requested", json!({"operation": operation}));
        if app.active_open.is_some() {
            app.queued_open = Some(request);
        } else {
            app.worker.open(
                operation,
                request.path.clone(),
                request.boundary.clone(),
                app.root.clone().filter(|_| !app.options_loaded),
            );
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
    crate::motion::clear_save(host);
    let choose = as_new || saved.is_none();
    let target = if choose {
        match dialog::file(host, true, dialog::FileKind::Markdown) {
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

pub(crate) fn dirty() -> bool {
    let Some((editor, previous, recovered)) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        Some((
            app.window.editor,
            app.saving_old_revision.clone(),
            app.recovered_draft,
        ))
    }) else {
        return false;
    };
    if recovered {
        return true;
    }
    match previous {
        Some(saved) => editor::length(editor) != saved.len() || editor::snapshot(editor) != *saved,
        None => editor::is_dirty(editor),
    }
}

fn remember_reading(closing: bool) {
    APP.with_borrow_mut(|s| {
        let Some(a) = s.as_mut() else { return };
        let Some(file) = a.saved.as_ref() else { return };
        if !a.options_loaded || a.root.is_none() {
            return;
        }
        let editor = a.window.editor;
        let line = if !a.show_editor && a.show_preview {
            a.layout
                .blocks()
                .get(a.preview_start)
                .map_or(a.editor_line, |b| b.source.start_line)
        } else {
            editor::first_source_line(editor)
        };
        a.settings
            .reading
            .remember(&file.path, line, editor::selection(editor).caret);
        // Close persists dimensions and the reading position in a single write.
        if !closing {
            a.persist_settings();
        }
    });
}

fn apply_text(
    text: &str,
    saved: Option<FileVersion>,
    restore_view: Option<editor::View>,
    fragment: Option<String>,
) {
    remember_reading(false);
    let opened = saved.as_ref().map(|file| file.path.clone());
    let Some(editor) = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        app.clear_draft();
        app.setting_text = true;
        app.suppress_scroll = true;
        app.source_cache = None;
        app.source_styles = None;
        app.revision += 1;
        app.saved = saved;
        app.caret_line = None;
        app.pending_fragment = fragment;
        app.file_epoch += 1;
        app.external_reported = None;
        app.image_epoch += 1;
        app.image_revision += 1;
        app.assets.reset();
        app.originals.clear();
        if let Some(renderer) = app.renderer.as_mut() {
            renderer.drop_images();
        }
        app.recovered_draft = false;
        app.saving_old_revision = None;
        app.layout = Arc::default();
        app.editor_headings.clear();
        app.history.pending = None;
        app.preview_start = 0;
        app.preview_offset = 0.0;
        app.preview_extents.clear();
        app.preview_fits = false;
        app.visible_rows.clear();
        app.picture_scroll = Default::default();
        app.folded.clear();
        app.details.clear();
        app.code_offsets.clear();
        app.code_hover = CodeHover::default();
        app.code_copied.clear();
        app.code_drag = None;
        app.preview_selection = None;
        app.preview_keyboard = None;
        app.preview_drag = None;
        app.preview_frame = Frame::default();
        app.parsed_revision = None;
        app.drawn_revision = None;
        Some(app.window.editor)
    }) else {
        return;
    };
    sidebar::reset_document();
    editor::set_text(editor, text);
    if let Some(view) = restore_view {
        editor::restore_view(editor, text, view, true);
    }
    let editor_line = editor::first_source_line(editor);
    let caret_line = editor::call(
        editor,
        editor::SCI_LINEFROMPOSITION,
        editor::selection(editor).caret,
        0,
    ) as usize;
    APP.with_borrow_mut(|slot| {
        if let Some(app) = slot.as_mut() {
            app.setting_text = false;
            app.suppress_scroll = false;
            app.editor_line = editor_line;
            // The first SCN_UPDATEUI can arrive after a preview scroll. Seed
            // both fresh and restored documents so a stationary caret never
            // pulls a newly scrolled viewport back to the beginning.
            app.caret_line = Some(caret_line);
            app.diagnostics
                .log
                .event("editor_document_applied", json!({}));
        }
    });
    refresh_title();
    crate::footer::cursor();
    find_bar::document_changed();
    if let Some(path) = opened {
        record_recent(path);
    } else {
        sidebar::active_document(None);
    }
    submit_preview();
    invalidate_preview();
}

pub fn edited() {
    let changed = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.setting_text {
            return None;
        }
        app.source_cache = None;
        app.source_styles = None;
        app.history.pending = None;
        app.revision += 1;
        app.schedule_draft();
        Some(app.window.host)
    });
    if let Some(host) = changed {
        unsafe {
            SetTimer(Some(host), PARSE_TIMER, 85, None);
        }
        // A save may have completed behind the caret. While typing use a
        // conservative marker; exact comparison runs on idle or before closing.
        if APP.with_borrow(|s| s.as_ref().is_some_and(|a| a.saving_old_revision.is_some())) {
            title_with_dirty(true);
        } else {
            refresh_title();
        }
        find_bar::document_changed();
    }
}

// Scintilla calls may deliver notifications. Never hold APP across the read.
pub fn source_snapshot(editor: HWND) -> Arc<String> {
    let (revision, cached) = APP.with_borrow(|s| {
        let a = s.as_ref().unwrap();
        (a.revision, a.source_cache.clone())
    });
    if let Some(text) = cached {
        return text;
    }
    let text = Arc::new(editor::snapshot(editor));
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut()
            && a.revision == revision
            && !a.setting_text
        {
            a.source_cache = Some(text.clone());
            a.diagnostics.log.event(
                "source_snapshot",
                json!({"revision":revision,"bytes":text.len()}),
            );
        }
    });
    text
}

pub fn style_source() {
    // Scintilla can send notifications during styling. Never retain the APP
    // borrow across a control message, including queries for wrapped lines.
    let Some((editor, styles)) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        if !app.show_editor || app.setting_text || app.closing {
            return None;
        }
        Some((app.window.editor, app.source_styles.clone()?))
    }) else {
        return;
    };
    styles.update(editor);
}

pub fn submit_preview() {
    let requested = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        let need_layout = app.show_preview
            || app.settings.sidebar == SidebarMode::Outline
            || app.pending_fragment.is_some()
            || app.pending_reader;
        if app.closing
            || app.parsed_revision == Some(app.revision)
            || (!need_layout && app.source_styles.is_some())
        {
            return None;
        }
        Some((app.window.editor, app.revision, need_layout))
    });
    if let Some((editor, revision, need_layout)) = requested {
        let text = source_snapshot(editor);
        APP.with_borrow(|slot| {
            if let Some(app) = slot.as_ref() {
                app.diagnostics.log.event(
                    if need_layout {
                        "preview_requested"
                    } else {
                        "source_style_requested"
                    },
                    json!({"revision": revision, "bytes": text.len()}),
                );
                app.worker.submit(revision, text, need_layout);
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
            Response::Productivity(reply) => {
                if matches!(reply, crate::productivity::Reply::Export(_)) {
                    APP.with_borrow_mut(|s| {
                        if let Some(a) = s.as_mut() {
                            a.html_exporting = false;
                        }
                    });
                    close_when_idle();
                }
                crate::productivity::finish(reply);
            }
            Response::Counted(generation, result) => crate::footer::counted(generation, result),
            Response::DraftSaved(epoch, result) => {
                APP.with_borrow_mut(|s| {
                    if let Some(a) = s.as_mut() {
                        a.draft_jobs = a.draft_jobs.saturating_sub(1);
                        // Ignore delayed acknowledgements for a previous document.
                        if epoch == Some(a.file_epoch) && a.draft_active {
                            if result.is_ok() {
                                a.retire_restart();
                            } else {
                                a.schedule_draft();
                            }
                        }
                        a.diagnostics.log.event(
                            "draft_write_done",
                            json!({"ok":result.is_ok(),"pending":a.draft_jobs}),
                        );
                    }
                });
                if result.is_err() {
                    status(if epoch.is_some() {
                        "无法更新恢复草稿，请手动保存文档。"
                    } else {
                        "恢复副本清理失败，旧副本可能仍然存在。"
                    });
                }
                close_when_idle();
            }
            Response::DraftFound(result) => match result {
                Ok(Some((lease, text))) if blank_for_recovery() => {
                    restore_draft(&text);
                    APP.with_borrow_mut(|s| {
                        if let Some(a) = s.as_mut() {
                            a.draft_active = true;
                            a.draft_job(crate::draft::Job::Adopt(lease));
                        }
                    });
                    status("已恢复异常退出前的草稿，请另存为。原文件保持不变。");
                }
                Err(_) => status("无法读取恢复目录，请检查权限。"),
                _ => {}
            },
            Response::Found(generation, revision, action, outcome) => {
                find_bar::complete(generation, revision, action, outcome)
            }
            Response::BackgroundSample(operation, result) => {
                appearance_window::sample_ready(operation, result.ok())
            }
            Response::ImageImported(revision, selection, doc, result) => {
                let target = APP.with_borrow(|s| {
                    let a = s.as_ref()?;
                    (a.can_search() && a.revision == revision && a.saved.as_ref()?.path == doc)
                        .then_some(a.window.editor)
                });
                match result {
                    Ok((file, text)) => {
                        if let Some(e) = target.filter(|e| {
                            editor::selection(*e) == selection
                                && editor::single_selection(*e)
                                && !editor::composing(*e)
                        }) {
                            let range = selection.range();
                            let pos = range.start + text.len();
                            if file.keep().is_ok() {
                                editor::apply_edit(
                                    e,
                                    &editing::Edit {
                                        range,
                                        text,
                                        selection: editing::Selection {
                                            anchor: pos,
                                            caret: pos,
                                        },
                                    },
                                    false,
                                );
                                status("已插入本地图片。");
                            } else {
                                status("图片保存失败。");
                            }
                        } else {
                            status("文档或选区已变化，已取消插入图片。");
                        }
                    }
                    Err(_) => status("无法插入图片，请检查格式、32 MB 大小限制与图片目录权限。"),
                }
            }
            Response::Parsed {
                revision,
                layout,
                editor_headings,
                styles,
                elapsed_ms,
            } => {
                let result = APP.with_borrow_mut(|slot| {
                    let app = slot.as_mut()?;
                    if app.revision != revision || app.closing {
                        app.diagnostics.log.event("preview_superseded", json!({"revision": revision}));
                        return None;
                    }
                    app.source_styles = Some(Rc::new(crate::source_style::Viewport::new(styles)));
                    app.editor_headings = editor_headings;
                    let Some(layout) = layout else {
                        app.diagnostics.log.event("source_styled", json!({"revision":revision,"parse_ms":elapsed_ms}));
                        return None;
                    };
                    let anchor = app.layout.blocks().get(app.preview_start).map_or(app.editor_line, |block| block.source.start_line);
                    app.preview_start = layout.row_at_line(anchor);
                    app.preview_offset = 0.0;
                    app.diagnostics.log.event("markdown_parsed", json!({"revision": revision, "blocks": layout.blocks().len(), "parse_ms": elapsed_ms}));
                    app.folded.retain(|anchor| layout.heading_for_anchor(anchor).is_some());
                    app.details.retain(|row| app.layout.blocks().get(*row).zip(layout.blocks().get(*row)).is_some_and(|(old, new)| old == new));
                    app.code_offsets.retain(|row, _| app.layout.blocks().get(*row).zip(layout.blocks().get(*row)).is_some_and(|(old, new)| old == new));
                    app.code_hover = CodeHover::default();
                    app.code_copied.clear();
                    app.code_drag = None;
                    app.parsed_revision = Some(revision);
                    app.preview_selection = None;
                    app.preview_keyboard = None;
                    app.preview_drag = None;
                    app.layout = Arc::new(layout);
                    app.update_preview_rows();
                    jump::apply_pending(app);
                    Some((app.show_preview, app.pending_fragment.take().map(|fragment| app.layout.line_for_fragment(&fragment))))
                });
                style_source();
                crate::quick_open::parsed();
                let Some((redraw, fragment)) = result else {
                    continue;
                };
                find_bar::parsed();
                match fragment {
                    Some(Some(line)) => {
                        navigate_to_heading(revision, line, "preview_document_link")
                    }
                    Some(None) => status("已打开文档，该文档中找不到链接的标题。"),
                    None => (),
                }
                if redraw {
                    invalidate_preview();
                    queue_images();
                }
                publish_outline();
                if fragment.is_none() {
                    editor_scrolled();
                }
                if APP.with_borrow_mut(|slot| {
                    slot.as_mut()
                        .is_some_and(|app| std::mem::take(&mut app.pending_reader))
                }) {
                    show_reader();
                }
            }
            Response::Loaded(operation, loaded, reading) => {
                let current = APP.with_borrow_mut(|slot| {
                    let app = slot.as_mut()?;
                    let request = app.active_open.take()?;
                    if let Some(next) = app.queued_open.take() {
                        app.worker.open(
                            next.operation,
                            next.path.clone(),
                            next.boundary.clone(),
                            app.root.clone().filter(|_| !app.options_loaded),
                        );
                        app.active_open = Some(next);
                    }
                    if app.latest_open != Some(operation) || app.closing {
                        return None;
                    }
                    app.latest_open = None;
                    Some((
                        request.revision == app.revision,
                        request.restore_view,
                        request.fragment,
                        request.boundary,
                        request.travel,
                    ))
                });
                match (current, loaded) {
                    (Some((true, restore_view, fragment, boundary, travel)), Ok(value)) => {
                        // Do not consume history until the existing stale-open,
                        // cancellation and unsaved-edit checks have all passed.
                        let destination = if restore_view.is_none() {
                            jump::leave_document(Some(&value.version.path), boundary, travel)
                        } else {
                            None
                        };
                        let restore_view = destination.as_ref().map(|p| p.view).or(restore_view);
                        // Only successful opens adopt the preference. F5 and automatic
                        // reloads carry an editor view and must not reset a manual switch.
                        if restore_view.is_none()
                            && let Some(host) = APP.with_borrow_mut(|s| {
                                let a = s.as_mut()?;
                                let mode = a.settings.open_mode?;
                                if mode == a.settings.mode {
                                    return None;
                                }
                                a.settings.mode = mode;
                                a.narrow_preview = false;
                                Some(a.window.host)
                            })
                        {
                            layout(host);
                        }
                        // Explicit navigation and update snapshots outrank bookmarks.
                        let restore_view = restore_view.or_else(|| {
                            if fragment.is_some() || crate::restart::pending() {
                                return None;
                            }
                            let (line, caret) = APP.with_borrow(|s| {
                                let a = s.as_ref()?;
                                if a.saved
                                    .as_ref()
                                    .is_some_and(|f| f.path == value.version.path)
                                {
                                    return Some((
                                        editor::first_source_line(a.window.editor),
                                        editor::selection(a.window.editor).caret,
                                    ));
                                }
                                a.settings.reading.get(&value.version.path).or(reading)
                            })?;
                            Some(editor::View::reading(line, caret))
                        });
                        apply_text(&value.text, Some(value.version), restore_view, fragment);
                        if let Some(place) = destination {
                            jump::loaded(place);
                        }
                        status("文档已打开。");
                    }
                    (Some((true, ..)), Err(error)) => {
                        sidebar::restore_recent_selection();
                        report("打开失败", operation, &error)
                    }
                    (Some((false, ..)), _) => status("打开期间文档已有新的编辑，保留当前内容。"),
                    (None, _) => (),
                }
            }
            Response::Saved(operation, result) => saved(operation, result),
            Response::SettingsLoaded(result) => match result {
                Ok((value, fallback)) => {
                    let apply = APP.with_borrow_mut(|slot| {
                        let app = slot.as_mut()?;
                        app.options_loaded = true;
                        app.options_origin = value.clone();
                        // Never contact GitHub before the saved opt-in is known.
                        // Session fan-out must not prompt once for every restored window.
                        app.settings.startup_updates = value.startup_updates;
                        app.settings.reading.clone_from(&value.reading);
                        if !app.closing
                            && !fallback
                            && value.startup_updates
                            && !crate::restart::pending()
                        {
                            // Creating an owned dialog can reenter the host. Wait for APP's
                            // mutable borrow to end before creating the hidden check window.
                            unsafe {
                                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                                    Some(app.window.host),
                                    crate::STARTUP_UPDATE,
                                    Default::default(),
                                    Default::default(),
                                );
                            }
                        }
                        if fallback {
                            app.diagnostics.log.event("settings_fallback", json!({}));
                        }
                        if !app.picture_window_touched {
                            app.settings.picture_window = value.picture_window;
                        }
                        if app.options_touched || app.closing {
                            return None;
                        }
                        app.settings = Settings {
                            picture_window: app.settings.picture_window,
                            ..value.clone()
                        };
                        // The file worker can finish before settings arrive.
                        if app.saved.is_some()
                            && let Some(mode) = value.open_mode
                        {
                            app.settings.mode = mode;
                        }
                        Some(app.window.host)
                    });
                    if let Some(host) = apply {
                        crate::keys::refresh();
                        crate::restore_dimensions(host, value);
                        set_view_after_restore(host);
                    }
                }
                Err(error) => {
                    APP.with_borrow_mut(|s| {
                        if let Some(a) = s.as_mut() {
                            a.options_loaded = true;
                        }
                    });
                    report("无法读取窗口设置", 0, &error);
                }
            },
            Response::SettingsSaved(result) => {
                APP.with_borrow_mut(|slot| {
                    if let Some(app) = slot.as_mut()
                        && let Some(saved) = app.settings_pending.take()
                        && result.is_ok()
                    {
                        app.options_origin = saved;
                        app.persist_settings();
                    }
                });
                if let Err(error) = result {
                    report("窗口设置保存失败", 0, &error);
                    if error.phase == "shortcut_conflict" {
                        status("快捷键已被其他窗口占用，设置未保存。请更换按键。");
                    }
                }
                close_when_idle();
            }
            Response::AppearanceLoaded(result) => {
                APP.with_borrow_mut(|slot| {
                    if let Some(app) = slot.as_mut() {
                        app.appearance_ready = true;
                    }
                });
                match result {
                    Ok(active) => {
                        log_event("appearance_loaded", json!({"fallback": active.fallback}));
                        apply_appearance(active.value, active.background, None, "startup", || {});
                    }
                    Err(error) => report("无法读取外观设置", 0, &error),
                }
            }
            Response::AppearanceSaved(operation, result) => {
                let active = APP.with_borrow_mut(|slot| {
                    let app = slot.as_mut()?;
                    let (_, close) = app.appearance_pending.filter(|(id, _)| *id == operation)?;
                    app.appearance_pending = None;
                    Some((close, app.closing))
                });
                if let Some((close, closing)) = active {
                    match result {
                        Ok(active) => {
                            log_event("appearance_saved", json!({"operation": operation}));
                            if !closing {
                                apply_appearance(
                                    active.value.clone(),
                                    active.background,
                                    Some(operation),
                                    "settings",
                                    || {
                                        if !close {
                                            appearance_window::completed(
                                                Ok(active.value.clone()),
                                                false,
                                            );
                                        }
                                    },
                                );
                                if close {
                                    appearance_window::completed(Ok(active.value), true);
                                }
                            }
                        }
                        Err(error) => {
                            log_event(
                                "appearance_save_failed",
                                json!({"operation": operation, "phase": error.phase, "os_error": error.error.raw_os_error(), "cleanup_error": error.cleanup_error}),
                            );
                            appearance_window::completed(Err(&error), false);
                        }
                    }
                }
                close_when_idle();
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
            Response::PdfExported(operation, result) => {
                let active = APP.with_borrow_mut(|slot| {
                    let Some(app) = slot.as_mut() else { return false };
                    if app.pdf_export.as_ref().is_none_or(|(id, _)| *id != operation) { return false; }
                    app.pdf_export = None;
                    app.diagnostics.log.event("pdf_export_finished", json!({"operation": operation, "ok": result.is_ok(), "phase": result.as_ref().err().map(|error| error.phase)}));
                    !app.closing
                });
                if active {
                    match result {
                        Ok(summary) if summary.missing_graphics == 0 => status("PDF 已导出。"),
                        Ok(summary) => status(&format!(
                            "PDF 已导出。{} 项资源使用文字占位。",
                            summary.missing_graphics
                        )),
                        Err(error) if error.phase == "pdf_cancelled" => status("已取消 PDF 导出。"),
                        Err(error) => report("PDF 导出失败", operation, &error),
                    }
                }
                close_when_idle();
            }
            Response::GraphicReady(epoch, graphic, image) => {
                let redraw = APP.with_borrow_mut(|slot| {
                    let Some(app) = slot.as_mut() else {
                        return false;
                    };
                    if epoch != app.image_epoch {
                        app.assets.finish(epoch, graphic, None, false);
                        return false;
                    }
                    if matches!(graphic, Graphic::Image(_)) {
                        app.diagnostics.log.event("local_images_completed", json!({"decoded": usize::from(image.is_some()), "failed": usize::from(image.is_none())}));
                    }
                    let pixels = image.map(|asset| {
                        if let Some(original) = asset.original {
                            app.originals.insert(graphic.clone(), original);
                        }
                        asset.pixels
                    });
                    let visible = app.assets.finish(epoch, graphic, pixels, true);
                    app.image_revision += 1;
                    app.show_preview && visible
                });
                if redraw {
                    invalidate_preview();
                }
                queue_images();
            }
            Response::PictureLoaded(operation, result) => {
                let direct = APP.with_borrow_mut(|s| {
                    let a = s.as_mut()?;
                    if a.direct_load?.0 != operation {
                        return None;
                    }
                    let (_, format, revision, epoch) = a.direct_load.take()?;
                    Some((
                        a.window.host,
                        format,
                        a.closing || a.revision != revision || a.image_epoch != epoch,
                    ))
                });
                if let Some((owner, format, closing)) = direct {
                    if closing {
                        continue;
                    }
                    let picture = match result {
                        Ok(p) => p,
                        Err(e) => {
                            report("读取图片失败", operation, &e);
                            continue;
                        }
                    };
                    let ext = match format {
                        images::SaveFormat::Png => "png",
                        images::SaveFormat::Html => "html",
                        images::SaveFormat::Original => {
                            let Some(ext) = picture.extension else {
                                status("无法确定原图格式，请选择 PNG。");
                                continue;
                            };
                            ext
                        }
                    };
                    match dialog::file(owner, true, dialog::FileKind::Picture(ext)) {
                        Ok(Some(target)) => {
                            let op = start_picture_save(picture, format, target);
                            APP.with_borrow_mut(|s| {
                                if let Some(a) = s.as_mut() {
                                    a.direct_save = op;
                                }
                            });
                            status("正在另存图片…");
                        }
                        Err(code) => dialog_failure(code),
                        _ => (),
                    }
                } else {
                    viewer::loaded(operation, result)
                }
            }
            Response::PictureCopied(operation, result) => complete_picture_copy(operation, result),
            Response::PictureSaved(operation, result) => {
                let direct = APP.with_borrow_mut(|s| {
                    s.as_mut()
                        .is_some_and(|a| a.direct_save.take_if(|v| *v == operation).is_some())
                });
                if direct {
                    match result {
                        Ok(()) => status("图片已保存。"),
                        Err(e) => report("保存图片失败", operation, &e),
                    }
                } else {
                    viewer::saved(operation, result);
                }
                close_when_idle();
            }
            Response::WorkspaceChanged(root, result) => {
                APP.with_borrow_mut(|s| {
                    if let Some(a) = s.as_mut() {
                        a.workspace_busy = false;
                    }
                });
                match result {
                    Ok(()) => {
                        sidebar::refresh_workspace(root);
                        status("工作区已更新。");
                    }
                    Err(error) => report(
                        "操作失败，请检查名称、权限和文件占用。当前文档及其目录受保护。",
                        0,
                        &error,
                    ),
                }
                close_when_idle();
            }
            Response::RecentRemoved(result) => {
                match result {
                    Ok(paths) => {
                        if history_current(true) {
                            sidebar::recent_received(paths);
                        }
                        status("已移除记录，磁盘文件保留。");
                    }
                    Err(e) => report("移除记录失败", 0, &e),
                }
                APP.with_borrow_mut(|s| {
                    if let Some(a) = s.as_mut() {
                        a.recent_writes = a.recent_writes.saturating_sub(1);
                    }
                });
                close_when_idle();
            }
            Response::WorkspaceRoot(epoch, listing) => sidebar::finish_root(epoch, listing),
            Response::WorkspaceNode(item, epoch, listing) => {
                sidebar::finish_node(item, epoch, listing)
            }
            Response::Recent(write, result) => {
                match result {
                    Ok(paths) => if history_current(write){sidebar::recent_received(paths)},
                    Err(error) => APP.with_borrow(|slot| if let Some(app) = slot.as_ref() {
                        app.diagnostics.log.event("recent_failed", json!({"phase": error.phase, "os_error": error.error.raw_os_error()}));
                    }),
                }
                if write {
                    APP.with_borrow_mut(|slot| {
                        if let Some(app) = slot.as_mut() {
                            app.recent_writes = app.recent_writes.saturating_sub(1);
                        }
                    });
                    close_when_idle();
                }
            }
            Response::ExternalCheck(epoch, changed) => {
                let show = APP.with_borrow_mut(|slot| {
                    let Some(app) = slot.as_mut() else {
                        return false;
                    };
                    app.external_pending = false;
                    if epoch != app.file_epoch
                        || app.pending_save.is_some()
                        || app.external_reported == changed
                        || app.closing
                        || app.latest_open.is_some()
                    {
                        return false;
                    }
                    app.external_reported = changed;
                    if changed.is_none() {
                        return false;
                    }
                    app.diagnostics
                        .log
                        .event("external_change_detected", json!({}));
                    true
                });
                if show {
                    external_change(epoch);
                }
            }
            Response::NewWindow(result) => match result {
                Ok(()) => status("已打开新窗口。"),
                Err(error) => report("打开新窗口失败", 0, &error),
            },
        }
    }
}

fn set_view_after_restore(host: HWND) {
    layout(host);
    publish_outline();
    submit_preview();
    if APP.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|app| !app.show_preview && app.settings.sidebar != SidebarMode::Outline)
    }) {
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
    let recent = version.path.clone();
    let Some((window, current)) = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        let current = pending.revision == app.revision;
        if app.saved.as_ref().and_then(|old| old.path.parent()) != version.path.parent() {
            app.image_epoch += 1;
            app.image_revision += 1;
            app.assets.reset();
            app.originals.clear();
            if let Some(renderer) = app.renderer.as_mut() {
                renderer.drop_images();
            }
        }
        let old_style = app.effective_number_style();
        app.history
            .saved_as(app.saved.as_ref().map(|s| &s.path), &version.path);
        app.saved = Some(version);
        if old_style != app.effective_number_style() {
            app.preview_fits = false;
            app.preview_extents.clear();
            app.preview_frame = Frame::default();
            crate::repaint::control(app.window.preview);
        }
        app.file_epoch += 1;
        app.external_reported = None;
        app.recovered_draft = false;
        if current {
            app.clear_draft();
        } else {
            app.schedule_draft();
        }
        app.saving_old_revision = (!current).then(|| Arc::new(pending.snapshot));
        app.diagnostics.log.event(
            "save_completed",
            json!({"operation": operation, "current": current}),
        );
        Some((app.window, current))
    }) else {
        return;
    };
    record_recent(recent);
    if current {
        editor::mark_saved(window.editor);
        if pending.after.is_none() {
            crate::motion::saved(window);
        }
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
    remember_reading(true);
    cancel_open();
    cancel_pdf();
    if let Some(placement) = viewer::placement() {
        remember_picture_window(placement);
    }
    let pending = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        let host = app.window.host;
        app.closing = true;
        app.clear_draft();
        if app.root.is_some() {
            let placement = crate::normal_dimensions(host);
            if let Some((width, height)) = placement {
                app.settings.width = width;
                app.settings.height = height;
            }
            app.persist_settings();
        }
        let pending = app.settings_pending.is_some()
            || app.appearance_pending.is_some()
            || app.draft_jobs > 0
            || app.recent_writes > 0
            || app.pdf_export.is_some()
            || app.html_exporting
            || app.direct_save.is_some()
            || app.workspace_busy
            || viewer::saving();
        if pending {
            unsafe {
                SetTimer(Some(host), CLOSE_TIMER, 2000, None);
            }
        }
        Some(pending)
    });
    if pending == Some(true) {
        status("正在完成关闭前的后台操作…");
    } else {
        finish_close();
    }
}

fn close_when_idle() {
    let closing = APP.with_borrow(|slot| {
        slot.as_ref().is_some_and(|app| {
            app.closing
                && app.settings_pending.is_none()
                && app.appearance_pending.is_none()
                && app.draft_jobs == 0
                && app.recent_writes == 0
                && app.pdf_export.is_none()
                && !app.html_exporting
                && app.direct_save.is_none()
                && !app.workspace_busy
                && !viewer::saving()
        })
    });
    if closing {
        finish_close();
    }
}

pub fn finish_close() {
    if viewer::saving()
        || APP.with_borrow(|slot| {
            slot.as_ref().is_some_and(|app| {
                app.direct_save.is_some() || app.workspace_busy || app.appearance_pending.is_some()
            })
        })
    {
        return;
    }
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

pub fn show_appearance() {
    let state = APP.with_borrow(|slot| {
        let app = slot.as_ref().filter(|app| !app.closing)?;
        Some((
            app.window.host,
            app.appearance_ready,
            app.appearance.clone(),
        ))
    });
    let Some((owner, ready, draft)) = state else {
        return;
    };
    if ready {
        if let Err(error) = appearance_window::show(owner, draft) {
            log_event(
                "appearance_window_failed",
                json!({"hresult": error.code().0}),
            );
            status("无法打开外观设置。");
        }
    } else {
        status("正在读取外观设置，请稍候。");
    }
}

pub fn request_appearance(
    draft: Appearance,
    background_edit: background::Edit,
    close: bool,
) -> bool {
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot
            .as_mut()
            .filter(|app| !app.closing && app.appearance_pending.is_none())
        else {
            return false;
        };
        let Some(root) = app.root.clone() else {
            return false;
        };
        let operation = app.operation();
        app.appearance_pending = Some((operation, close));
        app.diagnostics.log.event(
            "appearance_requested",
            json!({"operation": operation, "theme": draft.theme.key(), "close": close}),
        );
        app.worker.save_appearance(
            operation,
            root,
            app.appearance.clone(),
            draft,
            background_edit,
        );
        true
    })
}

/// The frozen draft is already being persisted. A subsequent Save or Cancel
/// can close on its success without starting a second write or undoing Apply.
pub fn close_after_appearance_save() {
    APP.with_borrow_mut(|slot| {
        if let Some((_, close)) = slot
            .as_mut()
            .and_then(|app| app.appearance_pending.as_mut())
        {
            *close = true;
        }
    });
}

pub fn system_appearance_changed() {
    if let Some(value) = APP.with_borrow(|slot| {
        slot.as_ref()
            .filter(|app| !app.closing)
            .map(|app| app.appearance.clone())
    }) {
        apply_appearance(value, background::Update::Keep, None, "system", || {});
    }
}

fn apply_appearance(
    value: Appearance,
    background: background::Update,
    operation: Option<u64>,
    cause: &'static str,
    finish_controls: impl FnOnce(),
) {
    let started = std::time::Instant::now();
    let palette = appearance::resolve(value.theme);
    let recolor = palette != appearance::current();
    let windows = [App::host(), appearance_window::window(), viewer::window()];
    // Retain the old frame before changing anything that a child can paint.
    // A delayed profile can arrive after the first-frame deadline. It must
    // retain the visible frame just like an interactive theme switch.
    let visible = windows[0].is_some_and(|host| unsafe { IsWindowVisible(host).as_bool() });
    let frame = if recolor && visible {
        crate::theme_frame::ThemeFrame::begin(windows, operation)
    } else {
        None
    };
    let work = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut().filter(|app| !app.closing)?;
        let editor_changed = app.appearance.editor != value.editor;
        let preview_changed = app.appearance.preview != value.preview || app.appearance.code != value.code;
        let mut background_changed = app.appearance.background != value.background;
        if let background::Update::Replace(image) = background {
            app.background_image = image;
            app.background_revision += 1;
            background_changed = true;
        }
        app.appearance = value;
        if preview_changed {
            app.preview_extents.clear();
            app.preview_fits = false;
            if let Some(renderer) = app.renderer.as_mut()
                && let Err(error) = renderer.set_font(&app.appearance.preview, &app.appearance.code) {
                app.diagnostics.log.event("appearance_preview_font_failed", json!({"operation": operation, "hresult": error.code().0}));
            }
            app.preview_frame = Frame::default();
        }
        if recolor || preview_changed || background_changed {
            app.appearance_paint = Some((if preview_changed { "font" } else if background_changed { "background" } else { "palette" }, operation, started));
        }
        let editor_font = editor_changed.then(|| app.appearance.editor.clone());
        if editor_changed { app.suppress_scroll = true; }
        app.diagnostics.log.event("appearance_applied", json!({"operation": operation, "cause": cause, "palette": palette.key(), "palette_changed": recolor, "editor_font_changed": editor_changed, "preview_font_changed": preview_changed, "background_changed": background_changed, "ms": started.elapsed().as_secs_f64() * 1000.0}));
        Some((app.window, editor_font, preview_changed || background_changed))
    });
    let Some((window, font, preview_changed)) = work else {
        return;
    };
    if let Some(font) = font {
        editor::set_font(window.editor, &font);
        let line = editor::first_source_line(window.editor);
        APP.with_borrow_mut(|slot| {
            if let Some(app) = slot.as_mut() {
                app.suppress_scroll = false;
                app.editor_line = line;
            }
        });
    }
    if recolor {
        appearance::activate(palette);
        crate::apply_window_palette(window);
        // Retained windows are redrawn exactly once in ThemeFrame::prepare.
        // Startup, minimized windows and capture failures use deferred paint.
        for hwnd in windows.into_iter().flatten() {
            if !frame.as_ref().is_some_and(|frame| frame.retains(hwnd)) {
                let _ = crate::repaint::palette(hwnd, false);
            }
        }
    } else if preview_changed {
        invalidate_preview();
    }
    crate::wallpaper::sync(window.host);
    // Finish the Apply button and settings status while the previous frame is held.
    finish_controls();
    if recolor {
        let update_captions = || {
            windows
                .into_iter()
                .flatten()
                .for_each(appearance::window_frame)
        };
        if let Some(frame) = frame {
            frame.present(operation, update_captions);
        } else {
            update_captions();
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
    match dialog::file(host, true, dialog::FileKind::Log) {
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

pub fn export_pdf() {
    let host = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        (!app.closing && app.pdf_export.is_none()).then_some(app.window.host)
    });
    let Some(host) = host else { return };
    let target = match dialog::file(host, true, dialog::FileKind::Pdf) {
        Ok(Some(target)) => target,
        Ok(None) => return,
        Err(code) => {
            dialog_failure(code);
            return;
        }
    };
    let started = APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return false;
        };
        if app.closing || app.pdf_export.is_some() {
            return false;
        }
        let operation = app.operation();
        let cancel = Arc::new(AtomicBool::new(false));
        let source = app.saved.as_ref().map(|file| file.path.clone());
        let snapshot = editor::snapshot(app.window.editor);
        app.pdf_export = Some((operation, cancel.clone()));
        app.worker.export_pdf(
            operation,
            crate::pdf::Export {
                target,
                source,
                snapshot,
            },
            cancel,
        );
        true
    });
    if started {
        status("正在导出 PDF，可从文件菜单取消。");
    }
}

pub fn cancel_pdf() {
    let pending = APP.with_borrow(|slot| {
        let Some((_, cancel)) = slot.as_ref().and_then(|app| app.pdf_export.as_ref()) else {
            return false;
        };
        cancel.store(true, Ordering::Relaxed);
        true
    });
    if pending {
        status("正在取消 PDF 导出…");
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
    let follow_line = editor::middle_source_line(editor);
    let caret = editor::call(
        editor,
        editor::SCI_LINEFROMPOSITION,
        editor::selection(editor).caret,
        0,
    ) as usize;
    let focused = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() } == editor;
    let moved = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if focused
            && app.caret_line != Some(caret)
            && app.show_preview
            && app.parsed_revision == Some(app.revision)
            && !app.visible_rows.is_empty()
        {
            app.caret_line = Some(caret);
            app.editor_line = line;
            if app.preview_fits && app.preview_start == 0 {
                return Some(false);
            }
            // Move only the preview. Wheel sync would move the editor back and
            // cause a second SCN_UPDATEUI when crossing the guard band.
            let row = app.visible_anchor(app.layout.row_at_line(caret));
            let mut rank = app.visible_rows.partition_point(|&r| r < row);
            let current = app.preview_rank();
            let h = app.preview_height;
            let mut y = -app.preview_offset;
            if rank >= current {
                for i in current..rank {
                    y += app.preview_extent(i);
                    if y > h {
                        break;
                    }
                }
            } else {
                y = -1.;
            }
            if (h * 0.25..=h * 0.75).contains(&y) {
                return Some(false);
            }
            let mut need = h * 0.5;
            while rank > 0 && need > 0. {
                rank -= 1;
                need -= app.preview_extent(rank);
            }
            let offset = (-need).max(0.);
            if app.preview_start == app.visible_rows[rank] && app.preview_offset == offset {
                return Some(false);
            }
            app.picture_scroll.motion = None;
            app.preview_start = app.visible_rows[rank];
            app.preview_offset = offset;
            app.preview_frame = Frame::default();
            app.diagnostics
                .log
                .event("caret_preview_follow", json!({"line":caret,"row":row}));
            return Some(true);
        }
        if app.editor_line == line {
            return None;
        }
        app.editor_line = line;
        if !app.show_preview || app.parsed_revision != Some(app.revision) {
            return Some(false);
        }
        let row = app.visible_anchor(app.layout.row_at_line(line));
        if row == app.preview_start {
            return Some(false);
        }
        app.follow_picture(row, 0.0);
        app.preview_start = row;
        app.preview_offset = 0.0;
        app.preview_frame = Frame::default();
        app.diagnostics
            .log
            .event("editor_scroll_mapped", json!({"line": line, "row": row}));
        Some(true)
    });
    if moved == Some(true) {
        invalidate_preview();
        queue_images();
    }
    if moved.is_some() {
        sidebar::follow(follow_line);
    }
}

pub fn navigate_heading(revision: u64, line: usize) {
    navigate_to_heading(revision, line, "outline_navigate");
}

pub fn reveal_match(row: usize) {
    let target = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        Some((
            app.revision,
            app.layout.blocks().get(row)?.source.start_line,
        ))
    });
    if let Some((revision, line)) = target {
        navigate_to_row(revision, line, "find_preview", Some(row));
    }
}

fn navigate_to_heading(revision: u64, line: usize, stage: &'static str) {
    let record = stage != "preview_document_link"
        && APP.with_borrow(|s| {
            s.as_ref()
                .is_some_and(|a| a.revision == revision && a.parsed_revision == Some(revision))
        });
    let previous = if record { jump::begin() } else { None };
    navigate_to_row(revision, line, stage, None);
    if record {
        jump::finish(previous);
    }
}
fn navigate_to_row(revision: u64, line: usize, stage: &'static str, row: Option<usize>) {
    let target = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.revision != revision || app.parsed_revision != Some(revision) {
            return None;
        }
        app.suppress_scroll = true;
        let previously_folded = app.folded.len();
        let move_caret = row.is_none();
        app.picture_scroll.motion = None;
        app.preview_start = row.unwrap_or_else(|| app.layout.row_at_line(line));
        app.preview_offset = 0.0;
        // For visible targets, keep measured row heights and the picture
        // scroll index. Rebuild only if a hidden ancestor must be opened.
        if app.visible_rows.binary_search(&app.preview_start).is_err() {
            app.layout.reveal(line, &mut app.folded);
            app.layout.reveal_details(app.preview_start, &mut app.details);
            app.update_preview_rows();
        } else {
            app.preview_frame = Frame::default();
            app.preview_keyboard = None;
        }
        app.diagnostics.log.event(
            stage,
            json!({"revision": revision, "line": line, "row": app.preview_start, "revealed": previously_folded - app.folded.len()}),
        );
        let overlay = app.sidebar_overlay;
        app.sidebar_overlay = false;
        Some((app.window, overlay, app.preview_start, move_caret))
    });
    let Some((window, overlay, row, heading)) = target else {
        status("当前文档的目录正在更新，请稍候。");
        return;
    };
    if overlay {
        layout(window.host);
        APP.with_borrow_mut(|slot| {
            if let Some(app) = slot.as_mut() {
                app.suppress_scroll = true;
            }
        });
    }
    if heading
        && let Ok(pos) = usize::try_from(editor::call(
            window.editor,
            editor::SCI_POSITIONFROMLINE,
            line,
            0,
        ))
    {
        editor::select(
            window.editor,
            editing::Selection {
                anchor: pos,
                caret: pos,
            },
        );
    }
    editor::scroll_to_source(window.editor, line);
    jump::sync_view(window.editor);
    let chapter = matches!(stage, "outline_navigate" | "quick_heading");
    let old = chapter.then(sidebar::chapter_marker).flatten();
    sidebar::follow(line);
    if overlay {
        focus_current();
    }
    if chapter {
        crate::motion::navigate(window, revision, line, row, old, stage == "quick_heading");
    }
    invalidate_preview();
    queue_images();
}

pub fn wheel(delta: i16) {
    move_preview(false, |app, origin, maximum| {
        let mut rank = origin;
        let mut offset = app.preview_offset - f32::from(delta) * 0.8;
        while offset < 0.0 && rank > 0 {
            rank -= 1;
            offset += app.preview_extent(rank);
        }
        while rank < maximum && offset >= app.preview_extent(rank) {
            offset -= app.preview_extent(rank);
            rank += 1;
        }
        (rank, offset.max(0.0))
    });
}

pub fn scroll_preview_units(units: usize) {
    move_preview(true, |app, _, maximum| {
        let rank = app.picture_scroll.rank(units, maximum);
        let offset = (units - app.picture_scroll.base(rank)) as f32 * app.preview_extent(rank)
            / app.picture_scroll.span(rank) as f32;
        (rank, offset)
    });
}

fn move_preview(rail: bool, position: impl FnOnce(&App, usize, usize) -> (usize, f32)) {
    let moved = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.parsed_revision != Some(app.revision) {
            return None;
        }
        if app.preview_fits && app.preview_offset == 0.0 {
            return None;
        }
        let maximum = app.visible_rows.len().checked_sub(1)?;
        let (position, offset) = position(app, app.preview_rank(), maximum);
        let limit = if position == maximum {
            app.last_preview_offset()
        } else {
            (app.preview_extent(position) - 1.0).max(0.0)
        };
        let offset = offset.min(limit);
        let row = app.visible_rows[position];
        let changed_row = row != app.preview_start;
        if !changed_row && offset == app.preview_offset {
            return None;
        }
        if rail {
            app.follow_picture(row, offset);
        } else {
            app.picture_scroll.motion = None;
        }
        app.preview_start = row;
        app.preview_offset = offset;
        app.preview_frame = Frame::default();
        let line = app.layout.blocks().get(row)?.source.start_line;
        app.diagnostics.log.event(
            "preview_scroll_mapped",
            json!({"line": line, "row": row, "offset_dip": offset}),
        );
        if !changed_row {
            return Some(None);
        }
        app.suppress_scroll = true;
        let follow = app
            .layout
            .blocks()
            .get(app.visible_rows[(position + app.drawn_blocks / 2).min(maximum)])
            .map_or(line, |block| block.source.start_line);
        Some(Some((app.window.editor, line, follow)))
    });
    let Some(target) = moved else { return };
    if let Some((editor, line, follow)) = target {
        editor::scroll_to_source(editor, line);
        let actual = editor::first_source_line(editor);
        APP.with_borrow_mut(|slot| {
            if let Some(app) = slot.as_mut() {
                app.editor_line = actual;
                app.suppress_scroll = false;
            }
        });
        sidebar::follow_preview(follow);
    }
    invalidate_preview();
    queue_images();
}

pub fn preview_target(x: f32, y: f32) -> Option<Interaction> {
    APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        if app.parsed_revision != Some(app.revision) {
            return None;
        }
        app.preview_frame.interaction_at(x, y)
    })
}

pub fn preview_click(x: f32, y: f32) {
    apply_preview_action(preview_target(x, y));
}

pub fn preview_context_menu(x: f32, y: f32, screen: POINT) {
    let source = jump::hit(x, y);
    let hit = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        (app.parsed_revision == Some(app.revision)).then_some(())?;
        Some((
            app.window.host,
            app.revision,
            app.preview_frame.picture_at(x, y).cloned(),
        ))
    });
    let Some((owner, revision, hit)) = hit else {
        return;
    };
    if hit.is_none() && source.is_none() {
        return;
    }
    let command = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        if let Some(hit) = &hit {
            let _ = AppendMenuW(menu, MF_STRING, 1, w!("查看图片"));
            let _ = AppendMenuW(menu, MF_STRING, 3, w!("复制图片"));
            if hit.link.is_some() {
                let _ = AppendMenuW(menu, MF_STRING, 2, w!("打开链接"));
            }
            viewer::append_save_items(menu);
        }
        if source.is_some() {
            if hit.is_some() {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            let _ = AppendMenuW(menu, MF_STRING, 4, w!("在源文中编辑\tAlt+单击"));
        }
        crate::command_menu::context(menu, owner, screen)
    };
    if !APP.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|app| !app.closing && app.revision == revision)
    }) {
        return;
    }
    if command == 4 {
        if let Some((revision, span)) = source {
            jump::edit_at(revision, span);
        }
        return;
    }
    let Some(hit) = hit else { return };
    match command {
        801..=803 => APP.with_borrow_mut(|s| {
            let Some(a) = s.as_mut() else { return };
            if a.direct_load.is_some() || a.direct_save.is_some() {
                return;
            }
            let op = a.operation();
            a.direct_load = Some((
                op,
                viewer::save_choice(command).unwrap(),
                a.revision,
                a.image_epoch,
            ));
            let root = a
                .saved
                .as_ref()
                .and_then(|f| f.path.parent())
                .map(PathBuf::from);
            let cached = a.originals.get(&hit.graphic);
            a.worker.load_picture(op, hit.graphic, root, cached);
        }),
        1 => open_picture(hit),
        3 => copy_picture(hit.graphic),
        2 => {
            if let Some(link) = hit.link {
                follow_preview_link(&link);
            }
        }
        _ => (),
    }
}

fn copy_picture(graphic: Graphic) {
    let started = APP.with_borrow_mut(|slot| {
        let Some(app) = slot
            .as_mut()
            .filter(|app| !app.closing && app.picture_copy.is_none())
        else {
            return false;
        };
        let root = app
            .saved
            .as_ref()
            .and_then(|file| file.path.parent())
            .map(PathBuf::from);
        let original = app.originals.get(&graphic);
        let operation = app.operation();
        app.picture_copy = Some((operation, app.image_epoch));
        app.diagnostics
            .log
            .event("picture_copy_requested", json!({"operation": operation}));
        app.worker.copy_picture(operation, graphic, root, original);
        true
    });
    if started {
        status("正在准备复制图片…");
    }
}

fn complete_picture_copy(operation: u64, result: Result<(Vec<u8>, bool), Failure>) {
    let target = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        let (_, epoch) = app.picture_copy.take()?;
        Some((app.window.host, !app.closing && app.image_epoch == epoch))
    });
    let Some((owner, current)) = target else {
        return;
    };
    if !current {
        log_event(
            "picture_copy_finished",
            json!({"operation": operation, "result": "stale"}),
        );
        return;
    }
    let (bytes, full_size) = match result {
        Ok(data) => data,
        Err(error) => {
            log_event(
                "picture_copy_finished",
                json!({"operation": operation, "result": error.phase, "os_error": error.error.raw_os_error()}),
            );
            status("无法准备图片，请查看诊断日志。");
            return;
        }
    };
    let start = std::time::Instant::now();
    let result = preview_actions::copy_picture(owner, &bytes);
    log_event(
        "picture_copy_finished",
        json!({"operation": operation, "result": if result.is_ok() { "ok" } else { "clipboard" }, "hresult": result.as_ref().err().map(|err| err.code().0), "bytes": bytes.len(), "full_size": full_size, "clipboard_ms": start.elapsed().as_secs_f64() * 1000.0}),
    );
    status(match (result.is_ok(), full_size) {
        (true, true) => "图片已复制。",
        (true, false) => "图片已复制（预览分辨率）。",
        (false, _) => "无法写入剪贴板，请重试。",
    });
}

fn open_picture(hit: crate::preview::PictureHit) {
    let graphic = hit.graphic.clone();
    let request = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.closing {
            return None;
        }
        let root = app
            .saved
            .as_ref()
            .and_then(|file| file.path.parent())
            .map(PathBuf::from);
        let original = app.originals.get(&graphic);
        let operation = app.operation();
        Some((
            app.window.host,
            app.settings.picture_window,
            app.revision,
            viewer::Request {
                operation,
                graphic,
                root,
                original,
            },
        ))
    });
    if let Some((owner, placement, revision, request)) = request
        && let Err(error) = viewer::show(owner, request, placement, (revision, hit))
    {
        log_event("picture_window_failed", json!({"hresult": error.code().0}));
        status("无法打开图片查看器。");
    }
}

pub fn remember_picture_window(placement: PictureWindow) {
    APP.with_borrow_mut(|slot| {
        if let Some(app) = slot.as_mut() && !app.closing
            && app.settings.picture_window != placement
        {
            app.settings.picture_window = placement;
            app.picture_window_touched = true;
            app.diagnostics.log.event("picture_window_placement_remembered", json!({
                "width": placement.width, "height": placement.height, "maximized": placement.maximized,
            }));
        }
    });
}

pub fn start_picture_load(request: viewer::Request) -> bool {
    APP.with_borrow(|slot| {
        let Some(app) = slot.as_ref().filter(|app| !app.closing) else {
            return false;
        };
        app.worker.load_picture(
            request.operation,
            request.graphic,
            request.root,
            request.original,
        );
        true
    })
}

pub fn start_picture_save(
    picture: Arc<images::Picture>,
    format: images::SaveFormat,
    target: PathBuf,
) -> Option<u64> {
    APP.with_borrow_mut(|slot| {
        let app = slot.as_mut().filter(|app| !app.closing)?;
        let operation = app.operation();
        app.worker.save_picture(operation, picture, format, target);
        Some(operation)
    })
}

pub fn log_event(event: &'static str, data: serde_json::Value) {
    APP.with_borrow(|slot| {
        if let Some(app) = slot.as_ref() {
            app.diagnostics.log.event(event, data);
        }
    });
}

fn apply_preview_action(action: Option<Interaction>) {
    match action {
        Some(Interaction::Task {
            marker,
            checked,
            bounds,
        }) => {
            let Some(w) = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window)) else {
                return;
            };
            let snapshot = source_snapshot(w.editor);
            if let Some((offset, value)) =
                wimd_markdown::task_replacement(&snapshot, marker, checked)
                && editor::replace_marker(w.editor, offset, value)
            {
                crate::motion::task(w, offset, bounds, !checked);
            }
        }
        Some(Interaction::Fold(anchor)) => {
            APP.with_borrow_mut(|slot| {
                let Some(app) = slot.as_mut() else { return };
                let collapsed = app.folded.insert(anchor.clone());
                if !collapsed {
                    app.folded.remove(&anchor);
                }
                app.update_preview_rows();
                app.diagnostics
                    .log
                    .event("preview_heading_fold", json!({"collapsed": collapsed}));
            });
            invalidate_preview();
            queue_images();
        }
        Some(Interaction::Link(destination)) => follow_preview_link(&destination),
        Some(Interaction::Picture(hit)) => open_picture(hit),
        Some(Interaction::Details(row)) => {
            APP.with_borrow_mut(|slot| {
                let Some(app) = slot.as_mut() else { return };
                if !app.details.remove(&row) {
                    app.details.insert(row);
                }
                app.diagnostics
                    .log
                    .event("preview_details_toggle", json!({"row": row}));
                app.update_preview_rows();
            });
            invalidate_preview();
            queue_images();
        }
        Some(Interaction::CopyCode(row)) => copy_preview_code(row),
        None => (),
    }
}

pub fn preview_begin_selection(x: f32, y: f32) -> bool {
    crate::footer::schedule(true);
    let captured = APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return false;
        };
        if app.parsed_revision != Some(app.revision) {
            return false;
        }
        app.preview_keyboard = None;
        app.preview_selection = None;
        if let Some(rail) = app.preview_frame.code_rail_at(x, y) {
            let grab = rail.grab(x);
            app.code_offsets.insert(rail.row, rail.offset(x, grab));
            app.code_drag = Some((rail, grab));
            return true;
        }
        app.preview_drag = if app.preview_frame.picture_at(x, y).is_some() {
            None
        } else {
            app.preview_frame
                .text_position(x, y)
                .map(|position| (position, x, y))
        };
        app.preview_drag.is_some()
    });
    invalidate_preview();
    captured
}

pub fn preview_move_selection(x: f32, y: f32) {
    let changed = APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return false;
        };
        if let Some((rail, grab)) = app.code_drag {
            let offset = rail.offset(x, grab);
            return app.code_offsets.insert(rail.row, offset) != Some(offset);
        }
        let Some((anchor, down_x, down_y)) = app.preview_drag else {
            return false;
        };
        if (x - down_x).abs().max((y - down_y).abs()) < 3.0 && app.preview_selection.is_none() {
            return false;
        }
        let Some(end) = app.preview_frame.text_position(x, y) else {
            return false;
        };
        if app.preview_selection.is_some_and(|old| old.end == end) {
            return false;
        }
        app.preview_selection = Some(Selection { anchor, end });
        true
    });
    if changed {
        crate::footer::schedule(true);
        invalidate_preview();
    }
}

pub fn preview_end_selection(x: f32, y: f32) -> bool {
    preview_move_selection(x, y);
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return false;
        };
        if let Some((rail, _)) = app.code_drag.take() {
            app.diagnostics.log.event(
                "preview_code_scroll",
                json!({
                    "row": rail.row, "offset": app.code_offsets.get(&rail.row)
                }),
            );
            return true;
        }
        app.preview_drag.take().is_some() && app.preview_selection.is_some()
    })
}

pub fn clear_preview_capture() {
    APP.with_borrow_mut(|slot| {
        if let Some(app) = slot.as_mut() {
            app.source_click = None;
            app.preview_drag = None;
            app.code_drag = None;
        }
    });
    invalidate_preview();
}

pub fn preview_code_hover(point: Option<(f32, f32)>) {
    let changed = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        let control = point
            .filter(|_| app.parsed_revision == Some(app.revision))
            .and_then(|(x, y)| app.preview_frame.code_control_at(x, y));
        app.code_hover.set(control).then_some(app.window.preview)
    });
    if let Some(window) = changed {
        unsafe { SetTimer(Some(window), CODE_HOVER_TIMER, 16, None) };
        invalidate_preview();
    }
}

pub fn preview_code_timer(window: HWND, timer: usize) {
    let (changed, next) = APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return (false, None);
        };
        if timer == CODE_HOVER_TIMER {
            return (true, app.code_hover.animating().then_some(16));
        }
        let now = Instant::now();
        let count = app.code_copied.len();
        app.code_copied.retain(|_, deadline| *deadline > now);
        let next = app
            .code_copied
            .values()
            .min()
            .map(|deadline| (deadline.duration_since(now).as_millis() as u32 + 1).min(3_000));
        (app.code_copied.len() != count, next)
    });
    unsafe {
        if let Some(delay) = next {
            SetTimer(Some(window), timer, delay, None);
        } else {
            let _ = KillTimer(Some(window), timer);
        }
    }
    if changed {
        invalidate_preview();
    }
}

pub fn preview_traverse(backwards: bool) {
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else { return };
        let count = app.preview_frame.keyboard_count();
        app.preview_keyboard = if count == 0 {
            None
        } else {
            Some(match app.preview_keyboard.filter(|index| *index < count) {
                Some(index) if backwards => (index + count - 1) % count,
                Some(index) => (index + 1) % count,
                None if backwards => count - 1,
                None => 0,
            })
        };
    });
    invalidate_preview();
}

pub fn preview_activate() {
    let action = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        if app.parsed_revision != Some(app.revision) {
            return None;
        }
        app.preview_frame.keyboard_target(app.preview_keyboard?)
    });
    apply_preview_action(action);
}

pub fn copy_preview_selection() {
    let selected = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        let selection = app.preview_selection?;
        Some((
            app.window.host,
            preview_selection::preview_text(
                &app.layout,
                &app.visible_rows,
                Some(selection),
                preview_actions::CODE_COPY_LIMIT,
            ),
        ))
    });
    let Some((host, text)) = selected else { return };
    status(match text {
        Some(text) if text.is_empty() => "请先选择预览文本。",
        Some(text) if preview_actions::copy_text(host, &text).is_ok() => "预览文本已复制。",
        Some(_) => "无法写入剪贴板，请重试。",
        None => "选区超过 4 MiB，请缩小选择范围。",
    });
}

pub fn show_reader() {
    let document = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        if app.parsed_revision != Some(app.revision) {
            app.pending_reader = true;
            return None;
        }
        Some((
            app.window.host,
            preview_selection::preview_text(&app.layout, &app.visible_rows, None, 8 * 1024 * 1024),
        ))
    });
    match document {
        Some((host, Some(text))) => {
            if crate::reader::show(host, &text).is_err() {
                status("无法打开辅助阅读窗口。");
            }
        }
        Some((_, None)) => status("预览文本超过 8 MiB，无法打开辅助阅读窗口。"),
        None => submit_preview(),
    }
}

fn follow_preview_link(destination: &str) {
    if destination.starts_with('#') {
        let target = APP.with_borrow(|slot| {
            let app = slot.as_ref()?;
            let line = app.layout.line_for_fragment(destination)?;
            Some((app.revision, line))
        });
        if let Some((revision, line)) = target {
            navigate_to_heading(revision, line, "preview_fragment_navigate");
        } else {
            status("当前文档中找不到此链接的标题。");
        }
        return;
    }
    if let Some((path, fragment)) = APP.with_borrow(|slot| {
        let saved = slot.as_ref()?.saved.as_ref()?;
        let base = url::Url::from_file_path(&saved.path).ok()?;
        if url::Url::parse(destination).is_ok() {
            return None;
        }
        let url = base.join(destination).ok()?;
        let path = url.to_file_path().ok()?;
        let ext = path.extension()?.to_str()?;
        if !ext.eq_ignore_ascii_case("md") && !ext.eq_ignore_ascii_case("markdown") {
            return None;
        }
        let fragment = url
            .fragment()
            .map_or_else(|| "#".to_owned(), |value| format!("#{value}"));
        Some((path, fragment))
    }) {
        let same = APP.with_borrow(|s| {
            s.as_ref()
                .and_then(|a| a.saved.as_ref())
                .is_some_and(|file| crate::navigation::same_recent(&file.path, &path))
        });
        if same {
            // A relative link to this file should preserve unsaved edits and
            // join the same history as a bare fragment. The fragment starts with '#'.
            follow_preview_link(&fragment);
        } else {
            request(Intent::Link(path, fragment));
        }
        return;
    }
    let Some(uri) = preview_actions::external_uri(destination) else {
        status("此链接需要可由 Windows 打开的绝对地址。");
        return;
    };
    if let Some(owner) = App::host() {
        let start = std::time::Instant::now();
        let result = preview_actions::launch_link(owner, uri);
        APP.with_borrow(|slot| {
            if let Some(app) = slot.as_ref() {
                app.diagnostics.log.event("preview_external_link", json!({
                    "success": result.is_ok(), "shell_error": result.err(), "duration_ms": start.elapsed().as_secs_f64() * 1000.0,
                }));
            }
        });
        if let Err(code) = result {
            status(&format!("Windows 无法打开链接（系统代码 {code}）。"));
        }
    }
}

fn copy_preview_code(row: usize) {
    let code = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        let BlockContent::Code { text, .. } = &app.layout.blocks().get(row)?.content else {
            return None;
        };
        Some((
            app.window.host,
            (text.len() <= preview_actions::CODE_COPY_LIMIT).then(|| text.clone()),
        ))
    });
    let Some((owner, code)) = code else { return };
    let Some(code) = code else {
        status("代码块超过 4 MiB，可在编辑区选择并复制所需内容。");
        return;
    };
    let result = preview_actions::copy_text(owner, &code);
    let feedback = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
            app.diagnostics.log.event("preview_code_copy", json!({
                "success": result.is_ok(), "bytes": code.len(), "hresult": result.as_ref().err().map(|error| error.code().0),
            }));
        if result.is_ok() {
            app.code_copied.insert(row, Instant::now() + Duration::from_secs(3));
        }
        result.is_ok().then_some(app.window.preview)
    });
    if let Some(window) = feedback {
        preview_code_timer(window, CODE_COPY_TIMER);
        invalidate_preview();
    }
    status(if result.is_ok() {
        "代码已复制。"
    } else {
        "无法写入剪贴板，请重试。"
    });
}

pub fn queue_images() {
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else { return };
        if !app.show_preview || app.closing || app.parsed_revision != Some(app.revision) {
            return;
        }
        let root = app
            .saved
            .as_ref()
            .and_then(|saved| saved.path.parent())
            .map(|root| root.to_owned());
        app.assets.plan(
            &app.layout,
            &app.visible_rows,
            app.preview_start,
            app.drawn_blocks,
        );
        for (graphic, visible) in app.assets.request(app.image_epoch) {
            app.worker
                .load_image(app.image_epoch, root.clone(), graphic, visible);
        }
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
        crate::repaint::control(preview);
    }
}

pub fn settle_title() {
    if APP.with_borrow(|s| s.as_ref().is_some_and(|a| a.saving_old_revision.is_some())) {
        refresh_title();
    }
}

pub fn refresh_title() {
    title_with_dirty(dirty());
}
fn title_with_dirty(dirty: bool) {
    let Some((host, title)) = APP.with_borrow(|slot| {
        let app = slot.as_ref()?;
        let name = app
            .saved
            .as_ref()
            .and_then(|file| file.path.file_name())
            .map_or_else(|| "未命名".into(), |name| name.to_string_lossy());
        Some((
            app.window.host,
            format!("{name}{} - WIMD", if dirty { " *" } else { "" }),
        ))
    }) else {
        return;
    };
    text(host, &title);
    if let Some((window, path)) = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        Some((a.window.path, a.saved.as_ref().map(|f| f.path.clone())))
    }) {
        let value = path
            .as_ref()
            .map(|p| p.to_string_lossy())
            .unwrap_or("未命名".into());
        let display = value
            .strip_prefix(r"\\?\UNC\")
            .map(|s| format!(r"\\{s}"))
            .unwrap_or_else(|| value.trim_start_matches(r"\\?\").to_owned());
        text(window, &display);
    }
}

pub fn status(value: &str) {
    let label = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window.status));
    if let Some(label) = label {
        text(label, value);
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

pub fn forget_recent(path: PathBuf) {
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut()
            && let Some(root) = a.root.clone()
        {
            a.recent_writes += 1;
            a.worker.recent(root, Some(path), true);
        }
    });
}
pub fn workspace_change(
    root: PathBuf,
    path: PathBuf,
    dir: bool,
    action: crate::navigation::Change,
) {
    let started = APP.with_borrow_mut(|s| {
        let a = s.as_mut()?;
        if a.workspace_busy || a.pending_save.is_some() || a.latest_open.is_some() || a.closing {
            return None;
        }
        a.workspace_busy = true;
        let active = a.saved.as_ref().map(|f| f.path.clone());
        let op = a.operation();
        a.worker.perform(move |log| {
            let start = Instant::now();
            log.event("workspace_change_started", json!({"operation":op}));
            let result = crate::navigation::change(&root, &path, dir, action, active.as_deref())
                .map_err(|e| Failure::at("workspace_change", e));
            log.event(
                "workspace_change_finished",
                json!({"operation":op,"ok":result.is_ok(),"ms":start.elapsed().as_millis()}),
            );
            Response::WorkspaceChanged(root, result)
        });
        Some(())
    });
    if started.is_none() {
        status("文件操作进行中，请稍后重试。");
    }
}
fn external_change(epoch: u64) {
    let Some((owner, auto)) = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        let key = a.numbering().1?;
        Some((
            a.window.host,
            *a.settings
                .file_reload
                .get(&key)
                .unwrap_or(&a.settings.auto_reload),
        ))
    }) else {
        return;
    };
    if dirty() {
        status("磁盘文件已变化，已保留未保存编辑。请另存为或按 F5 处理。");
        return;
    }
    if !auto
        && unsafe {
            MessageBoxW(
                Some(owner),
                w!("文件已在外部修改。重新加载磁盘内容？"),
                w!("外部修改"),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        } != IDYES
    {
        status("已保留当前内容，可按 F5 重新加载。");
        return;
    }
    // Recheck after the nested dialog loop, then the load response also
    // checks revision so typing while the disk read runs always wins.
    if !dirty()
        && APP.with_borrow(|s| {
            s.as_ref().is_some_and(|a| {
                a.file_epoch == epoch
                    && !a.closing
                    && a.latest_open.is_none()
                    && a.pending_save.is_none()
            })
        })
    {
        reload()
    }
}
pub fn configure_file(id: usize) {
    let Some((owner, key, folder)) = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        Some((a.window.host, a.numbering().1, a.settings.image_dir.clone()))
    }) else {
        return;
    };
    let mut changed = None;
    if id == 810 {
        let Some(value) = dialog::input(
            owner,
            "图片目录（相对文档，默认 ./img）",
            &format!("./{folder}"),
        ) else {
            return;
        };
        changed = crate::navigation::relative_folder(&value);
        if changed.is_none() {
            status("请输入文档内的相对目录，例如 ./assets/img。");
            return;
        }
    }
    if id >= 813 && key.is_none() {
        status("请先保存文档。");
        return;
    }
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            match id {
                810 => a.settings.image_dir = changed.unwrap(),
                811 | 812 => a.settings.auto_reload = id == 812,
                813 => {
                    a.settings.file_reload.remove(&key.unwrap());
                }
                814 | 815 => {
                    a.settings.file_reload.insert(key.unwrap(), id == 815);
                }
                _ => return,
            }
            if id != 810 {
                a.external_reported = None;
            }
            a.options_touched = true;
            a.persist_settings();
        }
    });
    status("文件设置已更新。");
}

pub fn configure_open_mode(id: usize) {
    APP.with_borrow_mut(|slot| {
        if let Some(a) = slot.as_mut() {
            a.settings.open_mode = match id {
                821 => Some(Mode::Editor),
                822 => Some(Mode::Split),
                823 => Some(Mode::Preview),
                _ => None,
            };
            a.persist_settings();
        }
    });
    status("设置已更新，下次打开文件时生效。");
}

pub fn session_snapshot() -> Option<serde_json::Value> {
    let (editor, path, mode, host) = APP.with_borrow(|s| {
        let a = s.as_ref()?;
        if a.direct_save.is_some()
            || a.latest_open.is_some()
            || a.pdf_export.is_some()
            || a.html_exporting
            || a.pending_save.is_some()
        {
            return None;
        }
        Some((
            a.window.editor,
            a.saved.as_ref().map(|f| f.path.clone()),
            a.settings.mode,
            a.window.host,
        ))
    })?;
    let text = editor::snapshot(editor);
    let caret = editor::selection(editor).caret;
    Some(
        json!({"DocumentPath":path,"WorkspacePath":sidebar::current_root(),
       "DocumentText":dirty().then_some(&text),"CaretOffset":text.get(..caret)?.encode_utf16().count(),
       "ViewMode":match mode {Mode::Editor=>"EditorOnly",Mode::Preview=>"PreviewOnly",Mode::Split=>"EditorAndPreview"},
       "IsMaximized":unsafe{windows::Win32::UI::WindowsAndMessaging::IsZoomed(host).as_bool()}}),
    )
}

pub fn restore_ready(path: Option<&std::path::Path>) -> Option<HWND> {
    APP.with_borrow(|s| {
        let a = s.as_ref()?;
        (a.appearance_ready
            && a.options_loaded
            && a.latest_open.is_none()
            && match (a.saved.as_ref(), path) {
                (None, None) => true,
                (Some(file), Some(request)) => crate::restart::same_file_name(&file.path, request),
                _ => false,
            })
        .then_some(a.window.editor)
    })
}
pub fn restore_draft(text: &str) {
    apply_text(text, None, None, None);
    // An empty recovered document still needs Save As, even at the editor save point.
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            a.recovered_draft = true;
            a.schedule_draft();
        }
    });
    refresh_title();
    status("已恢复未保存内容，请另存为。原文件保持不变。");
}

// Recovery is allowed only in an untouched blank window. Recheck after
// asynchronous discovery so an open or a keystroke always takes priority.
fn blank_for_recovery() -> bool {
    APP.with_borrow(|s| {
        s.as_ref().is_some_and(|a| {
            a.revision == 0
                && a.saved.is_none()
                && a.latest_open.is_none()
                && a.pending_save.is_none()
                && !a.closing
        })
    })
}
pub fn recover_orphan() {
    if !blank_for_recovery() {
        return;
    }
    APP.with_borrow(|s| {
        if let Some(a) = s.as_ref()
            && let Some(root) = a.root.clone()
        {
            a.worker
                .perform(move |_| Response::DraftFound(crate::draft::claim(&root)));
        }
    });
}

pub fn protect_restart(path: PathBuf, lock: std::fs::File) {
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            a.restart_source = Some((path, lock));
        }
    });
}

pub fn backup_tick(host: HWND) {
    let target = APP.with_borrow_mut(|s| {
        let a = s.as_mut()?;
        if !a.draft_timer || a.draft_jobs > 0 || a.closing || editor::composing(a.window.editor) {
            return None;
        }
        unsafe {
            let _ = KillTimer(Some(host), crate::draft::TIMER);
        }
        a.draft_timer = false;
        Some((a.window.editor, a.root.clone()?))
    });
    let Some((editor, root)) = target else { return };
    if editor::length(editor) as u64 > crate::draft::LIMIT {
        status("文档超过 128 MiB，恢复副本未更新，请手动保存。");
        return;
    }
    let changed = dirty();
    let text = changed.then(|| source_snapshot(editor));
    APP.with_borrow_mut(|s| {
        if let Some(a) = s.as_mut() {
            if let Some(text) = text {
                a.draft_active = true;
                a.draft_job(crate::draft::Job::Write(root, text, a.file_epoch));
            } else {
                a.clear_draft();
            }
        }
    });
}

pub fn end_update_session() {
    let pending = APP.with_borrow_mut(|s| {
        let Some(a) = s.as_mut() else { return false };
        a.closing = true;
        a.clear_draft();
        if a.draft_jobs > 0 {
            unsafe {
                SetTimer(Some(a.window.host), CLOSE_TIMER, 2000, None);
            }
            true
        } else {
            false
        }
    });
    if !pending {
        finish_close();
    }
}
