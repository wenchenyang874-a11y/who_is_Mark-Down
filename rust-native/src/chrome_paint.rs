//! Anti-aliased shell decoration: rounded outlines, borders and vector icons.
//!
//! Problem: every app-drawn control used GDI `RoundRect`, which performs no
//! anti-aliasing at all. Rounded corners therefore showed hard pixel steps
//! next to the smooth Direct2D preview, and the toolbar icons were hand-built
//! polylines that did not match the product's icon language.
//!
//! Fix: rasterize a rounded outline into two coverage masks with tiny-skia
//! (already shipped for Mermaid and image export). The outer mask is the
//! visible outline, the inner mask is the fill area inset by the border, and
//! `outer - inner` is the border ring. Both colors are composited into one
//! premultiplied BGRA image in a single pass, so a corner pixel never receives
//! the border color twice, and the result is blended with `AlphaBlend` against
//! whatever the control already painted. Icons are the pinned Fluent SVGs
//! rendered by resvg at the final physical pixel size and tinted by coverage.
//!
//! The coverage cache is keyed by final pixel size, radius and border width,
//! so a DPI or theme change only changes colors, never geometry. When any
//! resource fails the caller keeps the previous GDI path for that frame and a
//! bounded-rate diagnostic records the failed stage.

use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_void,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
        BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        GetDC, HDC, HGDIOBJ, ReleaseDC, RestoreDC, SRCCOPY, SaveDC, SelectObject, SetViewportOrgEx,
    },
};

use crate::appearance::{self, Color};

/// Upper bound for cached coverage masks. Two masks per entry at 4 bytes per
/// pixel means this covers roughly 500k corner pixels, far more than the shell
/// ever shows at once, while still bounding a resize storm.
const MASK_CACHE_BYTES: usize = 4 * 1024 * 1024;

/// Icons are cached per (asset, pixel size). The bound only matters while a
/// window is dragged across monitors with different scale factors.
const ICON_CACHE_ENTRIES: usize = 64;

/// Circle-to-cubic constant. A quarter arc approximated by one cubic with this
/// tangent length stays within 0.02% of a true circle, far below one pixel.
const KAPPA: f32 = 0.552_284_8;

// ---------------------------------------------------------------------------
// Rounded outline
// ---------------------------------------------------------------------------

/// Coverage masks for one rounded outline size.
struct Mask {
    /// Coverage of the fill area (the outline inset by the border width).
    inner: Vec<u8>,
    /// Coverage of the border ring, already `outer - inner`.
    ring: Vec<u8>,
}

impl Mask {
    fn bytes(&self) -> usize {
        self.inner.len() + self.ring.len()
    }
}

/// Geometry identity of a mask. The radius keeps 1/16 pixel precision so a
/// fractional DPI scaling does not collapse distinct shapes into one entry.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MaskKey {
    width: u16,
    height: u16,
    radius: u16,
    border: u8,
}

#[derive(Default)]
struct MaskCache {
    entries: HashMap<MaskKey, Mask>,
    bytes: usize,
}

thread_local! {
    static MASKS: RefCell<MaskCache> = RefCell::new(MaskCache::default());
    static SCRATCH: RefCell<Option<Scratch>> = const { RefCell::new(None) };
    /// Destination surface for [`buffered`]. Kept separate from `SCRATCH`
    /// because that one supplies the source image for `AlphaBlend`.
    static BUFFER: RefCell<Option<Scratch>> = const { RefCell::new(None) };
    static ICONS: RefCell<HashMap<(u8, u16), Vec<u8>>> = RefCell::new(HashMap::new());
    static FAULTS: RefCell<HashMap<&'static str, Instant>> = RefCell::new(HashMap::new());
}

