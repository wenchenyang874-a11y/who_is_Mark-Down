use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
    path::Path,
    sync::mpsc::{self, SyncSender},
    thread::{self, JoinHandle},
    time::Instant,
};

use serde_json::{Value, json};

pub struct Diagnostics {
    entry: Instant,
    sender: Option<SyncSender<Value>>,
    writer: Option<JoinHandle<()>>,
}

impl Diagnostics {
    /// File creation and flushing stay off the GUI thread. An explicit test
    /// destination keeps the spike independent of both installed WIMD profiles.
    pub fn new(entry: Instant, log_path: Option<&Path>) -> Self {
        let mut diagnostics = Self {
            entry,
            sender: None,
            writer: None,
        };
        if let Some(path) = log_path {
            let path = path.to_owned();
            let (sender, receiver) = mpsc::sync_channel::<Value>(256);
            diagnostics.sender = Some(sender);
            diagnostics.writer = Some(thread::spawn(move || {
                let Ok(file) = OpenOptions::new().write(true).create_new(true).open(path) else {
                    return;
                };
                let mut file = BufWriter::new(file);
                while let Ok(record) = receiver.recv() {
                    if serde_json::to_writer(&mut file, &record).is_err()
                        || file.write_all(b"\n").and_then(|()| file.flush()).is_err()
                    {
                        return;
                    }
                }
            }));
        }
        diagnostics.event(
            "entry",
            json!({"schema": 1, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION")}),
        );
        diagnostics
    }

    pub fn event(&self, stage: &'static str, details: Value) {
        if let Some(sender) = &self.sender {
            let _ = sender.try_send(json!({
                "stage": stage,
                "elapsed_ms": self.entry.elapsed().as_secs_f64() * 1000.0,
                "details": details,
            }));
        }
    }
}

impl Drop for Diagnostics {
    fn drop(&mut self) {
        self.sender.take();
        // A diagnostic disk may stall. Only join if it already finished;
        // the UI/process exit must stay independent of the writer.
        if let Some(writer) = self.writer.take().filter(JoinHandle::is_finished) {
            let _ = writer.join();
        }
    }
}
