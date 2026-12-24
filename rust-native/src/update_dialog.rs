//! The UI owns the update session. Workers never send to a recycled HWND.
use super::{Asset, install, lookup, valid};
use crate::{appearance, chrome_paint, remote_image, repaint};
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            WindowsAndMessaging::*,
        },
    },
    core::PCWSTR,
};

type Failure = &'static str;
enum Job {
    Check,
    Download(Asset),
    Install(Asset, Vec<u8>),
}
enum Outcome {
    Checked(Option<Asset>),
    Verified(Vec<u8>),
    Started,
}
#[derive(Default)]
struct Transfer {
    cancelled: AtomicBool,
    bytes: AtomicUsize,
    verifying: AtomicBool,
}
impl Transfer {
    fn report(&self, bytes: usize) -> bool {
        self.bytes.store(bytes, Ordering::Relaxed);
        !self.cancelled.load(Ordering::Relaxed)
    }
}
fn run(job: Job, t: &Transfer) -> Result<Outcome, Failure> {
    match job {
        Job::Check => lookup(&|_| !t.cancelled.load(Ordering::Relaxed)).map(Outcome::Checked),
        Job::Download(asset) => {
            let data = remote_image::release(&asset.url, asset.size, &|n| t.report(n))
                .map_err(|_| "下载中断或来源不受信任，请检查网络后重试。")?;
            t.verifying.store(true, Ordering::Release);
            if !valid(&asset, &data) {
                return Err("大小或 SHA-256 不匹配，安装包已丢弃。");
            }
            Ok(Outcome::Verified(data))
        }
        Job::Install(asset, data) => install(asset, data).map(|_| Outcome::Started),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Checking,
    Current,
    Offer,
    Downloading,
    Verifying,
    Ready,
    Installing,
    Failed(Failure),
}
struct Session {
    window: HWND,
    silent: bool,
    phase: Phase,
    asset: Option<Asset>,
    verified: Option<Vec<u8>>,
    transfer: Arc<Transfer>,
    received: usize,
    rx: Option<Receiver<Result<Outcome, Failure>>>,
    palette: appearance::Palette,
}
impl Drop for Session {
    fn drop(&mut self) {
        // A blocked WinHTTP call can finish after close. Its result belongs to
        // this receiver only and can never advance a later update session.
        self.transfer.cancelled.store(true, Ordering::Relaxed);
    }
}
#[cfg(test)]
thread_local! {static SIMULATE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
impl Session {
    fn start(&mut self, job: Job) {
        self.phase = match &job {
            Job::Check => Phase::Checking,
            Job::Download(_) => Phase::Downloading,
            Job::Install(..) => Phase::Installing,
        };
        self.received = 0;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.transfer = Arc::default();
        let t = self.transfer.clone();
        let worker = run;
        #[cfg(test)]
        let worker: fn(Job, &Transfer) -> Result<Outcome, Failure> = if SIMULATE.get() {
            tests::simulate
        } else {
            worker
        };
        let _ = std::thread::Builder::new()
            .name("wimd-update".into())
            .spawn(move || {
                let _ = tx.send(worker(job, &t));
            });
    }
    fn primary(&mut self) -> bool {
        // Ignore stale clicks and Enter while a job owns the action.
        match self.phase {
            Phase::Failed(_) => {
                self.asset = None;
                self.start(Job::Check);
            }
            Phase::Offer => {
                if let Some(a) = self.asset.clone() {
                    self.start(Job::Download(a))
                }
            }
            Phase::Ready => {
                if let (Some(a), Some(data)) = (self.asset.clone(), self.verified.take()) {
                    self.start(Job::Install(a, data))
                }
            }
            _ => return false,
        }
        true
    }
    fn finish(&mut self, result: Result<Outcome, Failure>) -> Change {
        self.rx = None;
        if matches!(result, Ok(Outcome::Started))
            || (self.silent && !matches!(result, Ok(Outcome::Checked(Some(_)))))
        {
            return Change::Close;
        }
        self.silent = false;
        self.phase = match result {
            Ok(Outcome::Checked(Some(a))) => {
                self.asset = Some(a);
                Phase::Offer
            }
            Ok(Outcome::Checked(None)) => Phase::Current,
            Ok(Outcome::Verified(data)) => {
                self.verified = Some(data);
                Phase::Ready
            }
            Err(msg) => Phase::Failed(msg),
            Ok(Outcome::Started) => unreachable!(),
        };
        Change::Refresh
    }
    fn poll(&mut self) -> Change {
        let Some(rx) = self.rx.as_ref() else {
            return Change::None;
        };
        match rx.try_recv() {
            Ok(result) => self.finish(result),
            Err(TryRecvError::Disconnected) => self.finish(Err("更新任务意外结束，请重新检查。")),
            Err(TryRecvError::Empty) => {
                let n = self.transfer.bytes.load(Ordering::Relaxed);
                if self.phase == Phase::Downloading
                    && self.transfer.verifying.load(Ordering::Acquire)
                {
                    self.phase = Phase::Verifying;
                    return Change::Refresh;
                }
                if self.phase == Phase::Downloading && self.received != n {
                    self.received = n;
                    return Change::Paint;
                }
                Change::None
            }
        }
    }
}
#[derive(PartialEq, Debug)]
enum Change {
    None,
    Paint,
    Refresh,
    Close,
}
thread_local! {static DIALOG:RefCell<Option<Session>>=const{RefCell::new(None)};}
fn window() -> Option<HWND> {
    DIALOG.with_borrow(|s| s.as_ref().map(|s| s.window))
}

pub fn route(msg: &MSG) -> bool {
    if !(WM_KEYFIRST..=WM_KEYLAST).contains(&msg.message) {
        return false;
    }
    let Some(h) = window() else { return false };
    unsafe {
        (msg.hwnd == h || IsChild(h, msg.hwnd).as_bool()) && IsDialogMessageW(h, msg).as_bool()
    }
}

pub fn check(owner: HWND, automatic: bool) {
    if let Some(h) = window() {
        if !automatic {
            DIALOG.with_borrow_mut(|s| s.as_mut().unwrap().silent = false);
            refresh(h);
            unsafe {
                let _ = SetForegroundWindow(h);
            }
        }
        return;
    }
    let Ok(h) = create(owner) else {
        if !automatic {
            crate::app::status("无法打开更新窗口。")
        }
        return;
    };
    let mut s = Session {
        window: h,
        silent: automatic,
        phase: Phase::Checking,
        asset: None,
        verified: None,
        transfer: Arc::default(),
        received: 0,
        rx: None,
        palette: appearance::current(),
    };
    s.start(Job::Check);
    DIALOG.replace(Some(s));
    refresh(h);
}

fn create(owner: HWND) -> windows::core::Result<HWND> {
    // Hidden on creation: background checks must not steal focus or flash.
    let mut t: Vec<u16> = vec![0x08c0, 0x82c8, 0, 0, 2, 0, 0, 300, 148, 0, 0];
    t.extend("WIMD 更新".encode_utf16().chain([0, 9]));
    t.extend("Microsoft YaHei UI".encode_utf16().chain([0]));
    for (id, x, label) in [(2, 220, "取消"), (1, 150, "下载更新")] {
        if !t.len().is_multiple_of(2) {
            t.push(0);
        }
        t.extend([11, 0x5001, 0, 0, x, 115, 66, 21, id, 0xffff, 0x80]);
        t.extend(label.encode_utf16().chain([0, 0]));
    }
    let mut words = vec![0u32; t.len().div_ceil(2)];
    unsafe {
        std::ptr::copy_nonoverlapping(t.as_ptr(), words.as_mut_ptr().cast(), t.len());
        CreateDialogIndirectParamW(
            None,
            words.as_ptr().cast(),
            Some(owner),
            Some(proc),
            LPARAM(0),
        )
    }
}
fn refresh(h: HWND) {
    let Some((phase, silent)) = DIALOG.with_borrow(|s| s.as_ref().map(|s| (s.phase, s.silent)))
    else {
        return;
    };
    unsafe {
        if SetTimer(
            Some(h),
            1,
            if matches!(
                phase,
                Phase::Checking | Phase::Downloading | Phase::Verifying | Phase::Installing
            ) {
                50
            } else {
                400
            },
            None,
        ) == 0
        {
            let _ = DestroyWindow(h);
            return;
        }
        if silent {
            return;
        }
        let (primary, cancel) = match phase {
            Phase::Offer => ("下载更新", "稍后"),
            Phase::Ready => ("启动安装", "稍后"),
            Phase::Failed(_) => ("重新检查", "关闭"),
            Phase::Current => ("", "关闭"),
            Phase::Installing => ("", ""),
            _ => ("", "取消"),
        };
        for (id, label) in [(1, primary), (2, cancel)] {
            if let Ok(b) = GetDlgItem(Some(h), id) {
                let text: Vec<_> = label.encode_utf16().chain([0]).collect();
                let _ = SetWindowTextW(b, PCWSTR(text.as_ptr()));
                let _ = ShowWindow(b, if label.is_empty() { SW_HIDE } else { SW_SHOWNA });
                repaint::control(b);
            }
        }
        repaint::control(h);
        if !IsWindowVisible(h).as_bool() {
            let _ = ShowWindow(h, SW_SHOWNORMAL);
        }
        // Never give the install action implicit consent via a second Enter.
        if GetForegroundWindow() == h
            && let Ok(b) = GetDlgItem(Some(h), 2)
            && GetFocus() != b
            && !cancel.is_empty()
        {
            let _ = SetFocus(Some(b));
        }
    }
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    unsafe {
        match m {
            WM_INITDIALOG => {
                appearance::window_frame(h);
                for id in [1, 2] {
                    if let Ok(b) = GetDlgItem(Some(h), id) {
                        appearance::initialize_child(b, appearance::BUTTON);
                        if id == 1 {
                            appearance::set_button_role(b, appearance::ButtonRole::Primary);
                        }
                    }
                }
                1
            }
            WM_TIMER if w.0 == 1 => {
                let (change, theme) = DIALOG.with_borrow_mut(|s| {
                    let Some(s) = s.as_mut() else {
                        return (Change::None, false);
                    };
                    let changed = s.palette != appearance::current();
                    s.palette = appearance::current();
                    (s.poll(), changed)
                });
                if theme {
                    appearance::window_frame(h);
                }
                match change {
                    Change::Close => {
                        let _ = DestroyWindow(h);
                    }
                    Change::Refresh => refresh(h),
                    _ if theme => refresh(h),
                    Change::Paint => repaint::control(h),
                    _ => {}
                }
                1
            }
            WM_CLOSE | WM_COMMAND if m == WM_CLOSE || w.0 & 0xffff == 2 => {
                if !DIALOG.with_borrow(|s| s.as_ref().is_some_and(|s| s.phase == Phase::Installing))
                {
                    let _ = DestroyWindow(h);
                }
                1
            }
            WM_COMMAND if w.0 & 0xffff == 1 && w.0 >> 16 == 0 => {
                if DIALOG.with_borrow_mut(|s| s.as_mut().is_some_and(Session::primary)) {
                    refresh(h);
                }
                1
            }
            WM_DESTROY => {
                #[cfg(test)]
                if SIMULATE.get() {
                    // A cross-thread BM_CLICK is sent inside GetMessage. Wake
                    // the isolated test pump after destroying its only window.
                    PostQuitMessage(0);
                }
                let _ = KillTimer(Some(h), 1);
                DIALOG.take();
                1
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut r = RECT::default();
                let _ = GetClientRect(h, &mut r);
                let dpi = GetDpiForWindow(h) as i32;
                DIALOG.with_borrow(|s| {
                    if let Some(s) = s {
                        chrome_paint::buffered(dc, &r, s.palette.chrome, |dc| paint(s, dc, r, dpi));
                    }
                });
                let _ = EndPaint(h, &ps);
                1
            }
            WM_CTLCOLORDLG => appearance::brush(false).0 as isize,
            WM_CTLCOLORBTN => appearance::button_background().0,
            WM_DRAWITEM => appearance::paint_button(l).0,
            _ => 0,
        }
    }
}

fn paint(s: &Session, dc: HDC, r: RECT, dpi: i32) {
    let p = s.palette;
    let scale = |n: i32| n * dpi / 96;
    let pad = scale(22);
    let right = r.right - pad;
    let y = |n: i32| n * r.bottom / 148;
    let rect = |left, top, right, bottom| RECT {
        left,
        top: y(top),
        right,
        bottom: y(bottom),
    };
    let text = |value: &str, mut area: RECT, size: i32, color: appearance::Color, align| unsafe {
        let font = appearance::interface_font(dpi, size);
        let prev = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color.rgb());
        DrawTextW(
            dc,
            &mut value.encode_utf16().collect::<Vec<_>>(),
            &mut area,
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | align,
        );
        SelectObject(dc, prev);
        let _ = DeleteObject(font.into());
    };
    let (title, detail) = match s.phase {
        Phase::Checking => ("正在检查更新", "正在连接 GitHub，获取最新正式版信息。"),
        Phase::Current => ("已是最新版本", "当前使用的是最新正式版。"),
        Phase::Offer => ("发现新版本", "下载完成后会先校验安装包，再由你确认安装。"),
        Phase::Downloading => (
            "正在下载更新",
            if s.received == 0 {
                "正在连接下载服务器…"
            } else {
                "可以继续编辑文档，下载完成后会在这里提示。"
            },
        ),
        Phase::Verifying => ("正在校验安装包", "正在核对文件大小和 SHA-256。"),
        Phase::Ready => (
            "更新已就绪",
            "校验通过。安装可能需要关闭 WIMD，请先保存文档。",
        ),
        Phase::Installing => ("正在启动安装程序", "正在写入并再次校验安装文件。"),
        Phase::Failed(message) => ("更新未完成", message),
    };
    text(title, rect(pad, 8, right, 30), 20, p.ink, DT_LEFT);
    text(detail, rect(pad, 30, right, 47), 13, p.muted, DT_LEFT);
    let card = rect(pad, 54, right, 103);
    chrome_paint::rounded(dc, &card, 10., dpi, p.editor, Some(p.border));
    let left = pad + scale(16);
    let end = right - scale(16);
    let version = format!("WIMD  v{}", env!("CARGO_PKG_VERSION"));
    let label = s
        .asset
        .as_ref()
        .map_or(version.clone(), |a| format!("WIMD  {}", a.tag));
    let line = rect(left, 59, end, 79);
    text(&label, line, 15, p.ink, DT_LEFT);
    if let Some(a) = &s.asset {
        let n = if matches!(s.phase, Phase::Verifying | Phase::Ready | Phase::Installing) {
            a.size
        } else {
            s.received
        };
        let amount = if s.phase == Phase::Downloading {
            format!(
                "{:.1} / {:.1} MiB   {}%",
                n as f64 / 1048576.,
                a.size as f64 / 1048576.,
                n * 100 / a.size
            )
        } else {
            format!("{:.1} MiB", a.size as f64 / 1048576.)
        };
        text(&amount, line, 13, p.accent, DT_RIGHT);
        if matches!(
            s.phase,
            Phase::Downloading | Phase::Verifying | Phase::Ready | Phase::Installing
        ) {
            let track = rect(left, 85, end, 90);
            chrome_paint::rounded(dc, &track, 4., dpi, p.editor.mix(p.accent, 18), None);
            let width = ((end - left) as usize * n / a.size) as i32;
            if width > 0 {
                chrome_paint::rounded(
                    dc,
                    &RECT {
                        right: left + width,
                        ..track
                    },
                    4.,
                    dpi,
                    p.accent,
                    None,
                );
            }
        } else {
            text(
                &format!("当前版本   v{}", env!("CARGO_PKG_VERSION")),
                rect(left, 78, end, 96),
                13,
                p.muted,
                DT_LEFT,
            );
        }
    } else {
        text(
            "Windows   ·   x64",
            rect(left, 78, end, 96),
            13,
            p.muted,
            DT_LEFT,
        );
    }
    text(
        "GitHub 正式版",
        rect(pad, 115, r.right / 2, 136),
        12,
        p.muted,
        DT_LEFT,
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn fixture() -> Asset {
        Asset {
            url: url::Url::parse(super::super::API).unwrap(),
            tag: "v2.3.0".into(),
            name: "sample.exe".into(),
            size: 40 * 1024 * 1024,
            hash: String::new(),
        }
    }
    fn session(silent: bool) -> Session {
        Session {
            window: HWND::default(),
            phase: Phase::Checking,
            silent,
            asset: None,
            verified: None,
            transfer: Arc::default(),
            received: 0,
            rx: None,
            palette: appearance::current(),
        }
    }
    #[test]
    fn silent_only_before_consent() {
        assert_eq!(session(true).finish(Err("offline")), Change::Close);
        assert_eq!(
            session(true).finish(Ok(Outcome::Checked(None))),
            Change::Close
        );
        assert_eq!(session(false).finish(Err("offline")), Change::Refresh);
        let mut s = session(true);
        assert_eq!(
            s.finish(Ok(Outcome::Checked(Some(fixture())))),
            Change::Refresh
        );
        assert!(!s.silent);
        assert_eq!(s.finish(Err("download failed")), Change::Refresh);
        assert_eq!(s.phase, Phase::Failed("download failed"));
    }
    #[test]
    fn transfer_lifecycle() {
        let mut s = session(false);
        let (tx, rx) = mpsc::channel();
        s.rx = Some(rx);
        s.phase = Phase::Downloading;
        let t = s.transfer.clone();
        assert!(t.report(1234));
        assert_eq!(s.poll(), Change::Paint);
        assert_eq!(s.received, 1234);
        assert!(!s.primary());
        t.verifying.store(true, Ordering::Release);
        assert_eq!(s.poll(), Change::Refresh);
        assert_eq!(s.phase, Phase::Verifying);
        tx.send(Ok(Outcome::Verified(vec![1]))).unwrap();
        assert_eq!(s.poll(), Change::Refresh);
        assert_eq!(s.phase, Phase::Ready);
        drop(s);
        assert!(!t.report(2000));
        assert!(tx.send(Err("late")).is_err());
    }

    // This worker is compiled only in the test binary. It neither contacts
    // GitHub nor launches a process, including when the user presses Install.
    pub(super) fn simulate(job: Job, t: &Transfer) -> Result<Outcome, Failure> {
        let delay = |ms| std::thread::sleep(Duration::from_millis(ms));
        match job {
            Job::Check => {
                delay(650);
                Ok(Outcome::Checked(Some(fixture())))
            }
            Job::Download(a) => {
                for n in 1..=40 {
                    delay(65);
                    if !t.report(a.size * n / 40) {
                        return Err("cancelled");
                    }
                }
                t.verifying.store(true, Ordering::Release);
                delay(600);
                Ok(Outcome::Verified(vec![]))
            }
            Job::Install(..) => Err("安装器启动失败。"),
        }
    }

    #[test]
    #[ignore = "interactive desktop fixture for qa/update_dialog.py"]
    fn preview_dialog() {
        let out = std::path::PathBuf::from(std::env::var_os("WIMD_DIALOG_TEST").unwrap());
        appearance::activate(
            if out.join("dark").exists() {
                appearance::Theme::Midnight
            } else {
                appearance::Theme::Rose
            }
            .palette(),
        );
        SIMULATE.set(true);
        check(HWND::default(), true);
        let h = window().unwrap();
        assert!(!unsafe { IsWindowVisible(h) }.as_bool());
        check(HWND::default(), false);
        assert_eq!(window(), Some(h));
        std::fs::write(out.join("hwnd"), (h.0 as usize).to_string()).unwrap();
        let start = Instant::now();
        let mut download = None;
        unsafe {
            while window().is_some() {
                assert!(start.elapsed() < Duration::from_secs(25));
                let mut m = MSG::default();
                if GetMessageW(&mut m, None, 0, 0).0 <= 0 {
                    break;
                }
                DIALOG.with_borrow(|s| {
                    if let Some(s) = s
                        && s.phase == Phase::Downloading
                    {
                        download = Some(s.transfer.clone());
                    }
                });
                if !route(&m) {
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
        }
        assert!(window().is_none());
        assert!(!unsafe { IsWindow(Some(h)).as_bool() });
        if out.join("dark").exists() {
            let transfer = download.unwrap();
            assert!(transfer.cancelled.load(Ordering::Relaxed));
            for _ in 0..50 {
                if Arc::strong_count(&transfer) == 1 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(Arc::strong_count(&transfer), 1);
        }
    }
}