/// Draws an opaque control into an offscreen surface and copies it once.
///
/// Owner-draw buttons and cards previously filled the background and then
/// blended the shape and the text straight onto the window DC. Every state
/// change therefore presented an erased control for a moment, which is exactly
/// the flicker the design forbids: "不透明控件在自己的缓冲区内先填真实背景，再画
/// 装饰和文字，最后按有效裁剪区一次拷贝".
///
/// `body` draws in the same coordinates as `rect`, so callers keep their
/// existing geometry. `base` fills the whole rectangle first, which also
/// guarantees no stale pixels from a previous, larger paint leak through. If the
/// buffer cannot be created the body runs against the target DC instead: the
/// control still paints, only without the atomic copy.
pub fn buffered(dc: HDC, rect: &RECT, base: Color, body: impl FnOnce(HDC)) {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return;
    }
    // Allocate on the first paint (or a reentrant paint). A vacant slot used
    // to skip buffering forever, exposing the bare fill before the content.
    let Some(mut scratch) = BUFFER.with_borrow_mut(Option::take).or_else(Scratch::new) else {
        appearance::fill(dc, rect, base);
        body(dc);
        fault("buffered");
        return;
    };
    let saved = if scratch.ensure(width, height) {
        unsafe { SaveDC(scratch.dc) }
    } else {
        0
    };
    if saved == 0 {
        BUFFER.with_borrow_mut(|slot| *slot = Some(scratch));
        appearance::fill(dc, rect, base);
        body(dc);
        fault("buffered");
        return;
    }
    unsafe {
        let _ = SetViewportOrgEx(scratch.dc, -rect.left, -rect.top, None);
        appearance::fill(scratch.dc, rect, base);
        body(scratch.dc);
        // Still inside the shifted viewport, so the source coordinates are the
        // caller's own rectangle.
        let _ = BitBlt(
            dc,
            rect.left,
            rect.top,
            width,
            height,
            Some(scratch.dc),
            rect.left,
            rect.top,
            SRCCOPY,
        );
        let _ = RestoreDC(scratch.dc, saved);
    }
    BUFFER.with_borrow_mut(|slot| *slot = Some(scratch));
}

/// A reusable 32-bit top-down DIB plus memory DC. Small decorations are
/// composed here and copied once, which keeps GDI object counts flat across
/// theme and DPI switches instead of creating a bitmap per paint.
struct Scratch {
    screen: HDC,
    dc: HDC,
    bitmap: HGDIOBJ,
    stock: HGDIOBJ,
    width: i32,
    height: i32,
    bits: *mut u8,
}

pub fn with_bitmap<T>(width: i32, height: i32, draw: impl FnOnce(HDC) -> Option<T>) -> Option<T> {
    let mut surface = Scratch::new()?;
    if !surface.ensure(width, height) {
        return None;
    }
    draw(surface.dc)
}

impl Scratch {
    fn new() -> Option<Self> {
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return None;
            }
            let dc = CreateCompatibleDC(Some(screen));
            if dc.is_invalid() {
                let _ = ReleaseDC(None, screen);
                return None;
            }
            Some(Self {
                screen,
                dc,
                bitmap: HGDIOBJ::default(),
                stock: HGDIOBJ::default(),
                width: 0,
                height: 0,
                bits: std::ptr::null_mut(),
            })
        }
    }

    /// Grows the buffer to at least the requested size. Never shrinks: window
    /// resizes reuse the same allocation instead of thrashing the allocator.
    fn ensure(&mut self, width: i32, height: i32) -> bool {
        if width <= self.width && height <= self.height && !self.bits.is_null() {
            return true;
        }
        let width = width.max(self.width).max(1);
        let height = height.max(self.height).max(1);
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    // Negative height selects a top-down DIB so row 0 is the top.
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(bitmap) =
                CreateDIBSection(Some(self.screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                return false;
            };
            if bitmap.is_invalid() || bits.is_null() {
                return false;
            }
            let previous = SelectObject(self.dc, bitmap.into());
            if !self.bitmap.is_invalid() {
                // The old bitmap is no longer selected, so it can be released.
                let _ = DeleteObject(self.bitmap);
            } else {
                self.stock = previous;
            }
            self.bitmap = bitmap.into();
            self.width = width;
            self.height = height;
            self.bits = bits.cast();
            true
        }
    }

    /// The whole allocation. The buffer only grows, so a caller drawing a
    /// smaller shape must still address rows with [`Scratch::stride`]: the DIB
    /// row pitch is the *allocated* width, not the current shape's width.
    fn pixels(&mut self) -> &mut [u8] {
        let length = (self.width as usize) * (self.height as usize) * 4;
        unsafe { std::slice::from_raw_parts_mut(self.bits, length) }
    }

    fn stride(&self) -> usize {
        (self.width as usize) * 4
    }

    fn blend(&self, target: HDC, rect: &RECT, width: i32, height: i32) -> bool {
        unsafe {
            AlphaBlend(
                target,
                rect.left,
                rect.top,
                width,
                height,
                self.dc,
                0,
                0,
                width,
                height,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                },
            )
            .as_bool()
        }
    }
}

/// Blend a bounded premultiplied BGRA sample with its anti-aliased corners.
pub(crate) fn blend_image(dc: HDC, r: &RECT, width: i32, height: i32, pixels: &[u8]) {
    SCRATCH.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = Scratch::new();
        }
        let Some(s) = slot.as_mut() else { return };
        if !s.ensure(width, height) {
            return;
        }
        let stride = s.stride();
        for (dst, src) in s
            .pixels()
            .chunks_exact_mut(stride)
            .zip(pixels.chunks_exact(width as usize * 4))
        {
            dst[..src.len()].copy_from_slice(src);
        }
        unsafe {
            let _ = AlphaBlend(
                dc,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                s.dc,
                0,
                0,
                width,
                height,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                },
            );
        }
    })
}

