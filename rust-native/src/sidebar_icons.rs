use crate::appearance::{self, Color, Palette};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::*,
    UI::Controls::*,
};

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
            let handle = ImageList_Create(size, size, ILC_COLOR24 | ILC_MASK, 3, 0);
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
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, size, size);
            let _ = ReleaseDC(Some(window), screen);
            let added = if dc.is_invalid() || bitmap.is_invalid() {
                false
            } else {
                let previous = SelectObject(dc, bitmap.into());
                let mask = Color::hex(0xff00ff);
                let bounds = RECT {
                    right: size,
                    bottom: size,
                    ..Default::default()
                };
                // ImageList_AddMasked reads pixels from a bitmap detached from the DC.
                let mut added = true;
                for icon in [FOLDER, DOCUMENT, CURRENT] {
                    appearance::fill(dc, &bounds, mask);
                    draw(dc, dpi, palette, icon);
                    SelectObject(dc, previous);
                    added &= ImageList_AddMasked(handle, bitmap, mask.rgb()) == icon;
                    SelectObject(dc, bitmap.into());
                }
                SelectObject(dc, previous);
                added
            };
            if !bitmap.is_invalid() {
                let _ = DeleteObject(bitmap.into());
            }
            if !dc.is_invalid() {
                let _ = DeleteDC(dc);
            }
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

unsafe fn draw(dc: HDC, dpi: i32, palette: Palette, icon: i32) {
    let accent = if palette.high_contrast() {
        palette.ink
    } else {
        palette.link
    };
    let outline = if icon == DOCUMENT {
        palette.muted
    } else {
        accent
    };
    let fill = if icon == DOCUMENT || palette.high_contrast() {
        None
    } else {
        Some(
            palette
                .navigation()
                .mix(accent, if icon == CURRENT { 31 } else { 15 }),
        )
    };
    let points = |values: &[(i32, i32)]| -> Vec<POINT> {
        values
            .iter()
            .map(|&(x, y)| POINT {
                x: x * dpi / 96,
                y: y * dpi / 96,
            })
            .collect()
    };
    unsafe {
        let saved = SaveDC(dc);
        let pen = CreatePen(PS_SOLID, (dpi / 96).max(1), outline.rgb());
        let brush = fill.map(|color| CreateSolidBrush(color.rgb()));
        SelectObject(dc, pen.into());
        SelectObject(
            dc,
            brush.map_or_else(|| GetStockObject(NULL_BRUSH), Into::into),
        );
        if icon == FOLDER {
            let _ = Polygon(
                dc,
                &points(&[(1, 5), (7, 5), (9, 7), (16, 7), (16, 14), (1, 14)]),
            );
        } else {
            let _ = Polygon(dc, &points(&[(3, 2), (10, 2), (14, 6), (14, 16), (3, 16)]));
            let _ = Polyline(dc, &points(&[(10, 2), (10, 6), (14, 6)]));
            let _ = Polyline(dc, &points(&[(6, 9), (12, 9)]));
            let _ = Polyline(dc, &points(&[(6, 12), (12, 12)]));
        }
        let _ = RestoreDC(dc, saved);
        let _ = DeleteObject(pen.into());
        if let Some(brush) = brush {
            let _ = DeleteObject(brush.into());
        }
    }
}
