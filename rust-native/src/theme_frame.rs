use std::{ffi::c_void, ptr::NonNull, time::Instant};

#[path = "motion.rs"]
pub(crate) mod motion;

use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HMODULE, HWND, POINT, RECT},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{
                D3D11_BOX, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
                ID3D11Device, ID3D11Texture2D,
            },
            DirectComposition::{
                DCompositionCreateDevice, IDCompositionDevice, IDCompositionSurface,
                IDCompositionTarget, IDCompositionVisual,
            },
            Dwm::DwmFlush,
            Dxgi::{
                Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM},
                IDXGIDevice, IDXGISurface,
            },
            Gdi::*,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow},
        UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindowVisible},
    },
    core::{Error, Interface, Result},
};

// PW_RENDERFULLCONTENT includes the Direct2D child in the window's client frame.
const CLIENT_FRAME: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | 2);
const MAX_FRAME_PIXELS: u32 = 16 * 1024 * 1024;
const UNDRAWN: [u8; 4] = [0x91, 0x0b, 0xd5, 0];

struct ClientFrame {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    data: NonNull<u8>,
    width: u32,
    height: u32,
}

impl ClientFrame {
    fn capture(window: HWND) -> Result<Self> {
        Self::read(window, None)
    }

    fn read(window: HWND, region: Option<RECT>) -> Result<Self> {
        unsafe {
            let mut bounds = RECT::default();
            GetClientRect(window, &mut bounds)?;
            let area = region.unwrap_or(bounds);
            if area.left < 0
                || area.top < 0
                || area.right > bounds.right
                || area.bottom > bounds.bottom
            {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            let width = (area.right - area.left).max(0) as u32;
            let height = (area.bottom - area.top).max(0) as u32;
            let Some(pixels) = width
                .checked_mul(height)
                .filter(|&n| n > 0 && n <= MAX_FRAME_PIXELS)
            else {
                return Err(Error::from_hresult(E_INVALIDARG));
            };
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() || bits.is_null() {
                let _ = DeleteObject(bitmap.into());
                if !dc.is_invalid() {
                    let _ = DeleteDC(dc);
                }
                return Err(Error::from_thread());
            }
            let previous = SelectObject(dc, bitmap.into());
            let frame = Self {
                dc,
                bitmap,
                previous,
                data: NonNull::new_unchecked(bits.cast()),
                width,
                height,
            };
            if previous.is_invalid() {
                return Err(Error::from_thread());
            }
            if region.is_some() {
                // Read only our own redirected client, never the desktop. A
                // layout transition must not request a second child paint.
                let src = GetDCEx(Some(window), None, DCX_CACHE);
                if src.is_invalid() {
                    return Err(Error::from_thread());
                }
                let result = BitBlt(
                    dc,
                    0,
                    0,
                    width as i32,
                    height as i32,
                    Some(src),
                    area.left,
                    area.top,
                    SRCCOPY,
                );
                ReleaseDC(Some(window), src);
                result?;
                GdiFlush().ok()?;
                return Ok(frame);
            }
            let length = pixels as usize * 4;
            for pixel in
                std::slice::from_raw_parts_mut(frame.data.as_ptr(), length).chunks_exact_mut(4)
            {
                pixel.copy_from_slice(&UNDRAWN);
            }
            if !PrintWindow(window, dc, CLIENT_FRAME).as_bool() || !GdiFlush().as_bool() {
                return Err(Error::from_thread());
            }
            // A contiguous run catches an uncaptured region without treating
            // a matching pixel in an editor or preview image as a failure.
            let mut undrawn = 0;
            for pixel in std::slice::from_raw_parts(frame.data.as_ptr(), length).chunks_exact(4) {
                undrawn = if pixel == UNDRAWN { undrawn + 1 } else { 0 };
                if undrawn == 8 {
                    return Err(Error::from_hresult(E_FAIL));
                }
            }
            Ok(frame)
        }
    }

    fn upload(&self, gpu: &ID3D11Device, surface: &IDCompositionSurface) -> Result<()> {
        unsafe { upload_pixels(gpu, surface, self.width, self.height, self.data.as_ptr()) }
    }
}

/// # Safety
/// `data` must point to width * height contiguous 32-bit pixels for this
/// call. The surface must have that extent and belong to the same D3D device.
unsafe fn upload_pixels(
    gpu: &ID3D11Device,
    surface: &IDCompositionSurface,
    width: u32,
    height: u32,
    data: *const u8,
) -> Result<()> {
    unsafe {
        let context = gpu.GetImmediateContext()?;
        let mut offset = POINT::default();
        let output: IDXGISurface = surface.BeginDraw(None, &mut offset)?;
        let update = output.cast::<ID3D11Texture2D>().map(|texture| {
            let bounds = D3D11_BOX {
                left: offset.x as u32,
                top: offset.y as u32,
                front: 0,
                right: offset.x as u32 + width,
                bottom: offset.y as u32 + height,
                back: 1,
            };
            context.UpdateSubresource(&texture, 0, Some(&bounds), data.cast(), width * 4, 0);
        });
        drop(output);
        let end = surface.EndDraw();
        update.and(end)
    }
}

impl Drop for ClientFrame {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_invalid() {
                SelectObject(self.dc, self.previous);
            }
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

struct RetainedWindow {
    hwnd: HWND,
    target: IDCompositionTarget,
    visual: IDCompositionVisual,
}

/// Holds the last committed client frame while the native children prepare the
/// next theme. The visual belongs to the existing HWND and has no input window.
pub(crate) struct ThemeFrame {
    gpu: ID3D11Device,
    device: IDCompositionDevice,
    windows: Vec<RetainedWindow>,
}

impl ThemeFrame {
    pub fn begin(windows: [Option<HWND>; 3], operation: Option<u64>) -> Option<Self> {
        let windows = windows.map(|window| {
            window.filter(|&hwnd| unsafe {
                IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool()
            })
        });
        if windows.iter().all(Option::is_none) {
            return None;
        }
        let started = Instant::now();
        motion::stop();
        let result = motion::gpu()
            .map_or_else(create_gpu, Ok)
            .and_then(|gpu| Self::retain(windows, &gpu));
        let error = result.as_ref().err().map(|error| error.code().0);
        crate::app::log_event(
            "theme_frame_retained",
            serde_json::json!({
                "operation": operation,
                "windows": result.as_ref().map_or(0, |frame| frame.windows.len()),
                "hresult": error,
                "ms": started.elapsed().as_secs_f64() * 1000.0,
            }),
        );
        result.ok()
    }

