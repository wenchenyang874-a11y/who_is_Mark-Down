use std::{
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::AtomicBool,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Instant,
};

use serde_json::json;
use wimd_markdown::{Document, Graphic, Layout};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::PostMessageW,
};

use crate::{
    WORK_READY,
    appearance::{self, Appearance},
    diagnostics::Log,
    document::{self, Failure, FileVersion, Loaded},
    images::{self, Original, Picture, PreviewImage, SaveFormat},
    settings::{self, Settings},
};

pub enum Response {
    Productivity(crate::productivity::Reply),
    Counted(u64, Option<(usize, usize)>),
    DraftSaved(Option<u64>, std::io::Result<()>),
    DraftFound(std::io::Result<Option<(crate::draft::Lease, String)>>),
    BackgroundSample(u64, Result<images::Pixels, Failure>),
    ImageImported(
        u64,
        crate::editing::Selection,
        PathBuf,
        std::io::Result<(tempfile::TempPath, String)>,
    ),
    Loaded(u64, Result<Loaded, Failure>, Option<(usize, usize)>),
    Saved(u64, Result<FileVersion, Failure>),
    Parsed {
        revision: u64,
        layout: Option<Layout>,
        editor_headings: Vec<wimd_markdown::Heading>,
        styles: crate::source_style::Map,
        elapsed_ms: f64,
    },
    SettingsLoaded(Result<(Settings, bool), Failure>),
    SettingsSaved(Result<(), Failure>),
    AppearanceLoaded(Result<appearance::Active, Failure>),
    AppearanceSaved(u64, Result<appearance::Active, Failure>),
    LogExported(Result<(), Failure>),
    PdfExported(u64, Result<crate::pdf::Summary, Failure>),
    Found(
        u64,
        u64,
        crate::search::Action,
        Result<crate::search::Outcome, &'static str>,
    ),
    GraphicReady(u64, Graphic, Option<PreviewImage>),
    PictureLoaded(u64, Result<Arc<Picture>, Failure>),
    PictureSaved(u64, Result<(), Failure>),
    PictureCopied(u64, Result<(Vec<u8>, bool), Failure>),
    WorkspaceRoot(u64, Result<crate::navigation::Listing, Failure>),
    WorkspaceNode(usize, u64, Result<crate::navigation::Listing, Failure>),
    Recent(bool, Result<Vec<PathBuf>, Failure>),
    WorkspaceChanged(PathBuf, Result<(), Failure>),
    RecentRemoved(Result<Vec<PathBuf>, Failure>),
    ExternalCheck(u64, Option<u64>),
    NewWindow(Result<(), Failure>),
}

#[derive(Default)]
struct Queue {
    pending: Option<(u64, Arc<String>, bool)>,
    submitted: Option<(u64, bool)>,
    closing: bool,
}

#[derive(Clone)]
struct Completion {
    window: usize,
    sender: Sender<Response>,
}

impl Completion {
    fn send(&self, response: Response) -> bool {
        self.sender.send(response).is_ok()
            && unsafe {
                PostMessageW(
                    Some(HWND(self.window as *mut _)),
                    WORK_READY,
                    WPARAM(0),
                    LPARAM(0),
                )
                .is_ok()
            }
    }
}

/// The host admits one disk read and one save at a time. Parsing has an
/// independent replaceable queue so a slow drive cannot hold up live edits.
pub struct Worker {
    pub receiver: Receiver<Response>,
    pub drafts: Sender<crate::draft::Job>,
    history: Sender<(PathBuf, Option<PathBuf>, bool)>,
    queue: Arc<(Mutex<Queue>, Condvar)>,
    completion: Completion,
    log: Log,
}