impl Drop for Scratch {
    fn drop(&mut self) {
        unsafe {
            if !self.bitmap.is_invalid() {
                SelectObject(self.dc, self.stock);
                let _ = DeleteObject(self.bitmap);
            }
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
            if !self.screen.is_invalid() {
                let _ = ReleaseDC(None, self.screen);
            }
        }
    }
}

/// Tile a small rounded mask at the corners instead of rasterizing a
/// window-sized bitmap for each intermediate split position.
pub fn frame(dc: HDC, rect: RECT, dpi: i32, fill: Color, border: Color) {
    use windows::Win32::Graphics::Gdi::{IntersectClipRect, RectVisible};
    let RECT {
        left: l,
        top: t,
        right: r,
        bottom: b,
    } = rect;
    let c = 12 * dpi / 96;
    if r - l < 2 * c || b - t < 2 * c || !unsafe { RectVisible(dc, &rect) }.as_bool() {
        return;
    }
    let strip = |left, top, right, bottom, color| {
        appearance::fill(
            dc,
            &RECT {
                left,
                top,
                right,
                bottom,
            },
            color,
        )
    };
    let w = (dpi / 96).max(1);
    strip(l + c, t, r - c, b, fill);
    strip(l, t + c, l + c, b - c, fill);
    strip(r - c, t + c, r, b - c, fill);
    strip(l + c, t, r - c, t + w, border);
    strip(l + c, b - w, r - c, b, border);
    strip(l, t + c, l + w, b - c, border);
    strip(r - w, t + c, r, b - c, border);
    for (x, u) in [(l, l), (r - c, r - 2 * c)] {
        for (y, v) in [(t, t), (b - c, b - 2 * c)] {
            unsafe {
                let saved = SaveDC(dc);
                if saved == 0 {
                    continue;
                }
                let _ = IntersectClipRect(dc, x, y, x + c, y + c);
                rounded(
                    dc,
                    &RECT {
                        left: u,
                        top: v,
                        right: u + 2 * c,
                        bottom: v + 2 * c,
                    },
                    10.0,
                    dpi,
                    fill,
                    Some(border),
                );
                let _ = RestoreDC(dc, saved);
            }
        }
    }
}

/// Draws a rounded rectangle whose visible outline is exactly `rect`.
///
/// `radius_dip` is in device-independent pixels and is clamped to half of the
/// shorter side, so a pill-shaped scrollbar thumb and a 6 DIP button share the
/// same entry point. `outline` is one physical pixel wide in normal themes and
/// keeps the palette's high-contrast border color unchanged.
pub fn rounded(
    dc: HDC,
    rect: &RECT,
    radius_dip: f32,
    dpi: i32,
    fill: Color,
    outline: Option<Color>,
) {
    if !paint_rounded(dc, rect, radius_dip, dpi, fill, outline) {
        // The caller's control keeps a complete frame: the previous GDI path
        // still draws the whole shape, only without anti-aliasing.
        let diameter = (radius_dip * dpi as f32 / 96.0 * 2.0).round() as i32;
        appearance::round(dc, rect, diameter.max(2), fill, outline);
        fault("rounded");
    }
}

fn paint_rounded(
    dc: HDC,
    rect: &RECT,
    radius_dip: f32,
    dpi: i32,
    fill: Color,
    outline: Option<Color>,
) -> bool {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return true;
    }
    if width > i32::from(u16::MAX) || height > i32::from(u16::MAX) {
        return false;
    }
    let radius = radius_dip * dpi as f32 / 96.0;
    let border = if outline.is_some() {
        (dpi / 96).max(1) as u8
    } else {
        0
    };
    let key = MaskKey {
        width: width as u16,
        height: height as u16,
        radius: (radius * 16.0).round().clamp(0.0, f32::from(u16::MAX)) as u16,
        border,
    };
    MASKS.with_borrow_mut(|cache| {
        if !cache.entries.contains_key(&key) {
            let Some(mask) = build_mask(key) else {
                return false;
            };
            if cache.bytes + mask.bytes() > MASK_CACHE_BYTES {
                // Transient sizes from a live resize are cheap to rebuild and
                // must not evict a stable window into permanent misses.
                cache.entries.clear();
                cache.bytes = 0;
            }
            cache.bytes += mask.bytes();
            cache.entries.insert(key, mask);
        }
        let Some(mask) = cache.entries.get(&key) else {
            return false;
        };
        SCRATCH.with_borrow_mut(|slot| {
            let scratch = match slot.as_mut() {
                Some(scratch) => scratch,
                None => {
                    *slot = Scratch::new();
                    match slot.as_mut() {
                        Some(scratch) => scratch,
                        None => return false,
                    }
                }
            };
            if !scratch.ensure(width, height) {
                return false;
            }
            let stride = scratch.stride();
            let pixels = scratch.pixels();
            compose(pixels, stride, width, height, mask, fill, outline);
            scratch.blend(dc, rect, width, height)
        })
    })
}

