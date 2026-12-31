//! Presentation only. DWM advances each finite curve after one commit.
//! Neither keyboard delivery nor pane geometry waits on an animation frame.
use super::*;
use crate::{Window, app, appearance, editor, repaint};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::mpsc,
    time::Duration,
};
use windows::Win32::{
    Graphics::{
        Direct2D::Common::D2D_RECT_F,
        DirectComposition::IDCompositionAnimation,
        Dxgi::{Common::DXGI_ALPHA_MODE_PREMULTIPLIED, IDXGIDevice3},
    },
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

#[path = "motion/feedback.rs"]
mod feedback;
#[path = "motion/panes.rs"]
mod panes;

pub use feedback::{after_preview, navigate, picture, source_jump, task};
pub use panes::{mode, sidebar};

pub const TIMER: usize = 0x6d31;
pub const SAVE_TIMER: usize = 0x6d32;
const MAX_PIXELS: i64 = 4_300_000;
const PANEL: f32 = 0.235;
struct Graphics {
    gpu: ID3D11Device,
    device: IDCompositionDevice,
    solids: RefCell<Vec<(appearance::Color, IDCompositionSurface)>>,
}

impl Graphics {
    fn new(gpu: ID3D11Device, device: IDCompositionDevice) -> Self {
        Self {
            gpu,
            device,
            solids: RefCell::default(),
        }
    }

    fn upload(&self, width: u32, height: u32, data: &[u8]) -> Result<IDCompositionSurface> {
        if (u64::from(width) * u64::from(height)).checked_mul(4) != Some(data.len() as u64)
            || data.is_empty()
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        unsafe {
            let surface = self.device.CreateSurface(
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )?;
            upload_pixels(&self.gpu, &surface, width, height, data.as_ptr())?;
            Ok(surface)
        }
    }

    fn solid(&self, color: appearance::Color) -> Result<IDCompositionSurface> {
        // The veil, edge and backing reuse the same colors on each toggle.
        // Only the immutable pixel is shared. Every visual, transform, clip
        // and animation is still local to its scene and creating device.
        if let Some((_, surface)) = self.solids.borrow().iter().find(|(c, _)| *c == color) {
            return Ok(surface.clone());
        }
        let [red, green, blue] = color.0;
        let surface = self.upload(1, 1, &[blue, green, red, 255])?;
        let mut solids = self.solids.borrow_mut();
        if solids.len() == 4 {
            solids.remove(0);
        }
        solids.push((color, surface.clone()));
        Ok(surface)
    }

    fn trim(&self) {
        self.solids.borrow_mut().clear();
        // Let the driver release temporary allocations without making the
        // first interaction after restore create a new device on the UI thread.
        if let Ok(dxgi) = self.gpu.cast::<IDXGIDevice3>() {
            unsafe { dxgi.Trim() };
        }
    }
}

thread_local! {
    static GPU: RefCell<Option<mpsc::Receiver<ID3D11Device>>> = const { RefCell::new(None) };
    static DEV: RefCell<Option<Rc<Graphics>>> = const { RefCell::new(None) };
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
    static SAVED: Cell<Option<(HWND, Instant)>> = const { Cell::new(None) };
    static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
}
pub fn enabled() -> bool {
    let mut on = 0i32;
    !appearance::current().high_contrast()
        && unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(std::ptr::from_mut(&mut on).cast()),
                Default::default(),
            )
            .is_ok()
                && on != 0
        }
}

// Driver setup can take much longer than a key press. Never create a device
// synchronously from a hover, navigation or layout handler.
pub fn warm() {
    if !enabled() || DEV.with_borrow(Option::is_some) || GPU.with_borrow(Option::is_some) {
        return;
    }
    let (tx, rx) = mpsc::sync_channel(1);
    if std::thread::Builder::new()
        .name("wimd-composition".into())
        .spawn(move || {
            if let Ok(gpu) = create_gpu() {
                let _ = tx.send(gpu);
            }
        })
        .is_ok()
    {
        GPU.set(Some(rx))
    }
}
fn graphics() -> Option<Rc<Graphics>> {
    if let Some(g) = DEV.with_borrow(Clone::clone) {
        // Device loss invalidates its targets too. Drop them and prepare a
        // replacement off-thread while this interaction uses ordinary paints.
        if unsafe { g.device.CheckDeviceState().is_ok_and(|ok| ok.as_bool()) } {
            return Some(g);
        }
        stop();
        DEV.set(None);
        warm();
        return None;
    }
    let gpu = GPU.with_borrow(|rx| rx.as_ref()?.try_recv().ok())?;
    GPU.set(None);
    let dxgi: IDXGIDevice = gpu.cast().ok()?;
    let device = unsafe { DCompositionCreateDevice(&dxgi).ok()? };
    let graphics = Rc::new(Graphics::new(gpu, device));
    DEV.set(Some(graphics.clone()));
    Some(graphics)
}
pub(super) fn gpu() -> Option<ID3D11Device> {
    graphics().map(|g| g.gpu.clone())
}