impl Worker {
    pub fn new(window: HWND, log: Log) -> Self {
        let (sender, receiver) = mpsc::channel();
        let completion = Completion {
            window: window.0 as usize,
            sender,
        };
        // The disk lock protects different processes, not submission order
        // within a window. Use FIFO for loads, opens and removals alike.
        let (history, requests) = mpsc::channel::<(PathBuf, Option<PathBuf>, bool)>();
        let recent_reply = completion.clone();
        thread::spawn(move || {
            for (root, path, remove) in requests {
                let write = path.is_some();
                let result = crate::navigation::recent(&root, path, remove);
                if !recent_reply.send(if remove {
                    Response::RecentRemoved(result)
                } else {
                    Response::Recent(write, result)
                }) {
                    break;
                }
            }
        });
        // Serialize replacement and deletion; an older in-flight write
        // must never resurrect a discarded draft.
        let (drafts, jobs) = mpsc::channel();
        let draft_reply = completion.clone();
        thread::spawn(move || {
            let mut lease = None;
            for job in jobs {
                let epoch = match &job {
                    crate::draft::Job::Write(_, _, epoch) => Some(*epoch),
                    _ => None,
                };
                let result = crate::draft::process(&mut lease, job);
                if !draft_reply.send(Response::DraftSaved(epoch, result)) {
                    break;
                }
            }
        });
        let parser = completion.clone();
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let background = Arc::clone(&queue);
        thread::spawn(move || {
            let (lock, wake) = &*background;
            loop {
                let mut state = wake
                    .wait_while(lock.lock().unwrap(), |state| {
                        !state.closing && state.pending.is_none()
                    })
                    .unwrap();
                if state.closing {
                    return;
                }
                let (revision, text, need_layout) = state.pending.take().unwrap();
                drop(state);
                let start = Instant::now();
                // The editor and preview must agree about fences and UTF-8 offsets.
                // Editor-only mode needs neither layout nor code-block highlighting.
                let mut document = Document::parse(&text);
                let styles = crate::source_style::Map::from_document(&document);
                let layout = need_layout.then(|| Layout::from_document(&document));
                // Ctrl+P in editor-only mode can use the parsed headings without
                // forcing a preview layout or parsing the source a second time.
                let editor_headings = if need_layout {
                    Vec::new()
                } else {
                    std::mem::take(&mut document.headings)
                };
                drop(document);
                if !parser.send(Response::Parsed {
                    revision,
                    layout,
                    editor_headings,
                    styles,
                    elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                }) {
                    return;
                }
            }
        });
        Self {
            receiver,
            history,
            drafts,
            queue,
            completion,
            log,
        }
    }

    pub fn submit(&self, revision: u64, text: Arc<String>, need_layout: bool) {
        let (lock, wake) = &*self.queue;
        let mut queue = lock.lock().unwrap();
        // Restore, resize and mode changes can request the same revision while
        // it is being parsed. A style-only request must not displace a layout.
        if queue
            .submitted
            .is_some_and(|(old, full)| old == revision && (full || !need_layout))
        {
            return;
        }
        queue.submitted = Some((revision, need_layout));
        queue.pending = Some((revision, text, need_layout));
        drop(queue);
        wake.notify_one();
    }

    pub fn background_sample(&self, operation: u64, path: PathBuf) {
        self.perform(move |log|{
            let t=Instant::now();
            log.event("background_sample_started",json!({"operation":operation}));
            let result=images::background(&path).map(|(_,pixels)|pixels);
            log.event("background_sample_finished",json!({"operation":operation,"ms":t.elapsed().as_secs_f64()*1000.0,"success":result.is_ok()}));
            Response::BackgroundSample(operation,result)
        });
    }

    pub fn import_image(
        &self,
        operation: u64,
        revision: u64,
        selection: crate::editing::Selection,
        doc: PathBuf,
        path: images::Import,
        folder: String,
    ) {
        self.perform(move |log| {
            let t=Instant::now();
            log.event("image_import_started",json!({"operation":operation}));
            let result=images::import_image(&doc,path,&folder);
            log.event(
                "image_import_finished",
                json!({"operation":operation,"success":result.is_ok(),"ms":t.elapsed().as_secs_f64()*1000.0}),
            );
            Response::ImageImported(revision,selection,doc,result)
        });
    }
    pub fn open(
        &self,
        operation: u64,
        path: PathBuf,
        boundary: Option<PathBuf>,
        profile: Option<PathBuf>,
    ) {
        self.perform(move |log| {
            log.event("open_worker_started", json!({"operation": operation}));
            let loaded = match boundary {
                Some(root) => {
                    crate::navigation::inside(&root, &path).and_then(|path| document::load(&path))
                }
                None => document::load(&path),
            };
            // Startup settings may still be in flight. Fetch the bookmark off
            // the UI thread, before publishing the document, never after input.
            let reading = profile.and_then(|root| {
                let file = &loaded.as_ref().ok()?.version.path;
                settings::load(&root).ok()?.0.reading.get(file)
            });
            Response::Loaded(operation, loaded, reading)
        });
    }

    pub fn scan_workspace(&self, root: PathBuf, epoch: u64, node: Option<(usize, PathBuf)>) {
        self.perform(move |_| match node {
            Some((item, path)) => {
                Response::WorkspaceNode(item, epoch, crate::navigation::list(&root, &path))
            }
            None => Response::WorkspaceRoot(epoch, crate::navigation::list(&root, &root)),
        });
    }

    pub fn recent(&self, root: PathBuf, path: Option<PathBuf>, remove: bool) {
        let _ = self.history.send((root, path, remove));
    }