/// Composites the fill and the border ring into premultiplied BGRA.
///
/// `inner` is the fill coverage `f`, `ring` is the border coverage `b`. The
/// combined alpha is `f + b - f*b/255` and the premultiplied source is
/// `fill*f*(1-b) + border*b`, which is the same result as painting the border
/// ring over the fill inside one pixel. Because the image is premultiplied,
/// `AlphaBlend` applies it correctly over any background the control already
/// painted, including hover tints and selected rows.
///
/// `stride` is the row pitch of the scratch surface in bytes and can be larger
/// than `width * 4` when a previous, larger shape allocated the buffer.
fn compose(
    pixels: &mut [u8],
    stride: usize,
    width: i32,
    height: i32,
    mask: &Mask,
    fill: Color,
    outline: Option<Color>,
) {
    let border = outline.unwrap_or(fill);
    let [fill_r, fill_g, fill_b] = fill.0;
    let [edge_r, edge_g, edge_b] = border.0;
    let plain = outline.is_none();
    let width = width as usize;
    for y in 0..height as usize {
        let start = y * stride;
        let Some(row) = pixels.get_mut(start..start + width * 4) else {
            return;
        };
        for (x, target) in row.chunks_exact_mut(4).enumerate() {
            let index = y * width + x;
            let inner = u32::from(mask.inner[index]);
            let ring = u32::from(mask.ring[index]);
            let (alpha, red, green, blue) = if plain {
                (
                    inner,
                    fill_r as u32 * inner / 255,
                    fill_g as u32 * inner / 255,
                    fill_b as u32 * inner / 255,
                )
            } else {
                // `ring` is already `outer - inner`, so the two coverages are
                // disjoint and their sum is the outline coverage of this pixel.
                // Attenuating the fill by the remaining border coverage would
                // count the ring twice and leave a fully covered pixel
                // semi-transparent, letting the background bleed through the
                // 1 px border on every curve.
                (
                    inner + ring,
                    (fill_r as u32 * inner + edge_r as u32 * ring) / 255,
                    (fill_g as u32 * inner + edge_g as u32 * ring) / 255,
                    (fill_b as u32 * inner + edge_b as u32 * ring) / 255,
                )
            };
            target[0] = blue as u8;
            target[1] = green as u8;
            target[2] = red as u8;
            target[3] = alpha as u8;
        }
    }
}

fn build_mask(key: MaskKey) -> Option<Mask> {
    let width = u32::from(key.width);
    let height = u32::from(key.height);
    if width == 0 || height == 0 {
        return None;
    }
    let radius = f32::from(key.radius) / 16.0;
    let outer = coverage(width, height, 0.0, radius)?;
    let border = f32::from(key.border);
    let inner = if border > 0.0 {
        coverage(width, height, border, (radius - border).max(0.0))?
    } else {
        outer.clone()
    };
    let ring = outer
        .iter()
        .zip(&inner)
        .map(|(outer, inner)| outer.saturating_sub(*inner))
        .collect();
    Some(Mask { inner, ring })
}

/// Anti-aliased coverage of a rounded rectangle inset by `inset` pixels.
pub(crate) fn coverage(width: u32, height: u32, inset: f32, radius: f32) -> Option<Vec<u8>> {
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    let left = inset;
    let top = inset;
    let right = width as f32 - inset;
    let bottom = height as f32 - inset;
    let count = (width as usize) * (height as usize);
    if right <= left || bottom <= top {
        return Some(vec![0; count]);
    }
    let path = outline_path(left, top, right, bottom, radius)?;
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(255, 255, 255, 255);
    paint.anti_alias = true;
    // Source replaces the transparent canvas, so the alpha channel is exactly
    // the shape coverage.
    paint.blend_mode = tiny_skia::BlendMode::Source;
    pixmap.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        tiny_skia::Transform::identity(),
        None,
    );
    let data = pixmap.data();
    Some(data.iter().skip(3).step_by(4).copied().collect())
}

