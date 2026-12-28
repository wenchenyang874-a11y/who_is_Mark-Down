//! Modeless native image viewer. All window and Direct2D state belongs to the UI thread.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    sync::Arc,
};

use serde_json::json;
use wimd_markdown::Graphic;
use windows::{
    Win32::{
        Foundation::{ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Direct2D::{
                Common::{D2D_RECT_F, D2D_SIZE_U},
                *,
            },
            Gdi::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{Error, PCWSTR, Result, w},
};

use crate::{
    app,
    appearance::{self, Palette},
    dialog::{self, FileKind},
    document::Failure,
    images::{Original, Picture, SaveFormat},
    preview::create_bitmap,
    settings::PictureWindow,
};

const WINDOW_CLASS: PCWSTR = w!("WimdPictureViewer");
const CANVAS_CLASS: PCWSTR = w!("WimdPictureCanvas");
const FIT: usize = 301;
const ACTUAL: usize = 302;
const ZOOM_OUT: usize = 303;
const ZOOM_IN: usize = 304;
const SAVE_ORIGINAL: usize = 305;
const SAVE_PNG: usize = 306;
const STATUS: usize = 307;
const CANVAS: usize = 308;
const ZOOM_STEP: f32 = 1.25;
const CONTROLS: [(usize, PCWSTR, i32); 6] = [
    (FIT, w!("适应窗口"), 80),
    (ACTUAL, w!("100%"), 61),
    (ZOOM_OUT, w!("−"), 32),
    (ZOOM_IN, w!("+"), 32),
    (SAVE_ORIGINAL, w!("另存原格式…"), 102),
    (SAVE_PNG, w!("另存 PNG…"), 96),
];

thread_local! {
    static VIEWER: RefCell<Option<Viewer>> = const { RefCell::new(None) };
    static LOAD: RefCell<LoadQueue> = const { RefCell::new(LoadQueue { active: 0, pending: None }) };
    static SAVE: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
    static FOLLOWING_OWNER: Cell<bool> = const { Cell::new(false) };
}

pub struct Request {
    pub operation: u64,
    pub graphic: Graphic,
    pub root: Option<PathBuf>,
    pub original: Option<Arc<Original>>,
}

struct LoadQueue {
    active: usize,
    pending: Option<Request>,
}

struct Viewer {
    window: HWND,
    canvas: HWND,
    owner: HWND,
    anchor: Option<OwnerFrame>,
    placement: PictureWindow,
    operation: u64,
    picture: Option<Arc<Picture>>,
    origin: Option<(u64, crate::preview::PictureHit)>,
    viewport: Viewport,
    drag: Option<CanvasDrag>,
    surface: Option<Surface>,
    font: HFONT,
    notice: &'static str,
    drawn: bool,
    paint_failure: Option<i32>,
}

#[derive(Clone, Copy, PartialEq)]
struct OwnerFrame {
    bounds: RECT,
    monitor: HMONITOR,
    work: RECT,
    dpi: i32,
}

impl OwnerFrame {
    fn read(owner: HWND) -> Option<Self> {
        unsafe {
            if IsIconic(owner).as_bool() {
                return None;
            }
            let mut bounds = RECT::default();
            GetWindowRect(owner, &mut bounds).ok()?;
            let monitor = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return None;
            }
            Some(Self {
                bounds,
                monitor,
                work: info.rcWork,
                dpi: GetDpiForWindow(owner).max(96) as i32,
            })
        }
    }

    fn centered(self, placement: PictureWindow) -> RECT {
        let (width, height) = self.fit_size(
            placement.width * self.dpi / 96,
            placement.height * self.dpi / 96,
        );
        let (x, y) = self.center();
        self.place(x - width / 2, y - height / 2, width, height)
    }

    fn center(self) -> (i32, i32) {
        (
            (self.bounds.left + self.bounds.right) / 2,
            (self.bounds.top + self.bounds.bottom) / 2,
        )
    }

    fn fit_size(self, width: i32, height: i32) -> (i32, i32) {
        (
            width.min(self.work.right - self.work.left),
            height.min(self.work.bottom - self.work.top),
        )
    }

    fn place(self, x: i32, y: i32, width: i32, height: i32) -> RECT {
        let left = x.clamp(self.work.left, self.work.right - width);
        let top = y.clamp(self.work.top, self.work.bottom - height);
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
}

#[derive(Clone, Copy)]
enum CanvasDrag {
    Picture(POINT),
    Navigator {
        map: D2D_RECT_F,
        down: POINT,
        grab: (f32, f32),
        moved: bool,
    },
}

fn navigator_fraction(map: D2D_RECT_F, point: (f32, f32)) -> (f32, f32) {
    (
        ((point.0 - map.left) / (map.right - map.left)).clamp(0.0, 1.0),
        ((point.1 - map.top) / (map.bottom - map.top)).clamp(0.0, 1.0),
    )
}

fn includes(bounds: D2D_RECT_F, point: POINT) -> bool {
    (bounds.left..=bounds.right).contains(&(point.x as f32))
        && (bounds.top..=bounds.bottom).contains(&(point.y as f32))
}

fn drag_canvas(at: POINT, release: bool) {
    let drag = VIEWER.with_borrow_mut(|state| {
        let viewer = state.as_mut()?;
        let drag = viewer.drag?;
        viewer.drag = Some(match drag {
            CanvasDrag::Picture(_) => CanvasDrag::Picture(at),
            CanvasDrag::Navigator {
                map,
                down,
                grab,
                moved,
            } => CanvasDrag::Navigator {
                map,
                down,
                grab,
                moved: moved || (at.x - down.x).abs().max((at.y - down.y).abs()) >= 2,
            },
        });
        Some((drag, viewer.drag?))
    });
    match drag {
        Some((CanvasDrag::Picture(previous), _)) => change_view(|view, image, area| {
            view.x += (at.x - previous.x) as f32;
            view.y += (at.y - previous.y) as f32;
            view.clamp(image, area);
        }),
        Some((
            _,
            CanvasDrag::Navigator {
                map, grab, moved, ..
            },
        )) if release || moved => {
            let offset = if moved { grab } else { (0.0, 0.0) };
            let position =
                navigator_fraction(map, (at.x as f32 - offset.0, at.y as f32 - offset.1));
            change_view(|view, image, area| view.center_on(image, area, position));
        }
        _ => {}
    }
}

struct Surface {
    target: ID2D1HwndRenderTarget,
    size: D2D_SIZE_U,
    bitmap: Option<ID2D1Bitmap>,
    matte: ID2D1SolidColorBrush,
    navigator: ID2D1SolidColorBrush,
    viewport_edge: ID2D1SolidColorBrush,
    palette: Palette,
}

#[derive(Default)]
struct Viewport {
    scale: f32,
    x: f32,
    y: f32,
    fit: bool,
}

impl Viewport {
    fn reset(&mut self, image: (f32, f32), (width, height): (f32, f32)) {
        self.fit = true;
        self.scale = ((width - 24.0).max(1.0) / image.0)
            .min((height - 24.0).max(1.0) / image.1)
            .min(1.0);
        self.x = (width - image.0 * self.scale) / 2.0;
        self.y = (height - image.1 * self.scale) / 2.0;
    }

    fn zoom(&mut self, image: (f32, f32), area: (f32, f32), at: (f32, f32), scale: f32) {
        let scale = scale.clamp(self.scale.min(0.05), 16.0);
        let factor = scale / self.scale;
        self.x = at.0 - (at.0 - self.x) * factor;
        self.y = at.1 - (at.1 - self.y) * factor;
        self.scale = scale;
        self.fit = false;
        self.clamp(image, area);
    }

    fn clamp(&mut self, (image_w, image_h): (f32, f32), (width, height): (f32, f32)) {
        let clamp = |position: f32, spare: f32| {
            if spare >= 0.0 {
                spare / 2.0
            } else {
                position.clamp(spare, 0.0)
            }
        };
        self.x = clamp(self.x, width - image_w * self.scale);
        self.y = clamp(self.y, height - image_h * self.scale);
    }

    fn bounds(&self, image: (f32, f32)) -> D2D_RECT_F {
        let (x, y) = if self.scale == 1.0 {
            (self.x.round(), self.y.round())
        } else {
            (self.x, self.y)
        };
        D2D_RECT_F {
            left: x,
            top: y,
            right: x + image.0 * self.scale,
            bottom: y + image.1 * self.scale,
        }
    }

    fn center_on(&mut self, image: (f32, f32), area: (f32, f32), fraction: (f32, f32)) {
        self.x = area.0 / 2.0 - fraction.0 * image.0 * self.scale;
        self.y = area.1 / 2.0 - fraction.1 * image.1 * self.scale;
        self.clamp(image, area);
    }
}

fn navigator_scale(canvas: HWND, area: (f32, f32)) -> Option<f32> {
    let scale = unsafe { GetDpiForWindow(canvas) }.max(96) as f32 / 96.0;
    (area.0 >= 240.0 * scale && area.1 >= 150.0 * scale).then_some(scale)
}

fn navigator_bounds(
    image: (f32, f32),
    displayed: D2D_RECT_F,
    area: (f32, f32),
    dpi_scale: f32,
) -> (D2D_RECT_F, D2D_RECT_F) {
    let scale = (154.0 * dpi_scale / image.0).min(100.0 * dpi_scale / image.1);
    let right = area.0 - 16.0 * dpi_scale;
    let bottom = area.1 - 16.0 * dpi_scale;
    let left = right - image.0 * scale;
    let top = bottom - image.1 * scale;
    let project = |edge: f32, origin: f32, displayed: f32, full: f32| {
        ((edge - origin) / displayed).clamp(0.0, 1.0) * full
    };
    let x = |edge| {
        left + project(
            edge,
            displayed.left,
            displayed.right - displayed.left,
            right - left,
        )
    };
    let y = |edge| {
        top + project(
            edge,
            displayed.top,
            displayed.bottom - displayed.top,
            bottom - top,
        )
    };
    (
        D2D_RECT_F {
            left,
            top,
            right,
            bottom,
        },
        D2D_RECT_F {
            left: x(0.0),
            top: y(0.0),
            right: x(area.0),
            bottom: y(area.1),
        },
    )
}

fn dimensions(picture: &Picture) -> (f32, f32) {
    (picture.pixels.natural_width, picture.pixels.natural_height)
}

fn client(window: HWND) -> RECT {
    let mut area = RECT::default();
    let _ = unsafe { GetClientRect(window, &mut area) };
    area
}

fn canvas_size(window: HWND) -> (f32, f32) {
    let area = client(window);
    (area.right as f32, area.bottom as f32)
}

pub fn show(
    owner: HWND,
    request: Request,
    placement: PictureWindow,
    origin: (u64, crate::preview::PictureHit),
) -> Result<()> {
    let (window, canvas, created) = match VIEWER
        .with_borrow(|viewer| viewer.as_ref().map(|viewer| (viewer.window, viewer.canvas)))
    {
        Some((window, canvas)) => (window, canvas, false),
        None => {
            let (window, canvas) = create(owner, placement)?;
            (window, canvas, true)
        }
    };
    let operation = request.operation;
    VIEWER.with_borrow_mut(|state| {
        let viewer = state.as_mut().expect("viewer window exists");
        viewer.operation = operation;
        viewer.origin = Some(origin);
        viewer.picture = None;
        viewer.drag = None;
        viewer.notice = "正在加载图片…";
        viewer.drawn = false;
        viewer.paint_failure = None;
        if let Some(surface) = viewer.surface.as_mut() {
            surface.bitmap = None;
        }
    });
    app::log_event("picture_view_requested", json!({"operation": operation}));
    LOAD.with_borrow_mut(|queue| queue.pending = Some(request));
    dispatch();
    refresh();
    unsafe {
        // Let the image own the transition. The default DWM window zoom
        // otherwise adds a second, unrelated scale around the whole viewer.
        use windows::Win32::Graphics::Dwm::{
            DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute,
        };
        let disable = i32::from(crate::motion::enabled());
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disable).cast(),
            4,
        );
        let _ = ShowWindow(
            window,
            if IsIconic(window).as_bool() {
                SW_RESTORE
            } else if created && placement.maximized {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOW
            },
        );
        owner_position_changed(owner);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(Some(canvas));
    }
    Ok(())
}