    pub fn check_external(&self, epoch: u64, file: FileVersion) {
        self.perform(move |_| Response::ExternalCheck(epoch, file.changed_on_disk()));
    }

    pub fn new_window(
        &self,
        profile: Option<PathBuf>,
        document: Option<PathBuf>,
        boundary: Option<PathBuf>,
    ) {
        self.perform(move |_| {
            Response::NewWindow((|| {
                let exe = std::env::current_exe()
                    .map_err(|error| Failure::at("window_executable", error))?;
                let mut command = std::process::Command::new(exe);
                if let Some(profile) = profile {
                    command.arg("--state-dir").arg(profile);
                }
                if let Some(document) = document {
                    let document = match boundary {
                        Some(ref root) => crate::navigation::inside(root, &document)?,
                        None => document,
                    };
                    command.arg(document);
                }
                command
                    .spawn()
                    .map(|_| ())
                    .map_err(|error| Failure::at("window_spawn", error))
            })())
        });
    }

    pub fn save(
        &self,
        operation: u64,
        target: PathBuf,
        text: String,
        saved: Option<FileVersion>,
        overwrite: bool,
    ) {
        self.perform(move |log| {
            Response::Saved(
                operation,
                document::save(&target, text, saved.as_ref(), overwrite, |phase| {
                    log.event(
                        "save_stage",
                        json!({"operation": operation, "phase": phase}),
                    );
                }),
            )
        });
    }

    pub fn load_settings(&self, root: PathBuf) {
        let completion = self.completion.clone();
        self.perform(move |log| {
            completion.send(Response::SettingsLoaded(settings::load(&root)));
            Response::AppearanceLoaded(appearance::load_active(&root, |error| {
                log.event(
                    "appearance_background_failed",
                    json!({"phase": error.phase, "os_error": error.error.raw_os_error()}),
                );
            }))
        });
    }

    pub fn save_settings(&self, root: PathBuf, previous: Settings, value: Settings) {
        self.perform(move |_| Response::SettingsSaved(settings::save(&root, previous, value)));
    }

    pub fn save_appearance(
        &self,
        operation: u64,
        root: PathBuf,
        previous: Appearance,
        draft: Appearance,
        background_edit: crate::background::Edit,
    ) {
        self.perform(move |log| {
            let start = Instant::now();
            let result = appearance::save(&root, previous, draft, background_edit, |phase| {
                log.event("appearance_save_stage", json!({"operation": operation, "phase": phase, "ms": start.elapsed().as_secs_f64() * 1000.0}));
            }, |error| {
                log.event("appearance_background_failed", json!({"operation": operation, "phase": error.phase, "os_error": error.error.raw_os_error()}));
            });
            Response::AppearanceSaved(operation, result)
        });
    }