fn outline_path(
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
) -> Option<tiny_skia::Path> {
    let radius = radius
        .max(0.0)
        .min((right - left) / 2.0)
        .min((bottom - top) / 2.0);
    let mut builder = tiny_skia::PathBuilder::new();
    let (l, t, r, b) = (left, top, right, bottom);
    let k = radius * KAPPA;
    builder.move_to(l + radius, t);
    builder.line_to(r - radius, t);
    builder.cubic_to(r - radius + k, t, r, t + radius - k, r, t + radius);
    builder.line_to(r, b - radius);
    builder.cubic_to(r, b - radius + k, r - radius + k, b, r - radius, b);
    builder.line_to(l + radius, b);
    builder.cubic_to(l + radius - k, b, l, b - radius + k, l, b - radius);
    builder.line_to(l, t + radius);
    builder.cubic_to(l, t + radius - k, l + radius - k, t, l + radius, t);
    builder.close();
    builder.finish()
}

// ---------------------------------------------------------------------------
// Icons
// ---------------------------------------------------------------------------

/// Pinned Fluent UI System Icons (regular, 20 px grid).
///
/// Every asset comes from commit
/// `22975127fa97406fba794a2e383b2eabd24a82f9` of microsoft/fluentui-system-icons
/// and ships with its MIT license in `assets/icons/LICENSE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Navigation,
    Folder,
    FolderOpen,
    Save,
    Search,
    Shirt,
    PanelLeft,
    Document,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    ChevronTurn(u8),
    Minimize,
    Restore,
    CaptionClose,
    Dismiss,
    Bold,
    Italic,
    Strike,
    Quote,
    Replace,
    ReplaceAll,
    Check,
    Edit,
    Help,
    Keyboard,
}

impl Icon {
    fn key(self) -> u8 {
        match self {
            Self::Navigation => 0,
            Self::Folder => 1,
            Self::FolderOpen => 2,
            Self::Save => 3,
            Self::Search => 4,
            Self::Shirt => 5,
            Self::PanelLeft => 6,
            Self::Document => 7,
            Self::ChevronDown => 8,
            Self::ChevronUp => 9,
            Self::ChevronRight => 10,
            Self::ChevronTurn(step) => 32 + step.min(18),
            Self::Minimize => 18,
            Self::Restore => 19,
            Self::CaptionClose => 20,
            Self::Dismiss => 11,
            Self::Bold => 14,
            Self::Italic => 15,
            Self::Strike => 16,
            Self::Quote => 17,
            Self::Replace => 12,
            Self::ReplaceAll => 13,
            Self::Check => 21,
            Self::Edit => 22,
            Self::Help => 23,
            Self::Keyboard => 24,
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::Navigation => include_str!("../assets/icons/ic_fluent_navigation_20_regular.svg"),
            Self::Folder => include_str!("../assets/icons/ic_fluent_folder_20_regular.svg"),
            Self::FolderOpen => {
                include_str!("../assets/icons/ic_fluent_folder_open_20_regular.svg")
            }
            Self::Save => include_str!("../assets/icons/ic_fluent_save_20_regular.svg"),
            Self::Search => include_str!("../assets/icons/ic_fluent_search_20_regular.svg"),
            Self::Shirt => include_str!("../assets/icons/ic_fluent_shirt_20_regular.svg"),
            Self::PanelLeft => include_str!("../assets/icons/ic_fluent_panel_left_20_regular.svg"),
            Self::Document => include_str!("../assets/icons/ic_fluent_document_20_regular.svg"),
            Self::ChevronDown => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M5 8L10 13L15 8" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
            }
            Self::Replace => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><g fill="none" stroke="black" stroke-width="1.55" stroke-linejoin="round" stroke-linecap="round"><rect x="2" y="2.5" width="7" height="5" rx="1"/><path d="M3 10v4.5h5m-2.5-2.5L8 14.5 5.5 17"/><rect x="11" y="12" width="7" height="5" rx="1" fill="black"/></g></svg>"#
            }
            Self::Check => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M3 10L8 15L17 5" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" fill="none"/></svg>"#
            }
            Self::Edit => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M3 17L4 13L14 3Q15 2 16 3L17 4Q18 5 17 6L7 16Z M12.5 4.5L15.5 7.5" stroke="black" stroke-width="1.5" stroke-linejoin="round" fill="none"/></svg>"#
            }
            Self::Keyboard => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><g fill="none" stroke="black" stroke-width="1.4" stroke-linecap="round"><rect x="1.5" y="4" width="17" height="12" rx="2"/><path d="M5 7.5h.2m3 0h.2m3 0h.2m3 0h.2M5 10.2h.2m3 0h.2m3 0h.2m3 0h.2M7 13h6"/></g></svg>"#
            }
            Self::Help => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><g stroke="black" stroke-width="1.5" fill="none" stroke-linecap="round"><circle cx="10" cy="10" r="8"/><path d="M7.6 7.8C7.7 4.4 13.6 4.7 12.3 8.4C12 9.4 10 9.6 10 11.6M10 14v.2"/></g></svg>"#
            }
            Self::ReplaceAll => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><g fill="none" stroke="black" stroke-width="1.55" stroke-linecap="round" stroke-linejoin="round"><path d="M6.5 2.5H16A1.5 1.5 0 0 1 17.5 4V13.5"/><rect x="2.5" y="5.5" width="12" height="12" rx="1.5"/><path d="M5.5 9v3h6m-2.25-2.25L11.5 12l-2.25 2.25"/></g></svg>"#
            }
            Self::Bold => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M6 10H12a3.5 3.5 0 0 0 0-7H6V17H12a3.5 3.5 0 0 0 0-7" fill="none" stroke="black" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
            }
            Self::Italic => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M9 3h7M4 17h7M12.5 3l-5 14" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
            }
            Self::Strike => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M15 5C13 2 5 2 5 6C5 8 7 9 10 10C13 11 15 12 15 14C15 18 7 18 5 15M2 10h16" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
            }
            Self::Quote => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M8 4C4 5 2 8 2 12V16H8V10H5Q5 7 9 6ZM17 4C13 5 11 8 11 12V16H17V10H14Q14 7 18 6Z" fill="black" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
            }
            Self::Minimize => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 10 10"><path d="M0 5.5H10" stroke="black"/></svg>"#
            }
            Self::Restore => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 10 10"><g fill="none" stroke="black"><rect x=".5" y="2.5" width="7" height="7" rx="1"/><path d="M2.5 2V1.5Q2.5 .5 3.5 .5H8.5Q9.5 .5 9.5 1.5V6.5Q9.5 7.5 8.5 7.5H8"/></g></svg>"#
            }
            Self::CaptionClose => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 10 10"><path d="M.5 .5L9.5 9.5M.5 9.5L9.5 .5" stroke="black"/></svg>"#
            }
            Self::Dismiss => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M5 5L15 15M5 15L15 5" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round"/></svg>"#
            }
            Self::ChevronRight | Self::ChevronTurn(_) => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M8 5L13 10L8 15" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
            }
            Self::ChevronUp => {
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M5 12L10 7L15 12" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
            }
        }
    }
}

