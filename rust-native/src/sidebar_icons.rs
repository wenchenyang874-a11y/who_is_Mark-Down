//! Sidebar tree icons as a 32-bit alpha image list.
//!
//! Problem: the tree icons were hand-drawn GDI polygons added through
//! `ImageList_AddMasked`, so every edge was hard-keyed against a magenta mask
//! and nothing could be anti-aliased.
//!
//! Fix: render the pinned Fluent assets at the list's physical size, tint them
//! with the current palette, and add them as a 32-bit premultiplied bitmap to
//! an `ILC_COLOR32` list. The tree keeps its existing image indices, so only
//! the pixels change.

use crate::{
    appearance::{Color, Palette},
    chrome_paint,
};
use windows::Win32::{Foundation::HWND, Graphics::Gdi::*, UI::Controls::*};

pub const FOLDER: i32 = 0;
pub const DOCUMENT: i32 = 1;
pub const CURRENT: i32 = 2;

pub struct Images {
    pub handle: HIMAGELIST,
    pub palette: Palette,
    pub dpi: i32,
}

impl Images {
    pub fn new(window: HWND, dpi: i32, palette: Palette) -> Option<Self> {
        let size = 19 * dpi / 96;
        unsafe {
            let handle = ImageList_Create(size, size, ILC_COLOR32 | ILC_MASK, 3, 0);
            if handle.is_invalid() {
                return None;
            }
            let images = Self {
                handle,
                palette,
                dpi,
            };
            let screen = GetDC(Some(window));
            if screen.is_invalid() {
                return None;
            }
            let mut added = true;
            for icon in [FOLDER, DOCUMENT, CURRENT] {
                added &= add(screen, handle, size, icon, palette);
            }
            let _ = ReleaseDC(Some(window), screen);
            added.then_some(images)
        }
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        unsafe {
            let _ = ImageList_Destroy(Some(self.handle));
        }
    }
}

/// Adds one icon as a premultiplied 32-bit bitmap plus a 1-bit mask.
///
/// `ILC_COLOR32` keeps the alpha channel for anti-aliased edges, and the mask
/// marks the fully clear pixels so `ILD_TRANSPARENT` stays correct even where
/// a drawing path only honours the mask.
unsafe fn add(screen: HDC, handle: HIMAGELIST, size: i32, icon: i32, palette: Palette) -> bool {
    let Some(asset) = asset(icon) else {
        return false;
    };
    let color = tint(icon, palette);
    let Some(pixels) = chrome_paint::icon_pixels(asset, size, color) else {
        return false;
    };
    unsafe {
        let Some(bitmap) = dib(screen, size, 32, &pixels) else {
            return false;
        };
        let Some(mask) = dib(screen, size, 1, &mask_bits(&pixels, size)) else {
            let _ = DeleteObject(bitmap.into());
            return false;
        };
        let index = ImageList_Add(handle, bitmap, Some(mask));
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(bitmap.into());
        index == icon
    }
}

/// Monochrome transparency mask: a set bit hides the pixel.
fn mask_bits(pixels: &[u8], size: i32) -> Vec<u8> {
    let width = size as usize;
    let stride = width.div_ceil(32) * 4;
    let mut bits = vec![0_u8; stride * width];
    for y in 0..width {
        for x in 0..width {
            if pixels[(y * width + x) * 4 + 3] == 0 {
                bits[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    bits
}

/// `BITMAPINFO` with the two palette entries a 1 bpp DIB requires.
///
/// `BITMAPINFO` only carries one `RGBQUAD`. With `biClrUsed = 0` GDI expects
/// two entries for a monochrome bitmap and reads the second one past the end of
/// the structure, so the mask colours would depend on whatever happened to sit
/// next in memory. Passing an explicit black/white palette keeps the read in
/// bounds and makes the result deterministic.
#[repr(C)]
struct MonoInfo {
    header: BITMAPINFOHEADER,
    colors: [RGBQUAD; 2],
}

unsafe fn dib(screen: HDC, size: i32, depth: u16, pixels: &[u8]) -> Option<HBITMAP> {
    unsafe {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: depth,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mono = MonoInfo {
            header,
            colors: [
                RGBQUAD {
                    rgbBlue: 0,
                    rgbGreen: 0,
                    rgbRed: 0,
                    rgbReserved: 0,
                },
                RGBQUAD {
                    rgbBlue: 255,
                    rgbGreen: 255,
                    rgbRed: 255,
                    rgbReserved: 0,
                },
            ],
        };
        let plain = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let info = if depth == 1 {
            &mono as *const MonoInfo as *const BITMAPINFO
        } else {
            &plain
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bitmap =
            CreateDIBSection(Some(screen), info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bitmap.is_invalid() || bits.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
        Some(bitmap)
    }
}

pub fn asset(icon: i32) -> Option<chrome_paint::Icon> {
    match icon {
        FOLDER => Some(chrome_paint::Icon::Folder),
        DOCUMENT | CURRENT => Some(chrome_paint::Icon::Document),
        _ => None,
    }
}

/// The current document and an ordinary document share the Document shape and
/// are told apart by colour, exactly as the design asks.
pub fn tint(icon: i32, palette: Palette) -> Color {
    if palette.high_contrast() {
        return palette.ink;
    }
    match icon {
        DOCUMENT => palette.muted,
        _ => palette.link,
    }
}
