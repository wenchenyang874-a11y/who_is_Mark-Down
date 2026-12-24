use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use windows::Win32::{
    Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, WPARAM},
    System::Threading::{
        GetCurrentProcess, GetCurrentThreadId, GetProcessTimes, GetThreadTimes, OpenThread,
        THREAD_QUERY_LIMITED_INFORMATION,
    },
    UI::WindowsAndMessaging::PostMessageW,
};

use crate::{HEARTBEAT, settings};

// Calibrate once against the process creation FILETIME, then use the
// monotonic clock so wall-clock changes cannot skew later stage deltas.
fn process_lead_ms(entry: Instant) -> Option<f64> {
    let mut created = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    let since_epoch = ticks.checked_sub(116_444_736_000_000_000)?;
    let age = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .checked_sub(Duration::from_nanos(since_epoch.checked_mul(100)?))?;
    Some(age.saturating_sub(entry.elapsed()).as_secs_f64() * 1000.0)
}

struct Stream {
    process_lead_ms: Option<f64>,
    start: Instant,
    sender: SyncSender<Value>,
    dropped: AtomicU64,
    sequence: AtomicU64,
    stopped: AtomicBool,
    writer_failed: AtomicBool,
    acknowledged: AtomicU64,
}

#[derive(Clone, Default)]
pub struct Log(Option<Arc<Stream>>);