/// Draws an icon centred in `rect`, tinted with `color`.
pub fn icon(dc: HDC, rect: &RECT, icon: Icon, color: Color) {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let size = width.min(height);
    if size <= 0 {
        return;
    }
    if !paint_icon(dc, rect, icon, color, size) {
        // No previous GDI icon exists for every asset; leaving the slot empty
        // for one frame is better than drawing a misleading shape.
        fault("icon");
    }
}

fn paint_icon(dc: HDC, rect: &RECT, icon: Icon, color: Color, size: i32) -> bool {
    ICONS.with_borrow_mut(|cache| {
        let key = (icon.key(), size as u16);
        if !cache.contains_key(&key) {
            let Some(coverage) = render_icon(icon, size) else {
                return false;
            };
            if cache.len() >= ICON_CACHE_ENTRIES {
                cache.clear();
            }
            cache.insert(key, coverage);
        }
        let Some(coverage) = cache.get(&key) else {
            return false;
        };
        SCRATCH.with_borrow_mut(|slot| {
            let scratch = match slot.as_mut() {
                Some(scratch) => scratch,
                None => {
                    *slot = Scratch::new();
                    match slot.as_mut() {
                        Some(scratch) => scratch,
                        None => return false,
                    }
                }
            };
            if !scratch.ensure(size, size) {
                return false;
            }
            let stride = scratch.stride();
            let pixels = scratch.pixels();
            for y in 0..size as usize {
                let start = y * stride;
                let Some(row) = pixels.get_mut(start..start + size as usize * 4) else {
                    return false;
                };
                for (x, target) in row.chunks_exact_mut(4).enumerate() {
                    let alpha = u32::from(coverage[y * size as usize + x]);
                    target[0] = (color.0[2] as u32 * alpha / 255) as u8;
                    target[1] = (color.0[1] as u32 * alpha / 255) as u8;
                    target[2] = (color.0[0] as u32 * alpha / 255) as u8;
                    target[3] = alpha as u8;
                }
            }
            scratch.blend(dc, rect, size, size)
        })
    })
}

/// Premultiplied BGRA pixels for a native image list. The sidebar keeps its
/// existing icon indices and list behaviour; only the bitmap gains per-pixel
/// alpha so the tree's own background shows through the edges.
pub fn icon_pixels(icon: Icon, size: i32, color: Color) -> Option<Vec<u8>> {
    let coverage = render_icon(icon, size)?;
    let mut pixels = vec![0_u8; coverage.len() * 4];
    for (index, target) in pixels.chunks_exact_mut(4).enumerate() {
        let alpha = u32::from(coverage[index]);
        target[0] = (color.0[2] as u32 * alpha / 255) as u8;
        target[1] = (color.0[1] as u32 * alpha / 255) as u8;
        target[2] = (color.0[0] as u32 * alpha / 255) as u8;
        target[3] = alpha as u8;
    }
    Some(pixels)
}