fn dispatch() {
    let next = LOAD.with_borrow_mut(|queue| {
        if queue.active >= 2 {
            return None;
        }
        queue.pending.take()
    });
    if let Some(request) = next
        && app::start_picture_load(request)
    {
        LOAD.with_borrow_mut(|queue| queue.active += 1);
    }
}

pub fn loaded(operation: u64, result: std::result::Result<Arc<Picture>, Failure>) {
    LOAD.with_borrow_mut(|queue| queue.active -= 1);
    dispatch();
    let active = VIEWER.with_borrow_mut(|state| {
        let Some(viewer) = state
            .as_mut()
            .filter(|viewer| viewer.operation == operation)
        else {
            return false;
        };
        match result {
            Ok(picture) => {
                viewer
                    .viewport
                    .reset(dimensions(&picture), canvas_size(viewer.canvas));
                viewer.picture = Some(picture);
                viewer.notice = "";
            }
            Err(error) => {
                viewer.notice = match error.phase {
                    "graphic_decode" => "无法解码图片，或图片超出查看尺寸上限。",
                    _ => "无法读取图片。",
                }
            }
        }
        true
    });
    if active {
        animate_picture(true);
        refresh();
    }
}

fn animate_picture(opening: bool) {
    let geometry = VIEWER.with_borrow(|state| {
        let v = state.as_ref()?;
        let picture = v.picture.as_ref()?;
        if !v.viewport.fit || (!opening && !v.drawn) {
            return None;
        }
        Some((
            v.canvas,
            v.viewport.bounds(dimensions(picture)),
            v.origin.clone()?,
        ))
    });
    if let Some((canvas, bounds, (revision, hit))) = geometry {
        crate::motion::picture(canvas, bounds, revision, &hit, opening);
    }
}