impl Log {
    pub fn event(&self, stage: &'static str, details: Value) {
        let Some(stream) = &self.0 else { return };
        let elapsed = stream.start.elapsed().as_secs_f64() * 1000.0;
        let event = json!({
            "stage": stage, "details": details,
            "elapsed_ms": elapsed, "process_elapsed_ms":stream.process_lead_ms.map(|d|d+elapsed),
            "utc_epoch_ms": epoch_ms(),
            "sequence": stream.sequence.fetch_add(1, Ordering::Relaxed) + 1,
            "thread_id": unsafe { GetCurrentThreadId() },
        });
        if let Err(TrySendError::Full(_)) = stream.sender.try_send(event) {
            stream.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn acknowledge(&self, id: u64) {
        if let Some(stream) = &self.0 {
            stream.acknowledged.store(id, Ordering::Relaxed);
        }
    }

    pub fn failed(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|stream| stream.writer_failed.load(Ordering::Relaxed))
    }
}

pub struct Diagnostics {
    pub log: Log,
    pub path: Option<PathBuf>,
}

impl Diagnostics {
    /// Open and flush files on a dedicated thread. Even when a window is
    /// blocked in the native message loop, neither logging nor observation
    /// needs that thread to publish evidence.
    pub fn new(entry: Instant, explicit: Option<PathBuf>, root: Option<&Path>) -> Self {
        let filename = format!("native-{}-{}.jsonl", epoch_ms(), std::process::id());
        let implicit = explicit.is_none();
        let path = explicit.or_else(|| root.map(|path| path.join(&filename)));
        let (Some(target), root) = (path.as_ref(), root.filter(|_| implicit).map(Path::to_owned))
        else {
            return Self {
                log: Log::default(),
                path: None,
            };
        };
        let target = target.to_owned();
        let (sender, receiver) = mpsc::sync_channel::<Value>(256);
        let stream = Arc::new(Stream {
            process_lead_ms: process_lead_ms(entry),
            start: entry,
            sender,
            dropped: AtomicU64::new(0),
            sequence: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
            writer_failed: AtomicBool::new(false),
            acknowledged: AtomicU64::new(0),
        });
        let weak = Arc::downgrade(&stream);
        thread::spawn(move || {
            let target = if let Some(root) = root {
                match settings::guard(&root) {
                    Ok(root) => root.join(filename),
                    Err(_) => {
                        if let Some(stream) = weak.upgrade() {
                            stream.writer_failed.store(true, Ordering::Relaxed);
                        }
                        return;
                    }
                }
            } else {
                target
            };
            let Ok(file) = create_log(&target) else {
                if let Some(stream) = weak.upgrade() {
                    stream.writer_failed.store(true, Ordering::Relaxed);
                }
                return;
            };
            let mut file = BufWriter::new(file);
            let mut startup = Vec::new();
            let mut startup_written = false;
            let mut report_at = Instant::now();
            let mut disk_budget = 2 * 1024 * 1024;
            loop {
                let record = match receiver.recv_timeout(Duration::from_millis(400)) {
                    Ok(value) => value,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if weak
                            .upgrade()
                            .is_none_or(|stream| stream.stopped.load(Ordering::Relaxed))
                        {
                            break;
                        }
                        continue;
                    }
                };
                let serialized = record.to_string();
                if serialized.len() + 1 > disk_budget {
                    let _ = writeln!(file, "{{\"stage\":\"log_limit_reached\"}}");
                    let _ = file.flush();
                    if let Some(stream) = weak.upgrade() {
                        stream.writer_failed.store(true, Ordering::Relaxed);
                    }
                    break;
                }
                disk_budget -= serialized.len() + 1;
                if writeln!(file, "{serialized}")
                    .and_then(|()| file.flush())
                    .is_err()
                {
                    if let Some(stream) = weak.upgrade() {
                        stream.writer_failed.store(true, Ordering::Relaxed);
                    }
                    break;
                }
                if !startup_written && startup.len() < 32 {
                    startup.push(record.clone());
                    if record["stage"] == "preview_first_draw"
                        || record["stage"] == "startup_summary"
                    {
                        startup_written = true;
                        if let Ok(summary) = create_log(&target.with_extension("startup.json")) {
                            let _ = serde_json::to_writer(summary, &startup);
                        }
                    }
                }
                if report_at.elapsed() >= Duration::from_secs(1) {
                    report_at = Instant::now();
                    if let Some(stream) = weak.upgrade() {
                        let dropped = stream.dropped.swap(0, Ordering::Relaxed);
                        if dropped > 0 {
                            let _ = writeln!(
                                file,
                                "{{\"stage\":\"queue_dropped\",\"count\":{dropped}}}"
                            );
                            let _ = file.flush();
                        }
                    }
                }
            }
        });
        let log = Log(Some(stream));
        log.event(
            "entry",
            json!({"schema": 2, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION")}),
        );
        Self { log, path }
    }

    pub fn observe(&self, window: HWND) {
        let Some(stream) = &self.log.0 else { return };
        let log = self.log.clone();
        let stream = Arc::clone(stream);
        let window = window.0 as usize;
        let ui_thread = unsafe { GetCurrentThreadId() };
        thread::spawn(move || {
            let cpu = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, ui_thread) }
                .ok()
                .map(ThreadClock);
            let mut last_report = None::<Instant>;
            let mut id = 1;
            while !stream.stopped.load(Ordering::Relaxed) {
                let cpu_at_send = cpu.as_ref().and_then(ThreadClock::read);
                if unsafe {
                    PostMessageW(
                        Some(HWND(window as *mut _)),
                        HEARTBEAT,
                        WPARAM(id as usize),
                        LPARAM(0),
                    )
                }
                .is_err()
                {
                    break;
                }
                let sent = Instant::now();
                let mut reported = false;
                loop {
                    thread::sleep(Duration::from_millis(250));
                    if stream.stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    let pending = sent.elapsed();
                    if stream.acknowledged.load(Ordering::Relaxed) >= id {
                        if reported {
                            log.event(
                                "ui_heartbeat_recovered",
                                json!({"heartbeat": id, "elapsed_ms": pending.as_millis()}),
                            );
                        }
                        break;
                    }
                    if pending >= Duration::from_secs(1)
                        && last_report.is_none_or(|last| last.elapsed() >= Duration::from_secs(3))
                    {
                        reported = true;
                        last_report = Some(Instant::now());
                        let cpu_ms = cpu_at_send.and_then(|start| {
                            cpu.as_ref()?
                                .read()
                                .map(|now| now.saturating_sub(start) as f64 / 10_000.0)
                        });
                        log.event(
                            "ui_heartbeat_pending",
                            json!({"heartbeat": id, "elapsed_ms": pending.as_millis(), "ui_thread": ui_thread, "ui_cpu_ms": cpu_ms}),
                        );
                    }
                }
                id += 1;
            }
        });
    }
}

struct ThreadClock(HANDLE);

impl ThreadClock {
    fn read(&self) -> Option<u64> {
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe {
            GetThreadTimes(self.0, &mut created, &mut exited, &mut kernel, &mut user).ok()?;
        }
        let ticks =
            |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        Some(ticks(kernel) + ticks(user))
    }
}

impl Drop for ThreadClock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl Drop for Diagnostics {
    fn drop(&mut self) {
        if let Some(stream) = &self.log.0 {
            stream.stopped.store(true, Ordering::Relaxed);
        }
    }
}

fn create_log(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