fn render_icon(icon: Icon, size: i32) -> Option<Vec<u8>> {
    let tree = resvg::usvg::Tree::from_str(icon.source(), &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size as u32, size as u32)?;
    let scale = size as f32 / 20.0;
    let mut transform = tiny_skia::Transform::from_scale(scale, scale);
    if let Icon::ChevronTurn(step) = icon {
        transform = transform.pre_rotate_at(f32::from(step.min(18)) * 5., 10., 10.);
    }
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    // The asset is a single opaque color; its alpha channel is the coverage we
    // re-tint with the current palette.
    Some(pixmap.data().iter().skip(3).step_by(4).copied().collect())
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Records a failed decoration stage at most once per ten seconds. Painting
/// happens on every mouse move, so an unconditional log would drown the stream
/// the moment one bitmap allocation starts failing.
fn fault(stage: &'static str) {
    let report = FAULTS.with_borrow_mut(|faults| {
        let now = Instant::now();
        match faults.get(stage) {
            Some(last) if now.duration_since(*last) < Duration::from_secs(10) => false,
            _ => {
                faults.insert(stage, now);
                true
            }
        }
    });
    if report {
        crate::app::log_event("chrome_paint_failed", serde_json::json!({ "stage": stage }));
    }
}

/// Releases every cached mask, icon and the scratch surface. Called when the
/// shell repaints from scratch after a theme or DPI change so the next frame
/// cannot reuse a shape built for the previous scale.
pub fn invalidate() {
    MASKS.with_borrow_mut(|cache| {
        cache.entries.clear();
        cache.bytes = 0;
    });
    ICONS.with_borrow_mut(HashMap::clear);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::GetPixel;

    #[test]
    fn first_buffered_paint_preserves_destination_until_the_copy() {
        let rect = RECT {
            left: 0,
            top: 0,
            right: 16,
            bottom: 16,
        };
        let mut target = Scratch::new().expect("target DC");
        assert!(target.ensure(rect.right, rect.bottom));
        let previous = Color::hex(0x204868);
        let background = Color::hex(0x172033);
        let foreground = Color::hex(0x96cad1);
        appearance::fill(target.dc, &rect, previous);

        buffered(target.dc, &rect, background, |dc| {
            assert_eq!(unsafe { GetPixel(target.dc, 8, 8) }, previous.rgb());
            assert_eq!(unsafe { GetPixel(dc, 8, 8) }, background.rgb());
            appearance::fill(dc, &rect, foreground);
        });

        assert_eq!(unsafe { GetPixel(target.dc, 8, 8) }, foreground.rgb());
    }

    /// A 6 DIP corner at 150% must produce a smooth diagonal: at least four
    /// distinct coverage levels along the corner, and a fully opaque center.
    #[test]
    fn corner_coverage_is_anti_aliased() {
        let mask = build_mask(MaskKey {
            width: 40,
            height: 40,
            radius: 9 * 16,
            border: 0,
        })
        .expect("mask");
        let levels: std::collections::HashSet<u8> = mask
            .inner
            .iter()
            .copied()
            .filter(|value| *value > 0 && *value < 255)
            .collect();
        assert!(levels.len() >= 4, "partial coverage levels: {levels:?}");
        assert_eq!(mask.inner[20 * 40 + 20], 255, "center must be opaque");
        assert_eq!(mask.inner[0], 0, "outside the radius must stay clear");
    }

    /// The composed alpha must equal the outline coverage, not something less.
    /// `ring` is `outer - inner`, so a pixel the outline covers completely has
    /// to end up fully opaque; an earlier version attenuated the fill by the
    /// remaining border coverage and left such a pixel at alpha 200.
    #[test]
    fn composed_alpha_equals_outline_coverage() {
        let (width, height) = (72, 34);
        let mask = build_mask(MaskKey {
            width,
            height,
            radius: 6 * 16,
            border: 1,
        })
        .expect("mask");
        let mut pixels = vec![0_u8; mask.inner.len() * 4];
        compose(
            &mut pixels,
            width as usize * 4,
            width as i32,
            height as i32,
            &mask,
            Color([200, 100, 50]),
            Some(Color([10, 20, 30])),
        );
        let mut shared = 0;
        for (index, pixel) in pixels.chunks_exact(4).enumerate() {
            let inner = u16::from(mask.inner[index]);
            let ring = u16::from(mask.ring[index]);
            assert_eq!(
                u16::from(pixel[3]),
                inner + ring,
                "pixel {index} alpha must equal its outline coverage"
            );
            if inner > 0 && ring > 0 {
                shared += 1;
            }
        }
        assert!(
            shared > 0,
            "the sample must include pixels shared by the fill and the border"
        );
    }

    /// The border ring must not double-count: fill and ring coverage can never
    /// exceed full opacity for one pixel.
    #[test]
    fn border_ring_stays_within_full_coverage() {
        let mask = build_mask(MaskKey {
            width: 30,
            height: 30,
            radius: 6 * 16,
            border: 1,
        })
        .expect("mask");
        for (index, (inner, ring)) in mask.inner.iter().zip(&mask.ring).enumerate() {
            let total = u16::from(*inner) + u16::from(*ring);
            assert!(total <= 255, "pixel {index} sums to {total}");
        }
        assert!(
            mask.ring.contains(&255),
            "the straight edges must be a solid one-pixel ring"
        );
    }

    /// Premultiplied output must never exceed its own alpha, otherwise
    /// `AlphaBlend` brightens the control behind it.
    #[test]
    fn composed_pixels_are_premultiplied() {
        let mask = build_mask(MaskKey {
            width: 24,
            height: 24,
            radius: 12 * 16,
            border: 1,
        })
        .expect("mask");
        let mut pixels = vec![0_u8; mask.inner.len() * 4];
        compose(
            &mut pixels,
            24 * 4,
            24,
            24,
            &mask,
            Color([200, 100, 50]),
            Some(Color([10, 20, 30])),
        );
        for pixel in pixels.chunks_exact(4) {
            let alpha = u32::from(pixel[3]);
            for channel in &pixel[..3] {
                assert!(
                    u32::from(*channel) <= alpha,
                    "channel {channel} exceeds alpha {alpha}"
                );
            }
        }
    }

    /// A shape drawn into a scratch surface that a previous, larger shape
    /// allocated must still use the allocation's row pitch. Addressing rows by
    /// the current shape's width smears every row and was the first prototype
    /// defect, so this pins the contract.
    #[test]
    fn compose_respects_surface_stride() {
        let mask = build_mask(MaskKey {
            width: 4,
            height: 2,
            radius: 0,
            border: 0,
        })
        .expect("mask");
        // The surface was allocated for a 16 px wide shape.
        let stride = 16 * 4;
        let mut pixels = vec![7_u8; stride * 4];
        compose(
            &mut pixels,
            stride,
            4,
            2,
            &mask,
            Color([255, 255, 255]),
            None,
        );
        for y in 0..2 {
            for x in 0..4 {
                let offset = y * stride + x * 4;
                assert_eq!(pixels[offset + 3], 255, "row {y} pixel {x} alpha");
                assert_eq!(
                    pixels[offset], 255,
                    "row {y} pixel {x} must stay inside its own row"
                );
            }
            // Everything right of the shape keeps the untouched fill.
            assert_eq!(pixels[y * stride + 4 * 4], 7, "row {y} after the shape");
        }
    }

    /// Every pinned asset must parse and render a non-empty shape at the three
    /// toolbar scales, so a corrupted download cannot silently blank a button.
    #[test]
    fn pinned_icons_render_at_every_scale() {
        for icon in [
            Icon::Navigation,
            Icon::Folder,
            Icon::FolderOpen,
            Icon::Save,
            Icon::Search,
            Icon::Shirt,
            Icon::PanelLeft,
            Icon::Document,
            Icon::ChevronRight,
            Icon::ChevronDown,
            Icon::ChevronUp,
            Icon::Bold,
            Icon::Italic,
            Icon::Strike,
            Icon::Quote,
            Icon::Dismiss,
            Icon::Replace,
            Icon::ReplaceAll,
            Icon::Check,
            Icon::Edit,
            Icon::Help,
            Icon::Keyboard,
        ] {
            for size in [16, 20, 24] {
                let coverage = render_icon(icon, size).expect("icon renders");
                assert_eq!(coverage.len(), (size * size) as usize);
                assert!(
                    coverage.iter().any(|value| *value > 0),
                    "{icon:?} produced no pixels at {size}px"
                );
            }
        }
    }
}

#[cfg(test)]
mod caption_tests {
    use super::*;

    #[test]
    fn caption_glyphs_fill_their_requested_width() {
        for icon in [Icon::Minimize, Icon::Restore, Icon::CaptionClose] {
            for size in [10, 13, 15] {
                let mask = render_icon(icon, size).unwrap();
                let width = size as usize;
                assert!(mask.chunks_exact(width).any(|line| line[0] > 32));
                assert!(mask.chunks_exact(width).any(|line| line[width - 1] > 32));
            }
        }
    }
}
