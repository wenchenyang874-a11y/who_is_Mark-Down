use std::{
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Instant,
};

use serde_json::json;
use wimd_markdown::{Document, Layout};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::PostMessageW,
};

use crate::{
    WORK_READY,
    diagnostics::Log,
    document::{self, Failure, FileVersion, Loaded},
    settings::{self, Settings},
};

pub enum Response {
    Loaded(u64, Result<Loaded, Failure>),
    Saved(u64, Result<FileVersion, Failure>),
    Parsed {
        revision: u64,
        layout: Layout,
        elapsed_ms: f64,
    },
    SettingsLoaded(Result<(Settings, bool), Failure>),
    SettingsSaved(Result<(), Failure>),
    LogExported(Result<(), Failure>),
    Images(u64, Vec<(String, Option<crate::images::Pixels>)>),
}

#[derive(Default)]
struct Queue {
    pending: Option<(u64, String)>,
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
                let (revision, text) = state.pending.take().unwrap();
                drop(state);
                let start = Instant::now();
                let layout = Layout::from_document(&Document::parse(&text));
                if !parser.send(Response::Parsed {
                    revision,
                    layout,
                    elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                }) {
                    return;
                }
            }
        });
        Self {
            receiver,
            queue,
            completion,
            log,
        }
    }

    pub fn submit(&self, revision: u64, text: String) {
        let (lock, wake) = &*self.queue;
        lock.lock().unwrap().pending = Some((revision, text));
        wake.notify_one();
    }

    pub fn open(&self, operation: u64, path: PathBuf) {
        self.perform(move |log| {
            log.event("open_worker_started", json!({"operation": operation}));
            Response::Loaded(operation, document::load(&path))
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
        self.perform(move |_| Response::SettingsLoaded(settings::load(&root)));
    }

    pub fn save_settings(&self, root: PathBuf, previous: Settings, value: Settings) {
        self.perform(move |_| Response::SettingsSaved(settings::save(&root, previous, value)));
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

    pub fn load_images(&self, epoch: u64, root: PathBuf, items: Vec<String>) {
        self.perform(move |_| Response::Images(epoch, crate::images::load_batch(&root, items)));
    }

    fn perform(&self, task: impl FnOnce(Log) -> Response + Send + 'static) {
        let completion = self.completion.clone();
        let log = self.log.clone();
        thread::spawn(move || completion.send(task(log)));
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