pub fn trim() {
    if let Some(g) = DEV.with_borrow(Clone::clone) {
        g.trim();
    }
}

struct Active {
    device: IDCompositionDevice,
    target: IDCompositionTarget,
    host: HWND,
    deadline: Instant,
}
pub fn stop() {
    feedback::cancel();
    if let Some(a) = ACTIVE.take() {
        unsafe {
            let _ = KillTimer(Some(a.host), TIMER);
            let _ = a.target.SetRoot(None::<&IDCompositionVisual>);
            let _ = a.device.Commit();
        }
    }
}
pub fn expire(host: HWND) {
    if ACTIVE.with_borrow(|a| {
        a.as_ref()
            .is_some_and(|a| a.host == host && Instant::now() >= a.deadline)
    }) {
        stop()
    }
}
pub fn stop_owner(hwnd: HWND) {
    if ACTIVE.with_borrow(|a| a.as_ref().is_some_and(|a| a.host == hwnd)) {
        stop()
    }
}
fn interrupts(msg: u32, key: usize) -> bool {
    // Holding Alt over a reverse jump produces repeated WM_SYSKEYDOWN.
    // A modifier alone changes no content or geometry. Keep dispatching it
    // normally, and let the actual shortcut, click, edit or scroll cancel.
    if matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN) {
        return !matches!(key, 0x10..=0x12 | 0xa0..=0xa5); // Shift, Ctrl, Alt (including L/R)
    }
    matches!(
        msg,
        WM_LBUTTONDOWN
            | WM_RBUTTONDOWN
            | WM_MBUTTONDOWN
            | WM_NCLBUTTONDOWN
            | WM_CHAR
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
            | WM_IME_STARTCOMPOSITION
    )
}

pub fn input(msg: u32, key: usize) {
    if interrupts(msg, key) {
        stop()
    }
}

#[test]
fn modifier_repeats_keep_motion_but_real_input_interrupts() {
    for key in [0x10, 0x11, 0x12, 0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5] {
        assert!(!interrupts(WM_SYSKEYDOWN, key));
        assert!(!interrupts(WM_KEYDOWN, key));
    }
    assert!(!interrupts(WM_SYSKEYUP, 0x12));
    assert!(interrupts(WM_SYSKEYDOWN, 0x25));
    assert!(interrupts(WM_KEYDOWN, 0x27));
    for msg in [
        WM_LBUTTONDOWN,
        WM_MOUSEWHEEL,
        WM_CHAR,
        WM_IME_STARTCOMPOSITION,
    ] {
        assert!(interrupts(msg, 0x12));
    }
}
pub fn shutdown(host: HWND) {
    stop();
    clear_save(host);
    DEV.set(None);
    GPU.set(None);
}
pub fn saved(w: Window) {
    clear_save(w.host);
    if enabled()
        && unsafe {
            IsWindowVisible(w.save_button).as_bool()
                && SetTimer(Some(w.host), SAVE_TIMER, 650, None) != 0
        }
    {
        SAVED.set(Some((w.save_button, Instant::now())));
        repaint::control(w.save_button)
    }
}
pub fn is_saved(button: HWND) -> bool {
    SAVED.get().is_some_and(|(b, _)| b == button)
}
pub fn expire_save(host: HWND) {
    // A WM_TIMER already in the queue can belong to the previous save.
    if SAVED
        .get()
        .is_some_and(|(_, at)| at.elapsed() >= Duration::from_millis(630))
    {
        clear_save(host)
    }
}
pub fn clear_save(host: HWND) {
    if let Some((button, _)) = SAVED.take() {
        unsafe {
            let _ = KillTimer(Some(host), SAVE_TIMER);
        }
        repaint::control(button)
    }
}
fn active(host: HWND) -> bool {
    (unsafe { IsWindowVisible(host).as_bool() && !IsIconic(host).as_bool() }) && enabled()
}
fn client(host: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe {
        GetClientRect(host, &mut r).ok()?;
    }
    (r.right > 0 && r.bottom > 0).then_some(r)
}
fn rect(host: HWND, control: HWND) -> Option<RECT> {
    let r = client(control)?;
    unsafe {
        if !IsWindowVisible(control).as_bool() {
            return None;
        }
        let mut p = POINT::default();
        MapWindowPoints(Some(control), Some(host), std::slice::from_mut(&mut p));
        Some(RECT {
            left: p.x,
            top: p.y,
            right: p.x + r.right,
            bottom: p.y + r.bottom,
        })
    }
}