    fn retain(windows: [Option<HWND>; 3], gpu: &ID3D11Device) -> Result<Self> {
        unsafe {
            let dxgi: IDXGIDevice = gpu.cast()?;
            let device: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let mut frame = Self {
                gpu: gpu.clone(),
                device,
                windows: Vec::new(),
            };
            for hwnd in windows.into_iter().flatten() {
                let contents = ClientFrame::capture(hwnd)?;
                let surface = frame.device.CreateSurface(
                    contents.width,
                    contents.height,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_ALPHA_MODE_IGNORE,
                )?;
                contents.upload(gpu, &surface)?;
                let visual = frame.device.CreateVisual()?;
                visual.SetContent(&surface)?;
                let target = frame.device.CreateTargetForHwnd(hwnd, true)?;
                target.SetRoot(&visual)?;
                frame.windows.push(RetainedWindow {
                    hwnd,
                    target,
                    visual,
                });
            }
            frame.device.Commit()?;
            frame.device.WaitForCommitCompletion()?;
            DwmFlush()?;
            Ok(frame)
        }
    }

    pub fn retains(&self, hwnd: HWND) -> bool {
        self.windows.iter().any(|target| target.hwnd == hwnd)
    }

    pub fn present(mut self, operation: Option<u64>, update_captions: impl FnOnce()) {
        let started = Instant::now();
        let redraw = self.prepare();
        // DWM owns the non-client frame. Request its color as close to the
        // client reveal as possible, after the native children finish painting.
        update_captions();
        if redraw.is_ok() && operation.is_some() {
            motion::reveal(&mut self);
        }
        let result = redraw.and(self.release());
        crate::app::log_event(
            "theme_frame_presented",
            serde_json::json!({
                "operation": operation,
                "hresult": result.err().map(|error| error.code().0),
                "ms": started.elapsed().as_secs_f64() * 1000.0,
            }),
        );
    }

    fn prepare(&self) -> Result<()> {
        unsafe {
            // Finish both the native controls and the Direct2D preview under
            // the retained frame before letting the compositor reveal them.
            // A failed repaint must not skip later clients or hide the first error.
            let mut result = Ok(());
            for window in &self.windows {
                let redraw = crate::repaint::palette(window.hwnd, true);
                if redraw.is_err() {
                    let _ = crate::repaint::palette(window.hwnd, false);
                }
                result = result.and(redraw);
            }
            result.and(DwmFlush())
        }
    }

    fn release(&mut self) -> Result<()> {
        if self.windows.is_empty() {
            return Ok(());
        }
        let mut result = Ok(());
        let result = unsafe {
            for window in &self.windows {
                result = result.and(window.target.SetRoot(None::<&IDCompositionVisual>));
            }
            result.and(self.device.Commit())
        };
        self.windows.clear();
        result
    }
}

fn create_gpu() -> Result<ID3D11Device> {
    let mut gpu = None;
    unsafe {
        let make_device = |driver, output: &mut Option<ID3D11Device>| {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(output),
                None,
                None,
            )
        };
        make_device(D3D_DRIVER_TYPE_HARDWARE, &mut gpu)
            .or_else(|_| make_device(D3D_DRIVER_TYPE_WARP, &mut gpu))?;
    }
    gpu.ok_or_else(|| Error::from_hresult(E_FAIL))
}

impl Drop for ThemeFrame {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