    pub fn export_log(&self, source: PathBuf, target: PathBuf) {
        self.perform(move |_| {
            Response::LogExported((|| {
                let source = source
                    .canonicalize()
                    .map_err(|error| Failure::at("export_read", error))?;
                if target.canonicalize().is_ok_and(|file| file == source) {
                    return Err(Failure::at(
                        "export_target",
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "Choose a separate export file",
                        ),
                    ));
                }
                let bytes =
                    std::fs::read(source).map_err(|error| Failure::at("export_read", error))?;
                let end = bytes
                    .iter()
                    .rposition(|byte| *byte == b'\n')
                    .map_or(0, |last| last + 1);
                let existing = document::read_existing(&target)?;
                document::replace(&target, &bytes[..end], existing.as_deref(), |_| {})
            })())
        });
    }

    pub fn export_pdf(&self, operation: u64, export: crate::pdf::Export, cancel: Arc<AtomicBool>) {
        self.perform(move |log| {
            let start = Instant::now();
            let result = crate::pdf::export(export, &cancel, |phase| {
                log.event("pdf_export_stage", json!({"operation": operation, "phase": phase, "ms": start.elapsed().as_secs_f64() * 1000.0}));
            }, &log, operation);
            Response::PdfExported(operation, result)
        });
    }

    pub fn load_image(&self, epoch: u64, root: Option<PathBuf>, item: Graphic, visible: bool) {
        let completion = self.completion.clone();
        let log = self.log.clone();
        thread::spawn(move || {
            let temp = tempfile::tempdir().map_err(|error| Failure::at("graphic_workspace", error));
            let loader = temp.as_ref().map_err(|error| error.phase).and_then(|temp| {
                crate::images::Loader::new(root.as_deref(), temp.path())
                    .map_err(|error| error.phase)
            });
            let started = Instant::now();
            let resolved = loader
                .as_ref()
                .map_err(|phase| (*phase, None))
                .and_then(|loader| {
                    loader
                        .load_preview(&item)
                        .map_err(|error| (error.phase, error.error.raw_os_error()))
                });
            let kind = match item {
                Graphic::Image(_) => "image",
                Graphic::Math { .. } => "math",
                Graphic::Mermaid(_) => "mermaid",
            };
            log.event("graphic_resolved", json!({"epoch": epoch, "kind": kind, "visible": visible, "result": resolved.as_ref().err(), "ms": started.elapsed().as_secs_f64() * 1000.0}));
            completion.send(Response::GraphicReady(epoch, item, resolved.ok()));
        });
    }

    pub fn load_picture(
        &self,
        operation: u64,
        graphic: Graphic,
        root: Option<PathBuf>,
        cached: Option<Arc<Original>>,
    ) {
        self.perform(move |log| {
            let start = Instant::now();
            let cache_hit = cached.is_some();
            let result = (|| {
                let scratch = tempfile::tempdir().map_err(|error| Failure::at("graphic_workspace", error))?;
                let loader = images::Loader::new(root.as_deref(), scratch.path())?;
                loader.load_picture(&graphic, cached, |phase| {
                    log.event("picture_load_stage", json!({"operation": operation, "phase": phase, "cache_hit": cache_hit, "ms": start.elapsed().as_secs_f64() * 1000.0}));
                }).map(Arc::new)
            })();
            log.event("picture_load_finished", json!({"operation": operation, "ok": result.is_ok(), "failure": result.as_ref().err().map(|error| (error.phase, error.error.raw_os_error())), "ms": start.elapsed().as_secs_f64() * 1000.0}));
            Response::PictureLoaded(operation, result)
        });
    }

    pub fn save_picture(
        &self,
        operation: u64,
        picture: Arc<Picture>,
        format: SaveFormat,
        target: PathBuf,
    ) {
        self.perform(move |log| {
            let start = Instant::now();
            let result = images::save_picture(&picture, format, &target, |phase| {
                log.event("picture_save_stage", json!({"operation": operation, "phase": phase, "ms": start.elapsed().as_secs_f64() * 1000.0}));
            });
            log.event("picture_save_finished", json!({"operation": operation, "ok": result.is_ok(), "failure": result.as_ref().err().map(|error| (error.phase, error.error.raw_os_error())), "ms": start.elapsed().as_secs_f64() * 1000.0}));
            Response::PictureSaved(operation, result)
        });
    }

    pub fn copy_picture(
        &self,
        operation: u64,
        graphic: Graphic,
        root: Option<PathBuf>,
        original: Option<Arc<Original>>,
    ) {
        self.perform(move |log| {
            let started = Instant::now();
            let cache_hit = original.is_some();
            let result = (|| {
                let scratch = tempfile::tempdir().map_err(|error| Failure::at("graphic_workspace", error))?;
                let loader = images::Loader::new(root.as_deref(), scratch.path())?;
                let (pixels, full_size) = loader.load_clipboard(&graphic, original, |phase| {
                    log.event("picture_copy_stage", json!({"operation": operation, "phase": phase, "cache_hit": cache_hit, "ms": started.elapsed().as_secs_f64() * 1000.0}));
                })?;
                Ok((crate::preview_actions::picture_dib(pixels), full_size))
            })();
            Response::PictureCopied(operation, result)
        });
    }

    pub(crate) fn perform(&self, task: impl FnOnce(Log) -> Response + Send + 'static) {
        let completion = self.completion.clone();
        let log = self.log.clone();
        thread::spawn(move || completion.send(task(log)));
    }

    pub fn find(
        &self,
        generation: u64,
        revision: u64,
        request: crate::search::Request,
        cancel: Arc<AtomicBool>,
    ) {
        self.log.event(
            "editor_search_requested",
            json!({
                "generation": generation, "revision": revision, "action": request.action.key(),
            }),
        );
        self.perform(move |log| {
            let action = request.action;
            let start = Instant::now();
            let result = crate::search::run(request, &cancel);
            log.event("editor_search_finished", json!({
                "generation": generation, "revision": revision, "action": action.key(),
                "matches": result.as_ref().ok().map(|outcome| outcome.total),
                "result": result.as_ref().err(), "duration_ms": start.elapsed().as_secs_f64() * 1000.0,
            }));
            Response::Found(generation, revision, action, result)
        });
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let (lock, wake) = &*self.queue;
        let mut state = lock.lock().unwrap();
        state.closing = true;
        state.pending = None;
        wake.notify_one();
    }
}