fn curve(
    d: &IDCompositionDevice,
    from: f32,
    to: f32,
    seconds: f32,
) -> Result<IDCompositionAnimation> {
    let delta = to - from;
    // Cubic ease-out is monotone, including when played in reverse.
    unsafe {
        let a = d.CreateAnimation()?;
        a.AddCubic(
            0.,
            from,
            3. * delta / seconds,
            -3. * delta / seconds.powi(2),
            delta / seconds.powi(3),
        )?;
        a.End(seconds.into(), to)?;
        Ok(a)
    }
}
fn fade(
    d: &IDCompositionDevice,
    v: &IDCompositionVisual,
    alpha: f32,
    hold: f32,
    end: f32,
) -> Result<()> {
    unsafe {
        let group = d.CreateEffectGroup()?;
        let a = d.CreateAnimation()?;
        if hold > 0. {
            a.AddCubic(0., alpha, 0., 0., 0.)?;
        }
        a.AddCubic(hold.into(), alpha, -alpha / (end - hold), 0., 0.)?;
        a.End(end.into(), 0.)?;
        group.SetOpacity(&a)?;
        v.SetEffect(&group)
    }
}
fn keep(
    host: HWND,
    device: &IDCompositionDevice,
    target: &IDCompositionTarget,
    seconds: f32,
) -> Result<()> {
    let duration = Duration::from_secs_f32(seconds) + Duration::from_millis(32);
    unsafe {
        if SetTimer(Some(host), TIMER, duration.as_millis() as u32, None) == 0 {
            return Err(Error::from_thread());
        }
        if let Err(error) = device.Commit() {
            let _ = KillTimer(Some(host), TIMER);
            return Err(error);
        }
    }
    ACTIVE.set(Some(Active {
        host,
        target: target.clone(),
        device: device.clone(),
        deadline: Instant::now() + Duration::from_secs_f32(seconds),
    }));
    Ok(())
}

struct Scene<'a> {
    graphics: &'a Graphics,
    host: HWND,
    root: IDCompositionVisual,
}
impl<'a> Scene<'a> {
    fn block(&self, r: RECT, color: appearance::Color) -> Result<IDCompositionVisual> {
        let v = self.add(&self.graphics.solid(color)?)?;
        unsafe {
            let scale = self.graphics.device.CreateScaleTransform()?;
            scale.SetScaleX2((r.right - r.left) as f32)?;
            scale.SetScaleY2((r.bottom - r.top) as f32)?;
            v.SetTransform(&scale)?;
            v.SetOffsetX2(r.left as f32)?;
            v.SetOffsetY2(r.top as f32)?;
        }
        Ok(v)
    }
    fn new(host: HWND, graphics: &'a Graphics) -> Result<Self> {
        let root = unsafe { graphics.device.CreateVisual()? };
        Ok(Self {
            graphics,
            host,
            root,
        })
    }
    fn add(&self, surface: &IDCompositionSurface) -> Result<IDCompositionVisual> {
        unsafe {
            let v = self.graphics.device.CreateVisual()?;
            v.SetContent(surface)?;
            // With a null reference FALSE inserts at the front. An inverted
            // stack leaves the canvas above the photo until the final frame.
            self.root
                .AddVisual(&v, false, None::<&IDCompositionVisual>)?;
            Ok(v)
        }
    }
    fn pixels(&self, width: u32, height: u32, data: &[u8]) -> Result<IDCompositionVisual> {
        self.add(&self.graphics.upload(width, height, data)?)
    }
    fn show(&self, seconds: f32) -> Result<()> {
        unsafe {
            let target = self.graphics.device.CreateTargetForHwnd(self.host, true)?;
            target.SetRoot(&self.root)?;
            keep(self.host, &self.graphics.device, &target, seconds)
        }
    }
    fn snapshot(&self, area: RECT) -> Result<IDCompositionSurface> {
        let frame = ClientFrame::read(self.host, Some(area))?;
        unsafe {
            let surface = self.graphics.device.CreateSurface(
                frame.width,
                frame.height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_IGNORE,
            )?;
            frame.upload(&self.graphics.gpu, &surface)?;
            Ok(surface)
        }
    }
}
fn play(host: HWND, name: &str, run: impl FnOnce(&Scene) -> Result<()>) {
    stop();
    if !active(host) {
        return;
    }
    let start = Instant::now();
    let Some(g) = graphics() else { return };
    let result = Scene::new(host, &g).and_then(|s| run(&s));
    if result.is_err() {
        g.solids.borrow_mut().clear();
    }
    log_submission(name, start, result);
}