pub fn saving() -> bool {
    SAVE.get().is_some()
}

pub(crate) fn window() -> Option<HWND> {
    VIEWER.with_borrow(|state| state.as_ref().map(|viewer| viewer.window))
}

fn save(format: SaveFormat) {
    if saving() {
        return;
    }
    let request = VIEWER.with_borrow(|state| {
        let viewer = state.as_ref()?;
        let picture = viewer.picture.as_ref()?.clone();
        let extension = match format {
            SaveFormat::Original => picture.extension?,
            SaveFormat::Png => "png",
            SaveFormat::Html => "html",
        };
        Some((viewer.window, viewer.operation, picture, extension))
    });
    let Some((owner, displayed, picture, extension)) = request else {
        return;
    };
    match dialog::file(owner, true, FileKind::Picture(extension)) {
        Ok(Some(target)) if is_current(owner, displayed) && !saving() => {
            if let Some(operation) = app::start_picture_save(picture, format, target) {
                SAVE.set(Some((operation, displayed)));
                let format = match format {
                    SaveFormat::Original => "original",
                    SaveFormat::Png => "png",
                    SaveFormat::Html => "html",
                };
                app::log_event(
                    "picture_save_requested",
                    json!({"operation": operation, "view_operation": displayed, "format": format}),
                );
                notice(displayed, "正在另存…");
            }
        }
        Err(code) => {
            app::log_event(
                "picture_save_dialog_failed",
                json!({"operation": displayed, "code": code}),
            );
            notice(displayed, "无法打开另存对话框。");
        }
        _ => (),
    }
}

pub fn saved(operation: u64, result: std::result::Result<(), Failure>) {
    let Some((id, displayed)) = SAVE.take() else {
        return;
    };
    debug_assert_eq!(id, operation);
    let message = match result {
        Ok(()) => "图片已另存。",
        Err(error) if error.conflict() => "目标文件已更改，另存已取消。",
        Err(error) if error.phase == "picture_target" => "请选择另一个文件名，并保留正确的扩展名。",
        Err(_) => "另存失败，请查看诊断日志。",
    };
    notice(displayed, message);
}

fn is_current(window: HWND, operation: u64) -> bool {
    VIEWER.with_borrow(|state| {
        state
            .as_ref()
            .is_some_and(|viewer| viewer.window == window && viewer.operation == operation)
    })
}

fn notice(operation: u64, text: &'static str) {
    VIEWER.with_borrow_mut(|state| {
        if let Some(viewer) = state
            .as_mut()
            .filter(|viewer| viewer.operation == operation)
        {
            viewer.notice = text;
        }
    });
    refresh();
}

