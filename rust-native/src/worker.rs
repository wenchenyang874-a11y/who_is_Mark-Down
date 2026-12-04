use std::{
    io,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Receiver},
    },
    thread,
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::PostMessageW,
};

use crate::{
    WORK_READY,
    markdown::{self, Block},
};

pub enum Response {
    Loaded(io::Result<String>),
    Parsed {
        revision: u64,
        blocks: Vec<Block>,
        elapsed_ms: f64,
    },
}

#[derive(Default)]
struct Queue {
    pending: Option<(u64, String)>,
    closing: bool,
}

/// A single worker with a replaceable pending snapshot keeps old keystrokes
/// from building an unbounded parse queue behind a long document.
pub struct Worker {
    pub receiver: Receiver<Response>,
    queue: Arc<(Mutex<Queue>, Condvar)>,
}

const DEMO: &str = "# WIMD 原生样机\n\n在左侧输入 Markdown，右侧同步更新。\n\n## 中文输入\n\n简体中文、繁體中文、English 和符号。\n\n- [ ] 验证输入\n- [x] 原生窗口\n";

impl Worker {
    pub fn new(window: HWND, path: Option<PathBuf>) -> Self {
        let (sender, receiver) = mpsc::channel();
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let background = Arc::clone(&queue);
        let window_bits = window.0 as usize;
        thread::spawn(move || {
            let notify = |result| {
                if sender.send(result).is_err() {
                    return false;
                }
                // The UI may close while work is in progress; posting to a
                // destroyed window fails and leaves the worker free to exit.
                unsafe {
                    PostMessageW(
                        Some(HWND(window_bits as *mut _)),
                        WORK_READY,
                        WPARAM(0),
                        LPARAM(0),
                    )
                    .is_ok()
                }
            };
            let loaded = path.map_or_else(
                || Ok(DEMO.to_owned()),
                |path| {
                    std::fs::read_to_string(path)
                        .map(|text| text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
                },
            );
            if !notify(Response::Loaded(loaded)) {
                return;
            }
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
                let start = std::time::Instant::now();
                if !notify(Response::Parsed {
                    revision,
                    blocks: markdown::blocks(&text),
                    elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                }) {
                    return;
                }
            }
        });
        Self { receiver, queue }
    }

    pub fn submit(&self, revision: u64, text: String) {
        let (lock, wake) = &*self.queue;
        lock.lock().unwrap().pending = Some((revision, text));
        wake.notify_one();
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