fn log_submission(kind: &str, start: Instant, result: Result<()>) {
    app::log_event(
        "motion_present",
        serde_json::json!({
            "kind": kind,
            "ms": start.elapsed().as_secs_f64() * 1000.,
            "hresult": result.err().map(|e| e.code().0),
        }),
    );
}

fn within_budget(r: RECT) -> bool {
    let width = i64::from(r.right) - i64::from(r.left);
    let height = i64::from(r.bottom) - i64::from(r.top);
    width > 0 && height > 0 && width <= MAX_PIXELS / height
}

pub(super) fn reveal(frame: &mut ThemeFrame) {
    let Some(host) = app::App::host() else { return };
    let Some(index) = frame.windows.iter().position(|w| w.hwnd == host) else {
        return;
    };
    let Some(r) = client(host).filter(|r| within_budget(*r) && active(host)) else {
        return;
    };
    let start = Instant::now();
    let d = &frame.device;
    let old = &frame.windows[index];
    let scene = Scene {
        host,
        // Cold startup can finish warming another device between retain
        // and reveal. D3D resources must stay on their creating device.
        graphics: &Graphics::new(frame.gpu.clone(), d.clone()),
        root: old.visual.clone(),
    };
    let result = (|| unsafe {
        let next = scene.add(&scene.snapshot(r)?)?;
        let mut origin = POINT::default();
        if GetCursorPos(&mut origin).is_err()
            || !ScreenToClient(host, &mut origin).as_bool()
            || !PtInRect(&r, origin).as_bool()
        {
            origin = POINT {
                x: r.right - 32,
                y: 32,
            };
        }
        let (x, y) = (origin.x as f32, origin.y as f32);
        let radius = x.max(r.right as f32 - x).hypot(y.max(r.bottom as f32 - y)) + 2.;
        let clip = d.CreateRectangleClip()?;
        let duration = 0.38;
        let arc = curve(d, 0., radius, duration)?;
        clip.SetLeft(&curve(d, x, x - radius, duration)?)?;
        clip.SetRight(&curve(d, x, x + radius, duration)?)?;
        clip.SetTop(&curve(d, y, y - radius, duration)?)?;
        clip.SetBottom(&curve(d, y, y + radius, duration)?)?;
        clip.SetTopLeftRadiusX(&arc)?;
        clip.SetTopLeftRadiusY(&arc)?;
        clip.SetBottomLeftRadiusX(&arc)?;
        clip.SetBottomLeftRadiusY(&arc)?;
        clip.SetTopRightRadiusX(&arc)?;
        clip.SetTopRightRadiusY(&arc)?;
        clip.SetBottomRightRadiusX(&arc)?;
        clip.SetBottomRightRadiusY(&arc)?;
        next.SetClip(&clip)?;
        keep(host, d, &old.target, duration)
    })();
    if result.is_ok() {
        frame.windows.remove(index);
    }
    log_submission("theme", start, result);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_counts_only_changed_pixels_and_rejects_empty_or_oversized_rectangles() {
        let strip = RECT {
            left: 4000,
            right: 5000,
            top: 100,
            bottom: 4400,
        };
        assert!(within_budget(strip));
        assert!(!within_budget(RECT {
            right: 5001,
            ..strip
        }));
        assert!(!within_budget(RECT {
            bottom: 100,
            ..strip
        }));
        assert!(!within_budget(RECT {
            left: i32::MIN,
            right: i32::MAX,
            ..strip
        }));
    }
}