fn refresh() {
    let snapshot = VIEWER.with_borrow(|state| {
        let viewer = state.as_ref()?;
        let mut text = String::new();
        let notice = if viewer.paint_failure.is_some()
            && viewer.picture.is_some()
            && viewer.notice.is_empty()
        {
            "图片显示失败，可以尝试另存。"
        } else {
            viewer.notice
        };
        if let Some(picture) = &viewer.picture {
            let (width, height) = dimensions(picture);
            text = format!(
                "{width:.0} × {height:.0}    {:.0}%",
                viewer.viewport.scale * 100.0
            );
            if !notice.is_empty() {
                text.push_str("    ");
            }
        }
        text.push_str(notice);
        Some((
            viewer.window,
            viewer.canvas,
            text,
            viewer.picture.is_some(),
            viewer
                .picture
                .as_ref()
                .is_some_and(|picture| picture.extension.is_some()),
        ))
    });
    let Some((window, canvas, text, ready, has_extension)) = snapshot else {
        return;
    };
    unsafe {
        for (id, _, _) in CONTROLS {
            if let Ok(button) = GetDlgItem(Some(window), id as i32) {
                let enabled = match id {
                    SAVE_ORIGINAL => has_extension && !saving(),
                    SAVE_PNG => ready && !saving(),
                    _ => ready,
                };
                if !enabled && GetFocus() == button {
                    let _ = SetFocus(Some(canvas));
                }
                if IsWindowEnabled(button).as_bool() != enabled {
                    let _ = EnableWindow(button, enabled);
                }
            }
        }
        if let Ok(status) = GetDlgItem(Some(window), STATUS as i32) {
            crate::repaint::text(status, &text);
        }
        crate::repaint::control(canvas);
    }
}

fn create(owner: HWND, placement: PictureWindow) -> Result<(HWND, HWND)> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let window_class = WNDCLASSW {
            hInstance: instance.into(),
            lpszClassName: WINDOW_CLASS,
            lpfnWndProc: Some(window_proc),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut _),
            ..Default::default()
        };
        let canvas_class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpszClassName: CANVAS_CLASS,
            lpfnWndProc: Some(canvas_proc),
            hCursor: LoadCursorW(None, IDC_SIZEALL)?,
            hbrBackground: HBRUSH::default(),
            ..window_class
        };
        for class in [window_class, canvas_class] {
            if RegisterClassW(&class) == 0 {
                let error = Error::from_thread();
                if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                    return Err(error);
                }
            }
        }
        let anchor = OwnerFrame::read(owner);
        let dpi = GetDpiForWindow(owner).max(96) as i32;
        let (x, y, width, height) = anchor.map_or(
            (
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                placement.width * dpi / 96,
                placement.height * dpi / 96,
            ),
            |anchor| {
                let rect = anchor.centered(placement);
                (
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                )
            },
        );
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            WINDOW_CLASS,
            w!("WIMD 图片查看器"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            width,
            height,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        )?;
        let create_control = |class, name, id, style| {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                name,
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                1,
                1,
                Some(window),
                Some(HMENU(id as *mut _)),
                Some(instance.into()),
                None,
            )
            .inspect(|&child| appearance::initialize_child(child, style))
        };
        let controls = (|| {
            for (id, name, _) in CONTROLS {
                let control = create_control(w!("BUTTON"), name, id, appearance::BUTTON)?;
                appearance::set_button_role(
                    control,
                    if id == FIT {
                        appearance::ButtonRole::Primary
                    } else {
                        appearance::ButtonRole::Quiet
                    },
                );
            }
            create_control(w!("STATIC"), PCWSTR::null(), STATUS, WINDOW_STYLE(0))?;
            create_control(CANVAS_CLASS, w!("图片画布"), CANVAS, WS_TABSTOP)
        })();
        let canvas = match controls {
            Ok(canvas) => canvas,
            Err(error) => {
                let _ = DestroyWindow(window);
                return Err(error);
            }
        };
        VIEWER.with_borrow_mut(|state| {
            *state = Some(Viewer {
                window,
                canvas,
                owner,
                anchor,
                placement,
                operation: 0,
                picture: None,
                origin: None,
                viewport: Viewport::default(),
                drag: None,
                surface: None,
                font: HFONT::default(),
                notice: "",
                drawn: false,
                paint_failure: None,
            })
        });
        update_font(window);
        layout(window);
        appearance::window_frame(window);
        Ok((window, canvas))
    }
}

pub fn placement() -> Option<PictureWindow> {
    VIEWER.with_borrow(|state| state.as_ref().map(|viewer| viewer.placement))
}

pub fn owner_position_changed(owner: HWND) {
    let window = VIEWER.with_borrow(|state| {
        state
            .as_ref()
            .filter(|viewer| viewer.owner == owner)
            .map(|viewer| viewer.window)
    });
    let Some(window) = window else { return };
    if unsafe { !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() } {
        return;
    }
    let Some(frame) = OwnerFrame::read(owner) else {
        return;
    };
    let changed = VIEWER.with_borrow_mut(|state| {
        let viewer = state
            .as_mut()
            .filter(|viewer| viewer.owner == owner && viewer.anchor != Some(frame))?;
        if viewer.placement.maximized
            && viewer
                .anchor
                .is_some_and(|old| old.monitor != frame.monitor)
            && unsafe { GetCapture() == owner }
        {
            return None;
        }
        let old = viewer.anchor.replace(frame);
        Some((old, viewer.placement))
    });
    let Some((old, placement)) = changed else {
        return;
    };
    let viewer_monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    let same_display = old.filter(|old| {
        old.monitor == frame.monitor && old.dpi == frame.dpi && viewer_monitor == frame.monitor
    });
    let bounds = if let Some(old) = same_display {
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(window, &mut rect) }.is_err() {
            return;
        }
        let (old_x, old_y) = old.center();
        let (new_x, new_y) = frame.center();
        let (width, height) = frame.fit_size(rect.right - rect.left, rect.bottom - rect.top);
        frame.place(
            rect.left + new_x - old_x,
            rect.top + new_y - old_y,
            width,
            height,
        )
    } else {
        frame.centered(placement)
    };
    if placement.maximized && same_display.is_some() {
        return;
    }
    FOLLOWING_OWNER.set(true);
    let moved = unsafe {
        if placement.maximized {
            let keep_owner_active = GetForegroundWindow() == owner;
            let result = maximize_on_display(window, bounds);
            if keep_owner_active {
                let _ = SetForegroundWindow(owner);
            }
            result
        } else {
            SetWindowPos(
                window,
                None,
                bounds.left,
                bounds.top,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
    };
    FOLLOWING_OWNER.set(false);
    if let Err(error) = moved {
        app::log_event(
            "picture_window_follow_failed",
            json!({"hresult": error.code().0}),
        );
    }
}

unsafe fn maximize_on_display(window: HWND, bounds: RECT) -> Result<()> {
    // Windows maximizes on the current display. Move the restored rectangle
    // first so both the maximized window and its later restore use that display.
    unsafe {
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        if IsZoomed(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let result = SetWindowPos(
            window,
            None,
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        let _ = ShowWindow(window, SW_SHOWMAXIMIZED);
        result
    }
}

fn update_placement(window: HWND, size_kind: u32) {
    if !matches!(size_kind, SIZE_RESTORED | SIZE_MAXIMIZED) {
        return;
    }
    VIEWER.with_borrow_mut(|state| {
        if let Some(viewer) = state.as_mut() {
            viewer.placement.maximized = size_kind == SIZE_MAXIMIZED;
            if size_kind == SIZE_RESTORED && !FOLLOWING_OWNER.get() {
                let mut bounds = RECT::default();
                if unsafe { GetWindowRect(window, &mut bounds) }.is_ok() {
                    let dpi = unsafe { GetDpiForWindow(window) }.max(96) as i32;
                    let dip = |pixels| (pixels * 96 + dpi / 2) / dpi;
                    viewer.placement.resize(
                        dip(bounds.right - bounds.left),
                        dip(bounds.bottom - bounds.top),
                    );
                }
            }
        }
    });
}

fn update_font(window: HWND) {
    unsafe {
        let points = 15 * GetDpiForWindow(window).max(96) as i32 / 96;
        let font = CreateFontW(
            -points,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Microsoft YaHei UI"),
        );
        let handle = if font.is_invalid() {
            GetStockObject(DEFAULT_GUI_FONT).0
        } else {
            font.0
        };
        for id in CONTROLS.map(|entry| entry.0).into_iter().chain([STATUS]) {
            if let Ok(control) = GetDlgItem(Some(window), id as i32) {
                SendMessageW(
                    control,
                    WM_SETFONT,
                    Some(WPARAM(handle as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
        let old = VIEWER.with_borrow_mut(|state| {
            state
                .as_mut()
                .map(|viewer| std::mem::replace(&mut viewer.font, font))
        });
        if let Some(old) = old.filter(|font| !font.is_invalid()) {
            let _ = DeleteObject(old.into());
        }
    }
}

fn layout(window: HWND) {
    let area = client(window);
    let dpi = unsafe { GetDpiForWindow(window) }.max(96) as i32;
    let px = |units| units * dpi / 96;
    let mut placements = Vec::with_capacity(CONTROLS.len() + 2);
    let mut place = |id, left, top, width, height| {
        if let Ok(child) = unsafe { GetDlgItem(Some(window), id as i32) } {
            placements.push((
                child,
                RECT {
                    left,
                    top,
                    right: left + width,
                    bottom: top + height,
                },
                true,
            ));
        }
    };
    let mut x = px(14);
    for (id, _, width) in CONTROLS {
        place(id, x, px(10), px(width), px(32));
        x += px(width + 6);
    }
    place(
        STATUS,
        px(14),
        (area.bottom - px(24)).max(px(51)),
        (area.right - px(28)).max(0),
        px(21),
    );
    place(
        CANVAS,
        px(10),
        px(51),
        (area.right - px(20)).max(0),
        (area.bottom - px(81)).max(0),
    );
    crate::placement::batch(&placements);
}

fn change_view(action: impl FnOnce(&mut Viewport, (f32, f32), (f32, f32))) {
    let changed = VIEWER.with_borrow_mut(|state| {
        let Some(viewer) = state.as_mut() else {
            return false;
        };
        let Some(picture) = viewer.picture.as_ref() else {
            return false;
        };
        let size = canvas_size(viewer.canvas);
        if size.0 < 1.0 || size.1 < 1.0 {
            return false;
        }
        action(&mut viewer.viewport, dimensions(picture), size);
        true
    });
    if changed {
        refresh();
    }
}

fn command(id: usize) {
    match id {
        SAVE_ORIGINAL => save(SaveFormat::Original),
        SAVE_PNG => save(SaveFormat::Png),
        FIT => change_view(Viewport::reset),
        ACTUAL | ZOOM_OUT | ZOOM_IN => change_view(|view, image, area| {
            let scale = match id {
                ACTUAL => 1.0,
                ZOOM_OUT => view.scale / ZOOM_STEP,
                _ => view.scale * ZOOM_STEP,
            };
            view.zoom(image, area, (area.0 / 2.0, area.1 / 2.0), scale);
        }),
        _ => (),
    }
}

pub fn shortcut(message: &MSG) -> bool {
    if message.message != WM_KEYDOWN {
        return false;
    }
    let windows =
        VIEWER.with_borrow(|state| state.as_ref().map(|viewer| (viewer.window, viewer.canvas)));
    let Some((window, canvas)) = windows else {
        return false;
    };
    if message.hwnd != window && !unsafe { IsChild(window, message.hwnd).as_bool() } {
        return false;
    }
    unsafe {
        match message.wParam.0 {
            0x1b => {
                SendMessageW(window, WM_CLOSE, None, None);
            }
            0x09 => {
                let mut tabs = vec![canvas];
                tabs.extend(
                    CONTROLS
                        .into_iter()
                        .filter_map(|(id, _, _)| GetDlgItem(Some(window), id as i32).ok())
                        .filter(|control| IsWindowEnabled(*control).as_bool()),
                );
                let index = tabs
                    .iter()
                    .position(|control| *control == GetFocus())
                    .unwrap_or(0);
                let next = if GetKeyState(0x10) < 0 {
                    (index + tabs.len() - 1) % tabs.len()
                } else {
                    (index + 1) % tabs.len()
                };
                let _ = SetFocus(Some(tabs[next]));
            }
            0x0d if message.hwnd != canvas && message.hwnd != window => {
                SendMessageW(message.hwnd, BM_CLICK, None, None);
            }
            0x30 => command(FIT),
            0x31 => command(ACTUAL),
            0x6b | 0xbb => command(ZOOM_IN),
            0x6d | 0xbd => command(ZOOM_OUT),
            key @ 0x25..=0x28 => change_view(|view, image, area| {
                match key {
                    0x25 => view.x += 48.0,
                    0x26 => view.y += 48.0,
                    0x27 => view.x -= 48.0,
                    _ => view.y -= 48.0,
                }
                view.clamp(image, area);
            }),
            _ => return false,
        }
    }
    true
}

fn point(parameter: LPARAM) -> POINT {
    POINT {
        x: i32::from(parameter.0 as i16),
        y: i32::from((parameter.0 >> 16) as i16),
    }
}

fn wheel(delta: i16, screen: LPARAM) {
    let mut position = point(screen);
    let canvas = VIEWER.with_borrow(|state| state.as_ref().map(|viewer| viewer.canvas));
    if let Some(canvas) = canvas
        && unsafe { ScreenToClient(canvas, &mut position).as_bool() }
    {
        change_view(|view, image, area| {
            let mouse = (position.x as f32, position.y as f32);
            let anchor = if mouse.0 >= 0.0 && mouse.0 < area.0 && mouse.1 >= 0.0 && mouse.1 < area.1
            {
                mouse
            } else {
                (area.0 / 2.0, area.1 / 2.0)
            };
            view.zoom(
                image,
                area,
                anchor,
                view.scale * ZOOM_STEP.powf(f32::from(delta) / 120.0),
            );
        });
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_MEASUREITEM
                if wparam.0 == 0
                    && lparam.0 != 0
                    && crate::command_menu::measure(window, &mut *(lparam.0 as *mut _)) =>
            {
                return LRESULT(1);
            }
            WM_DRAWITEM
                if wparam.0 == 0
                    && lparam.0 != 0
                    && crate::command_menu::draw(window, &*(lparam.0 as *const _)) =>
            {
                return LRESULT(1);
            }
            WM_DRAWITEM => return appearance::paint_viewer_button(lparam),
            WM_ERASEBKGND => {
                let area = client(window);
                FillRect(HDC(wparam.0 as *mut _), &area, appearance::brush(false));
                return LRESULT(1);
            }
            WM_CTLCOLORBTN => return appearance::button_background(),
            WM_CTLCOLORSTATIC => return appearance::control_color(HDC(wparam.0 as *mut _), false),
            WM_SIZE => {
                update_placement(window, wparam.0 as u32);
                layout(window);
            }
            WM_DPICHANGED => {
                let area = &*(lparam.0 as *const RECT);
                update_font(window);
                if !FOLLOWING_OWNER.get() {
                    let _ = SetWindowPos(
                        window,
                        None,
                        area.left,
                        area.top,
                        area.right - area.left,
                        area.bottom - area.top,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                }
                layout(window);
            }
            WM_GETMINMAXINFO => {
                let dpi = GetDpiForWindow(window).max(96) as i32;
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                info.ptMinTrackSize.x = PictureWindow::MIN_WIDTH * dpi / 96;
                info.ptMinTrackSize.y = PictureWindow::MIN_HEIGHT * dpi / 96;
            }
            WM_COMMAND => command(wparam.0 & 0xffff),
            WM_MOUSEWHEEL => wheel((wparam.0 >> 16) as i16, lparam),
            WM_CLOSE => {
                animate_picture(false);
                return DefWindowProcW(window, message, wparam, lparam);
            }
            WM_DESTROY => {
                crate::motion::stop_owner(window);
                crate::placement::forget_children(window);
                let viewer = VIEWER.with_borrow_mut(|state| {
                    if state.as_ref().is_some_and(|viewer| viewer.window == window) {
                        state.take()
                    } else {
                        None
                    }
                });
                if let Some(viewer) = viewer {
                    app::remember_picture_window(viewer.placement);
                    LOAD.with_borrow_mut(|queue| queue.pending = None);
                    if !viewer.font.is_invalid() {
                        let _ = DeleteObject(viewer.font.into());
                    }
                    app::log_event(
                        "picture_view_closed",
                        json!({"operation": viewer.operation}),
                    );
                }
            }
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

unsafe extern "system" fn canvas_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_ERASEBKGND => return LRESULT(1),
            WM_CONTEXTMENU => {
                if let Some(owner) = self::window()
                    && let Ok(menu) = CreatePopupMenu()
                {
                    append_save_items(menu);
                    if let Some(format) =
                        save_choice(crate::command_menu::context(menu, owner, point(lparam)))
                    {
                        save(format);
                    }
                }
                return LRESULT(0);
            }
            WM_PAINT => paint(window),
            WM_TIMER if wparam.0 == crate::motion::TIMER => crate::motion::expire(window),
            WM_DESTROY => crate::motion::stop_owner(window),
            WM_SIZE => {
                crate::motion::stop_owner(window);
                change_view(|view, image, area| {
                    if view.fit {
                        view.reset(image, area);
                    } else {
                        view.clamp(image, area);
                    }
                });
            }
            WM_MOUSEWHEEL => wheel((wparam.0 >> 16) as i16, lparam),
            WM_LBUTTONDBLCLK => {
                let point = ((lparam.0 as i16) as f32, ((lparam.0 >> 16) as i16) as f32);
                change_view(|view, image, area| {
                    if view.fit {
                        view.zoom(image, area, point, 1.0)
                    } else {
                        view.reset(image, area)
                    }
                });
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let at = point(lparam);
                let drag = VIEWER.with_borrow_mut(|state| {
                    let viewer = state.as_mut()?;
                    let image = dimensions(viewer.picture.as_ref()?);
                    let area = canvas_size(window);
                    let navigator = navigator_scale(window, area).and_then(|scale| {
                        let (map, visible) =
                            navigator_bounds(image, viewer.viewport.bounds(image), area, scale);
                        includes(map, at).then_some(CanvasDrag::Navigator {
                            map,
                            down: at,
                            moved: false,
                            grab: if includes(visible, at) {
                                (
                                    at.x as f32 - (visible.left + visible.right) / 2.0,
                                    at.y as f32 - (visible.top + visible.bottom) / 2.0,
                                )
                            } else {
                                (0.0, 0.0)
                            },
                        })
                    });
                    viewer.drag = Some(navigator.unwrap_or(CanvasDrag::Picture(at)));
                    viewer.drag
                });
                if drag.is_some() {
                    let _ = SetFocus(Some(window));
                    SetCapture(window);
                }
            }
            // Capture can also deliver hover moves without the left button.
            // Only actual drag samples may alter the viewport before button-up.
            WM_MOUSEMOVE if wparam.0 & 1 != 0 && GetCapture() == window => {
                drag_canvas(point(lparam), false)
            }
            WM_LBUTTONUP if GetCapture() == window => {
                drag_canvas(point(lparam), true);
                let _ = ReleaseCapture();
            }
            WM_CAPTURECHANGED => VIEWER.with_borrow_mut(|state| {
                if let Some(viewer) = state.as_mut() {
                    viewer.drag = None;
                }
            }),
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

fn paint(window: HWND) {
    let mut paint = PAINTSTRUCT::default();
    let dc = unsafe { BeginPaint(window, &mut paint) };
    let area = client(window);
    let size = D2D_SIZE_U {
        width: area.right.max(0) as u32,
        height: area.bottom.max(0) as u32,
    };
    let mut event = None;
    let mut status_changed = false;
    let painted = VIEWER.with_borrow_mut(|state| {
        let Some(viewer) = state.as_mut().filter(|viewer| viewer.canvas == window && size.width > 0 && size.height > 0) else { return false };
        let result = viewer.draw(size, D2D1_RENDER_TARGET_TYPE_DEFAULT).or_else(|_| {
            viewer.surface = None;
            viewer.draw(size, D2D1_RENDER_TARGET_TYPE_SOFTWARE)
        });
        match result {
            Ok(()) => {
                status_changed = viewer.paint_failure.take().is_some();
                if let Some(picture) = viewer.picture.as_ref().filter(|_| !viewer.drawn) {
                    viewer.drawn = true;
                    event = Some(("picture_displayed", json!({"operation": viewer.operation, "width": picture.pixels.width, "height": picture.pixels.height, "dpi": unsafe { GetDpiForWindow(window) }})));
                }
                true
            }
            Err(error) => {
                viewer.surface = None;
                let code = error.code().0;
                if viewer.paint_failure.replace(code) != Some(code) {
                    status_changed = true;
                    event = Some(("picture_display_failed", json!({"operation": viewer.operation, "hresult": code})));
                }
                false
            }
        }
    });
    unsafe {
        if !painted {
            FillRect(dc, &paint.rcPaint, appearance::brush(true));
        }
        let _ = EndPaint(window, &paint);
    }
    if let Some((name, data)) = event {
        app::log_event(name, data);
    }
    if status_changed {
        refresh();
    }
}

impl Viewer {
    fn draw(&mut self, size: D2D_SIZE_U, backend: D2D1_RENDER_TARGET_TYPE) -> Result<()> {
        if self.surface.is_none() {
            self.surface = Some(Surface::new(self.canvas, size, backend)?);
        }
        let surface = self.surface.as_mut().expect("render target initialized");
        unsafe {
            let palette = appearance::current();
            if palette != surface.palette {
                surface.matte.SetColor(&palette.matte.d2d(1.0));
                surface.navigator.SetColor(&palette.chrome.d2d(0.94));
                surface.viewport_edge.SetColor(&palette.accent.d2d(1.0));
                surface.palette = palette;
            }
            if surface.size.width != size.width || surface.size.height != size.height {
                surface.target.Resize(&size)?;
                surface.size = size;
            }
            if let Some(picture) = &self.picture
                && surface.bitmap.is_none()
            {
                surface.bitmap = Some(create_bitmap(&surface.target, &picture.pixels)?);
            }
            surface.target.BeginDraw();
            surface.target.Clear(Some(&palette.canvas.d2d(1.0)));
            if let Some((picture, bitmap)) = self.picture.as_ref().zip(surface.bitmap.as_ref()) {
                let bounds = self.viewport.bounds(dimensions(picture));
                surface.target.FillRectangle(&bounds, &surface.matte);
                let interpolation = if self.viewport.scale >= 1.0 {
                    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR
                } else {
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR
                };
                surface
                    .target
                    .DrawBitmap(bitmap, Some(&bounds), 1.0, interpolation, None);
                let area = (size.width as f32, size.height as f32);
                if let Some(scale) = navigator_scale(self.canvas, area) {
                    let (mini, visible) =
                        navigator_bounds(dimensions(picture), bounds, area, scale);
                    let padding = 5.0 * scale;
                    let panel = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: mini.left - padding,
                            top: mini.top - padding,
                            right: mini.right + padding,
                            bottom: mini.bottom + padding,
                        },
                        radiusX: 6.0 * scale,
                        radiusY: 6.0 * scale,
                    };
                    surface
                        .target
                        .FillRoundedRectangle(&panel, &surface.navigator);
                    surface.target.FillRectangle(&mini, &surface.matte);
                    surface.target.DrawBitmap(
                        bitmap,
                        Some(&mini),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                    surface
                        .target
                        .DrawRectangle(&visible, &surface.navigator, 4.0 * scale, None);
                    surface.target.DrawRectangle(
                        &visible,
                        &surface.viewport_edge,
                        2.0 * scale,
                        None,
                    );
                }
            }
            surface.target.EndDraw(None, None)
        }
    }
}

impl Surface {
    fn new(window: HWND, size: D2D_SIZE_U, backend: D2D1_RENDER_TARGET_TYPE) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            // Use physical pixels in both the render target and camera at every monitor DPI.
            let properties = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: backend,
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hint = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: window,
                pixelSize: size,
                ..Default::default()
            };
            let target = factory.CreateHwndRenderTarget(&properties, &hint)?;
            let palette = appearance::current();
            let matte = target.CreateSolidColorBrush(&palette.matte.d2d(1.0), None)?;
            let navigator = target.CreateSolidColorBrush(&palette.chrome.d2d(0.94), None)?;
            let viewport_edge = target.CreateSolidColorBrush(&palette.accent.d2d(1.0), None)?;
            Ok(Self {
                target,
                size,
                bitmap: None,
                matte,
                navigator,
                viewport_edge,
                palette,
            })
        }
    }
}

pub fn append_save_items(menu: HMENU) {
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, 801, w!("另存原图…"));
        let _ = AppendMenuW(menu, MF_STRING, 802, w!("另存为 PNG…"));
        let _ = AppendMenuW(menu, MF_STRING, 803, w!("另存为 HTML…"));
    }
}
pub fn save_choice(id: i32) -> Option<SaveFormat> {
    match id {
        801 => Some(SaveFormat::Original),
        802 => Some(SaveFormat::Png),
        803 => Some(SaveFormat::Html),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_window_is_centered_and_clamped_on_scaled_secondary_display() {
        let work = RECT {
            left: -1600,
            top: 40,
            right: 0,
            bottom: 900,
        };
        let owner = OwnerFrame {
            bounds: RECT {
                left: -1690,
                top: 710,
                right: -1030,
                bottom: 1090,
            },
            monitor: HMONITOR::default(),
            work,
            dpi: 144,
        };
        assert_eq!(
            owner.centered(PictureWindow::default()),
            RECT {
                left: -1600,
                top: 40,
                right: -370,
                bottom: 900
            },
        );
        let owner = OwnerFrame {
            bounds: RECT {
                left: -1400,
                top: 200,
                right: -200,
                bottom: 740,
            },
            ..owner
        };
        assert_eq!(
            owner.centered(PictureWindow {
                width: 600,
                height: 350,
                maximized: false
            }),
            RECT {
                left: -1250,
                top: 208,
                right: -350,
                bottom: 733
            },
        );
    }

    #[test]
    fn actual_size_is_pixel_aligned_and_zoom_keeps_an_unclamped_anchor() {
        let mut view = Viewport::default();
        let image = (2400.0, 1500.0);
        let area = (805.0, 500.0);
        let cursor = (356.0, 191.0);
        view.reset(image, area);
        view.zoom(image, area, cursor, 1.0);
        let bounds = view.bounds(image);
        assert_eq!(bounds.right - bounds.left, image.0);
        assert_eq!(bounds.bottom - bounds.top, image.1);
        assert_eq!(bounds.left.fract(), 0.0);
        let before = (
            (cursor.0 - view.x) / view.scale,
            (cursor.1 - view.y) / view.scale,
        );
        view.zoom(image, area, cursor, 2.0);
        assert!((before.0 - (cursor.0 - view.x) / view.scale).abs() < 0.001);
        assert!((before.1 - (cursor.1 - view.y) / view.scale).abs() < 0.001);
    }

    #[test]
    fn navigator_projects_pan_and_zoom_onto_the_full_image() {
        let mut view = Viewport::default();
        let image = (2400.0, 1200.0);
        let area = (800.0, 500.0);
        view.reset(image, area);
        let (map, visible) = navigator_bounds(image, view.bounds(image), area, 1.0);
        assert_eq!(map, visible);
        view.zoom(image, area, (400.0, 250.0), 1.0);
        let (map, center) = navigator_bounds(image, view.bounds(image), area, 1.0);
        view.x = 0.0;
        let (_, left) = navigator_bounds(image, view.bounds(image), area, 1.0);
        assert!(center.left > left.left && center.right < map.right);
        assert_eq!(left.left, map.left);
        assert!((center.right - center.left - (map.right - map.left) / 3.0).abs() < 0.001);
    }
}
