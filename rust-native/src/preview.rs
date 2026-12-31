use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};
use wimd_markdown::{
    BlockContent, BlockStyle, Graphic, Highlight, Layout, RichText, RowAlignment, ViewportFlow,
};
use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, HWND},
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
                },
                *,
            },
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
    },
    core::{BOOL, Interface, Result, w},
};
use windows_numerics::Vector2;

use crate::{
    appearance::{self, Color, Font, Palette},
    images::Pixels,
    preview_selection::{Position, Selection},
};

#[cfg(test)]
#[path = "preview_cache_tests.rs"]
mod cache_tests;
#[path = "preview_table.rs"]
mod table;

const PAGE_EDGE: f32 = 12.0;
const CONTENT_WIDTH: f32 = 740.0;
const CONTENT_TOP: f32 = PAGE_EDGE + 30.0;
// The last row extent already includes the trailing 14 DIP paragraph gap.
const END_SPACE: f32 = CONTENT_TOP - 14.0;
pub(crate) const VERTICAL_SPACE: f32 = CONTENT_TOP + END_SPACE;

pub struct Preview {
    graphics: ID2D1Factory,
    text_factory: IDWriteFactory,
    typography: Typography,
    surface: Option<Surface>,
    layouts: RefCell<TextCache>,
    picture_slots: RefCell<HashMap<(Graphic, bool), (f32, f32)>>,
}

struct Typography {
    latin_bold: Option<windows::core::PCWSTR>,
    code_collection: Option<IDWriteFontCollection>,
    code_family: Vec<u16>,
    body: IDWriteTextFormat,
    bold: IDWriteTextFormat,
    code: IDWriteTextFormat,
    headings: [IDWriteTextFormat; 6],
    caption: IDWriteTextFormat,
    fold_markers: [IDWriteTextLayout; 2],
    asset_labels: [IDWriteTextLayout; 6],
}

struct Surface {
    target: ID2D1HwndRenderTarget,
    size: D2D_SIZE_U,
    dpi: f32,
    palette: Palette,
    ink: ID2D1SolidColorBrush,
    border: ID2D1SolidColorBrush,
    page_margin: ID2D1SolidColorBrush,
    muted: ID2D1SolidColorBrush,
    accent: ID2D1SolidColorBrush,
    marker_ink: ID2D1SolidColorBrush,
    marker_fill: ID2D1SolidColorBrush,
    soft_panel: ID2D1SolidColorBrush,
    link: ID2D1SolidColorBrush,
    code_background: ID2D1SolidColorBrush,
    selection: ID2D1SolidColorBrush,
    code_control: ID2D1SolidColorBrush,
    bitmaps: RefCell<HashMap<Graphic, PreviewBitmap>>,
    backdrop: RefCell<Option<(u64, Option<ID2D1Bitmap>)>>,
    code_colors: RefCell<HashMap<[u8; 3], ID2D1SolidColorBrush>>,
}

pub struct Scene<'a> {
    pub number_style: u8,
    pub background: Option<(u64, &'a Pixels, u8)>,
    pub layout: &'a Layout,
    pub revision: Option<u64>,
    pub visible_rows: &'a [usize],
    pub start: usize,
    pub offset: f32,
    pub folded: &'a HashSet<String>,
    pub details: &'a HashSet<usize>,
    pub images: &'a HashMap<Graphic, Option<Pixels>>,
    pub image_revision: u64,
    pub code_offsets: &'a HashMap<usize, f32>,
    pub code_hover: &'a CodeHover,
    pub code_copied: &'a HashMap<usize, Instant>,
    pub code_drag_row: Option<usize>,
    pub matches: crate::find_bar::Matches,
    pub selection: Option<Selection>,
    pub keyboard_index: Option<usize>,
}

#[derive(Clone)]
pub enum Interaction {
    Task {
        marker: Range<usize>,
        checked: bool,
        bounds: D2D_RECT_F,
    },
    Fold(String),
    Link(String),
    Picture(PictureHit),
    CopyCode(usize),
    Details(usize),
}

#[derive(Clone, Copy, PartialEq)]
pub enum CodeControl {
    Copy(usize),
    Scroll(usize),
}

#[derive(Default)]
pub struct CodeHover {
    active: Option<CodeControl>,
    previous: Option<CodeControl>,
    since: Option<Instant>,
    active_start: f32,
    previous_start: f32,
}

impl CodeHover {
    const TIME: Duration = Duration::from_millis(120);

    pub fn set(&mut self, control: Option<CodeControl>) -> bool {
        if self.active == control {
            return false;
        }
        let active_start = control.map_or(0.0, |control| self.strength(control));
        self.previous_start = self.active.map_or(0.0, |control| self.strength(control));
        self.active_start = active_start;
        self.previous = std::mem::replace(&mut self.active, control);
        self.since = Some(Instant::now());
        true
    }

    pub fn animating(&self) -> bool {
        self.since.is_some_and(|since| since.elapsed() < Self::TIME)
    }

    fn strength(&self, control: CodeControl) -> f32 {
        let progress = self.since.map_or(1.0, |since| {
            (since.elapsed().as_secs_f32() / Self::TIME.as_secs_f32()).min(1.0)
        });
        if self.active == Some(control) {
            self.active_start + (1.0 - self.active_start) * progress
        } else if self.previous == Some(control) {
            self.previous_start * (1.0 - progress)
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy)]
pub struct CodeRail {
    pub row: usize,
    bounds: D2D_RECT_F,
    thumb_width: f32,
    thumb_left: f32,
    maximum: f32,
}

impl CodeRail {
    fn new(row: usize, bounds: D2D_RECT_F, maximum: f32, offset: f32) -> Self {
        let width = bounds.right - bounds.left;
        let thumb_width = (width * width / (width + maximum)).clamp(20.0_f32.min(width), width);
        let thumb_left = bounds.left + (width - thumb_width) * offset / maximum;
        Self {
            row,
            bounds,
            thumb_width,
            thumb_left,
            maximum,
        }
    }

    pub fn grab(self, x: f32) -> f32 {
        if x >= self.thumb_left && x <= self.thumb_left + self.thumb_width {
            x - self.thumb_left
        } else {
            self.thumb_width / 2.0
        }
    }

    pub fn offset(self, x: f32, grab: f32) -> f32 {
        let travel = self.bounds.right - self.bounds.left - self.thumb_width;
        if travel <= f32::EPSILON {
            return 0.0;
        }
        ((x - self.bounds.left - grab) / travel).clamp(0.0, 1.0) * self.maximum
    }
}

struct Hit {
    bounds: D2D_RECT_F,
    target: Interaction,
}

struct TextHit {
    body_y: f32,
    bounds: D2D_RECT_F,
    x: f32,
    text: Rc<MeasuredText>,
}

struct SourceRegion {
    row: usize,
    bounds: D2D_RECT_F,
}

#[derive(Clone)]
pub struct PictureHit {
    pub bounds: D2D_RECT_F,
    pub graphic: Graphic,
    pub link: Option<String>,
}

#[derive(Default)]
pub struct Frame {
    number_style: u8,
    pub background_drawn: bool,
    pub background_error: Option<i32>,
    pub count: usize,
    pub layouts_built: usize,
    pub layout_hits: usize,
    pub graphics_drawn: usize,
    pub assets_pending: usize,
    pub row_extents: Vec<(usize, f32)>,
    pub content_fits: bool,
    hits: Vec<Hit>,
    text_hits: Vec<TextHit>,
    source_regions: Vec<SourceRegion>,
    pictures: Vec<PictureHit>,
    code_rails: Vec<CodeRail>,
    matches: crate::find_bar::Matches,
    pub hit_bounds: Option<(usize, D2D_RECT_F)>,
    selection: Option<Selection>,
    keyboard: Vec<Hit>,
}

fn contains(bounds: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= bounds.left && x < bounds.right && y >= bounds.top && y < bounds.bottom
}

impl Frame {
    // Selection deliberately snaps to nearby text. A source jump must instead
    // stay inside the hit block, even on an image or between table cells.
    pub fn source_hit(&self, x: f32, y: f32) -> Option<crate::preview_selection::SourceHit> {
        use crate::preview_selection::SourceHit;
        let row = self
            .source_regions
            .iter()
            .find(|a| contains(&a.bounds, x, y))?
            .row;
        for hit in self
            .text_hits
            .iter()
            .filter(|h| h.text.key.0 == row && contains(&h.bounds, x, y))
        {
            if x < hit.x {
                break;
            }
            let mut trailing = BOOL::default();
            let mut inside = BOOL::default();
            let mut metric = DWRITE_HIT_TEST_METRICS::default();
            // DirectWrite marks inline formulas as objects. Keep their run
            // position so the exact math token can be recovered.
            if unsafe {
                hit.text.layout.HitTestPoint(
                    x - hit.x,
                    y - hit.body_y,
                    &mut trailing,
                    &mut inside,
                    &mut metric,
                )
            }
            .is_ok()
                && inside.as_bool()
            {
                return Some(SourceHit::Text(Position {
                    row,
                    column: hit.text.key.1,
                    unit: metric.textPosition,
                }));
            }
        }
        Some(SourceHit::Block(row))
    }
    pub fn contains_picture(&self, hit: &PictureHit) -> bool {
        self.pictures
            .iter()
            .any(|p| p.bounds == hit.bounds && p.graphic == hit.graphic)
    }
    pub fn heading_bounds(&self, row: usize) -> Option<D2D_RECT_F> {
        let hit = self.text_hits.iter().find(|h| h.text.key.0 == row)?;
        let mut r = hit.bounds;
        r.right = (r.left + hit.text.width).min(r.right);
        Some(r)
    }
    pub fn has_search(&self) -> bool {
        !self.matches.hits.is_empty()
    }
    pub fn reveal_code(&self, row: usize, bounds: D2D_RECT_F, offset: f32) -> Option<f32> {
        let rail = self.code_rails.iter().find(|r| r.row == row)?;
        if bounds.left >= rail.bounds.left && bounds.right <= rail.bounds.right {
            return None;
        }
        Some((offset + bounds.left - rail.bounds.left - 12.0).clamp(0.0, rail.maximum))
    }
    pub fn code_rail_at(&self, x: f32, y: f32) -> Option<CodeRail> {
        self.code_rails
            .iter()
            .copied()
            .find(|rail| contains(&rail.bounds, x, y))
    }

    pub fn code_control_at(&self, x: f32, y: f32) -> Option<CodeControl> {
        if let Some(rail) = self.code_rail_at(x, y) {
            Some(CodeControl::Scroll(rail.row))
        } else {
            self.hits.iter().find_map(|hit| {
                if let Interaction::CopyCode(row) = hit.target
                    && contains(&hit.bounds, x, y)
                {
                    Some(CodeControl::Copy(row))
                } else {
                    None
                }
            })
        }
    }

    pub fn picture_at(&self, x: f32, y: f32) -> Option<&PictureHit> {
        self.pictures.iter().find(|hit| {
            let b = hit.bounds;
            x >= b.left && x < b.right && y >= b.top && y < b.bottom
        })
    }

    pub fn interaction_at(&self, x: f32, y: f32) -> Option<Interaction> {
        let inside = |bounds: &D2D_RECT_F| contains(bounds, x, y);
        if let Some(hit) = self.hits.iter().find(|hit| inside(&hit.bounds)) {
            return Some(hit.target.clone());
        }
        if let Some(hit) = self.picture_at(x, y) {
            return Some(match &hit.link {
                Some(link) => Interaction::Link(link.clone()),
                None => Interaction::Picture(hit.clone()),
            });
        }
        self.text_hits.iter().find_map(|hit| {
            if !inside(&hit.bounds) {
                return None;
            }
            let mut trailing = BOOL::default();
            let mut inside = BOOL::default();
            let mut metrics = DWRITE_HIT_TEST_METRICS::default();
            unsafe {
                hit.text
                    .layout
                    .HitTestPoint(
                        x - hit.x,
                        y - hit.body_y,
                        &mut trailing,
                        &mut inside,
                        &mut metrics,
                    )
                    .ok()?;
            }
            inside.as_bool().then_some(())?;
            let position = metrics.textPosition;
            let index = hit
                .text
                .links
                .partition_point(|link| link.0.end <= position);
            let (range, destination) = hit.text.links.get(index)?;
            range
                .contains(&position)
                .then(|| Interaction::Link(destination.clone()))
        })
    }

    pub fn text_position(&self, x: f32, y: f32) -> Option<Position> {
        let distance = |hit: &TextHit| {
            let dx = (hit.bounds.left - x).max(x - hit.bounds.right).max(0.0);
            let dy = (hit.bounds.top - y).max(y - hit.bounds.bottom).max(0.0);
            (dx * dx + dy * dy).sqrt()
        };
        let hit = self
            .text_hits
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
        let mut trailing = BOOL::default();
        let mut inside = BOOL::default();
        let mut metric = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            hit.text
                .layout
                .HitTestPoint(
                    x - hit.x,
                    y - hit.body_y,
                    &mut trailing,
                    &mut inside,
                    &mut metric,
                )
                .ok()?;
        }
        let unit = if x < hit.x
            && hit
                .text
                .marker
                .as_ref()
                .is_some_and(|m| (m.top..m.top + m.height).contains(&(y - hit.body_y)))
        {
            0
        } else {
            metric.textPosition + if trailing.as_bool() { metric.length } else { 0 }
        };
        Some(Position {
            row: hit.text.key.0,
            column: hit.text.key.1,
            unit: unit.min(hit.text.units),
        })
    }

    pub fn keyboard_count(&self) -> usize {
        self.keyboard.len()
    }

    pub fn keyboard_target(&self, index: usize) -> Option<Interaction> {
        self.keyboard.get(index).map(|hit| hit.target.clone())
    }

    fn keyboard_targets(&mut self, viewport_height: f32) {
        self.keyboard.extend(
            self.hits
                .iter()
                .filter(|hit| hit.bounds.bottom > 0.0 && hit.bounds.top < viewport_height)
                .map(|hit| Hit {
                    bounds: hit.bounds,
                    target: hit.target.clone(),
                }),
        );
        self.keyboard.extend(
            self.pictures
                .iter()
                .filter(|hit| {
                    hit.link.is_none()
                        && hit.bounds.bottom > 0.0
                        && hit.bounds.top < viewport_height
                })
                .map(|hit| Hit {
                    bounds: hit.bounds,
                    target: Interaction::Picture(hit.clone()),
                }),
        );
        for hit in &self.text_hits {
            for (range, destination) in &hit.text.links {
                let (mut x, mut y) = (0.0, 0.0);
                let mut metric = DWRITE_HIT_TEST_METRICS::default();
                if unsafe {
                    hit.text.layout.HitTestTextPosition(
                        range.start,
                        false,
                        &mut x,
                        &mut y,
                        &mut metric,
                    )
                }
                .is_ok()
                    && hit.body_y + metric.top < viewport_height
                    && hit.body_y + metric.top + metric.height > 0.0
                {
                    let bounds = D2D_RECT_F {
                        left: hit.x + metric.left,
                        top: hit.body_y + metric.top,
                        right: (hit.x + metric.left + metric.width.max(10.0)).min(hit.bounds.right),
                        bottom: hit.body_y + metric.top + metric.height,
                    };
                    self.keyboard.push(Hit {
                        bounds,
                        target: Interaction::Link(destination.clone()),
                    });
                }
            }
        }
        self.keyboard.sort_by(|left, right| {
            left.bounds
                .top
                .total_cmp(&right.bounds.top)
                .then_with(|| left.bounds.left.total_cmp(&right.bounds.left))
        });
    }
}

struct Marker {
    layout: IDWriteTextLayout,
    units: u32,
    gutter: f32,
    width: f32,
    height: f32,
    top: f32,
    label_y: f32,
    gap: f32,
}

struct MeasuredText {
    layout: IDWriteTextLayout,
    key: TextKey,
    units: u32,
    height: f32,
    width: f32,
    links: Vec<(Range<u32>, String)>,
    code_backgrounds: Vec<D2D_RECT_F>,
    marker: Option<Marker>,
    graphics: Vec<InlineGraphic>,
}

struct InlineGraphic {
    bounds: D2D_RECT_F,
    bitmap: Option<PreviewBitmap>,
    pending: bool,
    picture: Option<(Graphic, Option<String>)>,
}

#[derive(Clone)]
struct PreviewBitmap {
    bitmap: ID2D1Bitmap,
    theme_ink: bool,
}

/// DirectWrite reserves the inline space. Direct2D draws the bitmap with the
/// same hit-test metrics after the text pass.
#[windows_core::implement(IDWriteInlineObject)]
struct InlineBox {
    width: f32,
    height: f32,
}

impl IDWriteInlineObject_Impl for InlineBox_Impl {
    fn Draw(
        &self,
        _: *const std::ffi::c_void,
        _: windows_core::Ref<IDWriteTextRenderer>,
        _: f32,
        _: f32,
        _: BOOL,
        _: BOOL,
        _: windows_core::Ref<windows_core::IUnknown>,
    ) -> Result<()> {
        Ok(())
    }

    fn GetMetrics(&self) -> Result<DWRITE_INLINE_OBJECT_METRICS> {
        Ok(DWRITE_INLINE_OBJECT_METRICS {
            width: self.width,
            height: self.height,
            baseline: self.height * 0.8,
            supportsSideways: false.into(),
        })
    }

    fn GetOverhangMetrics(&self) -> Result<DWRITE_OVERHANG_METRICS> {
        Ok(DWRITE_OVERHANG_METRICS::default())
    }

    fn GetBreakConditions(
        &self,
        before: *mut DWRITE_BREAK_CONDITION,
        after: *mut DWRITE_BREAK_CONDITION,
    ) -> Result<()> {
        unsafe {
            *before = DWRITE_BREAK_CONDITION_NEUTRAL;
            *after = DWRITE_BREAK_CONDITION_NEUTRAL;
        }
        Ok(())
    }
}

type TextKey = (usize, usize);

struct TextSpec<'a> {
    text: &'a str,
    rich: Option<&'a RichText>,
    format: &'a IDWriteTextFormat,
    width: f32,
    alignment: Option<RowAlignment>,
    code: Option<&'a [Highlight]>,
}

impl<'a> TextSpec<'a> {
    fn plain(text: &'a str, format: &'a IDWriteTextFormat, width: f32) -> Self {
        Self {
            text,
            rich: None,
            format,
            width,
            alignment: None,
            code: None,
        }
    }

    fn rich(text: &'a RichText, format: &'a IDWriteTextFormat, width: f32) -> Self {
        Self {
            rich: Some(text),
            ..Self::plain(&text.text, format, width)
        }
    }
}

/// Text and column widths must travel together. The same cell at a different
/// pane width can have different wraps, inline object bounds and hit positions.
#[derive(Default)]
struct WidthLayouts {
    width: u32,
    tables: table::Columns,
    entries: HashMap<TextKey, (Rc<MeasuredText>, usize)>,
    order: VecDeque<TextKey>,
    bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TextContext {
    revision: Option<u64>,
    image_revision: u64,
    dpi_bits: u32,
    number_style: u8,
}

#[derive(Default)]
struct TextCache {
    context: Option<TextContext>,
    current: WidthLayouts,
    previous: WidthLayouts,
}

impl TextCache {
    const MAX_ENTRIES: usize = 192;
    const MAX_TEXT_BYTES: usize = 192 * 1024;

    fn prepare(&mut self, width: u32, context: TextContext) {
        if self.context != Some(context) {
            *self = Self {
                context: Some(context),
                current: WidthLayouts {
                    width,
                    ..Default::default()
                },
                ..Self::default()
            };
        } else if self.current.width != width {
            // Toggling the sidebar used to rebuild every DirectWrite layout,
            // even on returning to the exact same width. Keep just the last
            // width so a continuous resize cannot accumulate old viewports.
            std::mem::swap(&mut self.current, &mut self.previous);
            if self.current.width != width {
                self.current = WidthLayouts {
                    width,
                    ..Default::default()
                };
            }
            if !self.previous.tables.fits_inactive_budget() {
                self.previous = WidthLayouts::default();
            }
        }
    }

    fn insert(&mut self, key: TextKey, value: Rc<MeasuredText>, bytes: usize) {
        if bytes > Self::MAX_TEXT_BYTES {
            return;
        }
        let active = &mut self.current;
        // Both widths share the original budget. Under pressure discard the
        // inactive width first, preserving the full FIFO for the visible pane.
        if self.previous.width != 0
            && (active.entries.len() + self.previous.entries.len() >= Self::MAX_ENTRIES
                || active.bytes + self.previous.bytes + bytes > Self::MAX_TEXT_BYTES)
        {
            self.previous = WidthLayouts::default();
        }
        while active.entries.len() >= Self::MAX_ENTRIES
            || active.bytes + bytes > Self::MAX_TEXT_BYTES
        {
            let old = active.order.pop_front().expect("oldest layout");
            active.bytes -= active.entries.remove(&old).expect("queued cache entry").1;
        }
        active.entries.insert(key, (value, bytes));
        active.order.push_back(key);
        active.bytes += bytes;
    }
}

impl Preview {
    pub fn new(font: &Font, code_font: &Font) -> Result<Self> {
        unsafe {
            let graphics = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let text_factory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let typography = Typography::new(&text_factory, font, code_font)?;
            Ok(Self {
                graphics,
                text_factory,
                typography,
                surface: None,
                layouts: RefCell::new(TextCache::default()),
                picture_slots: RefCell::default(),
            })
        }
    }

    pub fn set_font(&mut self, font: &Font, code_font: &Font) -> Result<()> {
        self.typography = Typography::new(&self.text_factory, font, code_font)?;
        *self.layouts.get_mut() = TextCache::default();
        Ok(())
    }
}

impl Typography {
    fn strong(
        &self,
        layout: &IDWriteTextLayout,
        text: &[u16],
        range: DWRITE_TEXT_RANGE,
    ) -> Result<()> {
        unsafe {
            layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range)?;
        }
        // The legacy default stack uses Segoe for Latin and YaHei for Chinese.
        // Apply this only to ASCII spans, keeping UTF-16 surrogate pairs intact.
        if let Some(face) = self.latin_bold {
            let start = range.startPosition as usize;
            let units = &text[start..start + range.length as usize];
            let mut cursor = range.startPosition;
            for span in units.chunk_by(|a, b| (*a < 128) == (*b < 128)) {
                let length = span.len() as u32;
                if span[0] < 128 {
                    unsafe {
                        layout.SetFontFamilyName(
                            face,
                            DWRITE_TEXT_RANGE {
                                startPosition: cursor,
                                length,
                            },
                        )?;
                    }
                }
                cursor += length;
            }
        }
        Ok(())
    }

    fn inline_font(&self, layout: &IDWriteTextLayout, range: DWRITE_TEXT_RANGE) -> Result<()> {
        unsafe {
            if let Some(collection) = &self.code_collection {
                layout.SetFontCollection(collection, range)?;
            }
            layout.SetFontFamilyName(windows::core::PCWSTR(self.code_family.as_ptr()), range)?;
            layout.SetFontSize(self.code.GetFontSize(), range)
        }
    }

    fn new(text_factory: &IDWriteFactory, font: &Font, code_font: &Font) -> Result<Self> {
        let bundled = crate::fonts::bundled(&font.family);
        let family = crate::wide(std::ffi::OsStr::new(
            bundled.map_or(font.family.as_str(), |font| font.family),
        ));
        let scale = font.dips() / 16.0;
        unsafe {
            let custom = bundled
                .map(|font| font.collection(text_factory))
                .transpose()?;
            // Inline code must switch collections even when only the body uses a bundled face.
            let local = crate::fonts::bundled(&code_font.family);
            let mut code_collection = local.and_then(|face| face.collection(text_factory).ok());
            let code_name = match local {
                Some(face) if code_collection.is_some() => face.family,
                Some(_) => "Consolas",
                None => code_font.family.as_str(),
            };
            let code_family = crate::wide(std::ffi::OsStr::new(code_name));
            if custom.is_some() && code_collection.is_none() {
                text_factory.GetSystemFontCollection(&mut code_collection, false)?;
            }
            let latin_bold = if font.family == "Microsoft YaHei UI" {
                let mut system = None;
                text_factory.GetSystemFontCollection(&mut system, false)?;
                let mut found = BOOL(0);
                let mut index = 0;
                let variable = w!("Segoe UI Variable Text");
                if let Some(collection) = system {
                    collection.FindFamilyName(variable, &mut index, &mut found)?;
                }
                Some(if found.as_bool() {
                    variable
                } else {
                    w!("Segoe UI")
                })
            } else {
                None
            };
            let format = |size, bold, code| {
                text_factory.CreateTextFormat(
                    if code {
                        windows::core::PCWSTR(code_family.as_ptr())
                    } else {
                        windows::core::PCWSTR(family.as_ptr())
                    },
                    if code {
                        code_collection.as_ref()
                    } else {
                        custom.as_ref()
                    },
                    if bold {
                        DWRITE_FONT_WEIGHT_SEMI_BOLD
                    } else {
                        DWRITE_FONT_WEIGHT_NORMAL
                    },
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    if code { size } else { size * scale },
                    w!("zh-CN"),
                )
            };
            let body = format(16.0, false, false)?;
            let bold = format(16.0, true, false)?;
            let code = format(code_font.dips(), false, true)?;
            let headings = [
                format(34.0, true, false)?,
                format(26.0, true, false)?,
                format(21.0, true, false)?,
                format(18.0, true, false)?,
                format(16.0, true, false)?,
                format(15.0, true, false)?,
            ];
            let caption = text_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                w!("zh-CN"),
            )?;
            caption.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let ellipsis = text_factory.CreateEllipsisTrimmingSign(&caption)?;
            caption.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                },
                &ellipsis,
            )?;
            let controls = if font.family == "Microsoft YaHei UI" && font.points == 12 {
                body.clone()
            } else {
                text_factory.CreateTextFormat(
                    w!("Microsoft YaHei UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    16.0,
                    w!("zh-CN"),
                )?
            };
            let label = |text: &str, width| {
                let text: Vec<_> = text.encode_utf16().collect();
                text_factory.CreateTextLayout(&text, &controls, width, 32.0)
            };
            let fold_markers = [label("▾", 20.0)?, label("▸", 20.0)?];
            let asset_labels = [
                label("公式加载中…", 152.0)?,
                label("图片加载中…", 152.0)?,
                label("图表加载中…", 152.0)?,
                label("公式无法显示", 152.0)?,
                label("图片无法显示", 152.0)?,
                label("图表无法显示", 152.0)?,
            ];
            Ok(Self {
                latin_bold,
                code_collection,
                code_family,
                body,
                bold,
                code,
                headings,
                caption,
                fold_markers,
                asset_labels,
            })
        }
    }
}

impl Preview {
    fn reset_surface(&mut self) {
        self.surface = None;
        *self.layouts.get_mut() = TextCache::default();
    }

    pub fn trim_inactive_layouts(&mut self) {
        self.layouts.get_mut().previous = WidthLayouts::default();
    }

    pub fn drop_images(&mut self) {
        // Inline layouts retain bitmap references even when the preview is
        // hidden and no subsequent draw is scheduled to check image_revision.
        *self.layouts.get_mut() = TextCache::default();
        self.picture_slots.get_mut().clear();
        if let Some(surface) = self.surface.as_mut() {
            surface.bitmaps.get_mut().clear();
        }
    }

    pub fn draw(
        &mut self,
        window: HWND,
        size: D2D_SIZE_U,
        dpi: f32,
        scene: Scene<'_>,
    ) -> Result<Frame> {
        if size.width == 0 || size.height == 0 {
            return Ok(Frame::default());
        }
        unsafe {
            let palette = appearance::current();
            if let Some(surface) = self.surface.as_mut() {
                surface.recolor(palette);
                if surface.dpi != dpi {
                    surface.target.SetDpi(dpi, dpi);
                    surface.dpi = dpi;
                }
                if surface.size.width != size.width || surface.size.height != size.height {
                    if surface.target.Resize(&size).is_ok() {
                        surface.size = size;
                    } else {
                        self.reset_surface();
                    }
                }
            }
            self.layouts.get_mut().prepare(
                size.width,
                TextContext {
                    revision: scene.revision,
                    image_revision: scene.image_revision,
                    dpi_bits: dpi.to_bits(),
                    number_style: scene.number_style,
                },
            );
            if self.surface.is_none() {
                let properties = D2D1_RENDER_TARGET_PROPERTIES {
                    dpiX: dpi,
                    dpiY: dpi,
                    ..Default::default()
                };
                let window_properties = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: window,
                    pixelSize: size,
                    ..Default::default()
                };
                let target = self
                    .graphics
                    .CreateHwndRenderTarget(&properties, &window_properties)?;
                // Match the neutral text edges of the transparent WebView preview.
                target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                if let Ok(factory) = self.text_factory.cast::<IDWriteFactory2>()
                    && let Ok(params) = factory.CreateCustomRenderingParams(
                        1.0,
                        0.0,
                        0.0,
                        0.0,
                        DWRITE_PIXEL_GEOMETRY_FLAT,
                        DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                        DWRITE_GRID_FIT_MODE_DISABLED,
                    )
                {
                    target.SetTextRenderingParams(&params);
                }
                let ink = target.CreateSolidColorBrush(&palette.ink.d2d(1.0), None)?;
                let border = target.CreateSolidColorBrush(&palette.border.d2d(1.0), None)?;
                let muted = target.CreateSolidColorBrush(&palette.muted.d2d(1.0), None)?;
                let accent =
                    target.CreateSolidColorBrush(&preview_accent(palette).d2d(1.0), None)?;
                let soft_panel =
                    target.CreateSolidColorBrush(&soft_panel_color(palette).d2d(1.0), None)?;
                let link = target.CreateSolidColorBrush(&palette.link.d2d(1.0), None)?;
                let code_background = target.CreateSolidColorBrush(&palette.code.d2d(1.0), None)?;
                let selection = target.CreateSolidColorBrush(&palette.selection.d2d(0.62), None)?;
                let code_control = target.CreateSolidColorBrush(&palette.muted.d2d(1.0), None)?;
                self.surface = Some(Surface {
                    size,
                    dpi,
                    palette,
                    ink,
                    border,
                    muted,
                    accent,
                    soft_panel,
                    link,
                    marker_ink: target.CreateSolidColorBrush(&palette.accent.d2d(1.0), None)?,
                    page_margin: target
                        .CreateSolidColorBrush(&page_margin(palette).d2d(1.0), None)?,
                    marker_fill: target.CreateSolidColorBrush(
                        &palette.preview.mix(palette.accent, 12).d2d(1.0),
                        None,
                    )?,
                    target,
                    code_background,
                    selection,
                    code_control,
                    bitmaps: RefCell::new(HashMap::new()),
                    backdrop: RefCell::new(None),
                    code_colors: RefCell::new(HashMap::new()),
                });
            }
            let surface = self.surface.as_ref().expect("surface initialized");
            surface.target.BeginDraw();
            surface.target.Clear(Some(&palette.preview.d2d(1.0)));
            let backdrop = surface.draw_backdrop(scene.background);
            surface
                .bitmaps
                .borrow_mut()
                .retain(|key, _| scene.images.contains_key(key));
            let content = self
                .draw_blocks(surface, size, dpi, scene)
                .map(|mut frame| {
                    frame.background_drawn = backdrop == Ok(true);
                    frame.background_error = backdrop.err();
                    frame
                });
            let end = surface.target.EndDraw(None, None);
            if end.is_err() {
                self.reset_surface();
            }
            end.and(content)
        }
    }

    fn draw_blocks(
        &self,
        surface: &Surface,
        size: D2D_SIZE_U,
        dpi: f32,
        scene: Scene<'_>,
    ) -> Result<Frame> {
        let width = size.width as f32 * 96.0 / dpi;
        let height = size.height as f32 * 96.0 / dpi;
        // Reserve space for the heading toggle without squeezing narrow tables.
        let margin = (width * 0.075).clamp(34.0, 50.0);
        let mut flow = ViewportFlow::new(width, height)
            .with_margins(margin, CONTENT_TOP)
            .with_width_limit(CONTENT_WIDTH)
            .with_offset(scene.offset);
        let mut frame = Frame {
            number_style: scene.number_style,
            matches: scene.matches,
            selection: scene.selection,
            ..Frame::default()
        };
        let start = scene.visible_rows.partition_point(|row| *row < scene.start);
        let typography = &self.typography;
        // The logical first row starts below a top inset. The previous
        // graphic can still extend into that inset after its anchor changes.
        let begin = if start > 0
            && scene.offset < CONTENT_TOP
            && matches!(
                scene.layout.blocks()[scene.visible_rows[start - 1]].content,
                BlockContent::Graphic {
                    graphic: Graphic::Image(_) | Graphic::Mermaid(_),
                    ..
                }
            ) {
            start - 1
        } else {
            start
        };
        for (rank, &row) in scene.visible_rows.iter().enumerate().skip(begin) {
            let block = &scene.layout.blocks()[row];
            let next = scene
                .visible_rows
                .get(rank + 1)
                .map(|&next| &scene.layout.blocks()[next]);
            let gap = match (&block.content, next) {
                (BlockContent::TableRow { .. }, Some(next))
                    if matches!(next.content, BlockContent::TableRow { header: false, .. })
                        && block.indent == next.indent =>
                {
                    0.0
                }
                (_, Some(next)) if matches!(next.style, BlockStyle::Heading(1 | 2)) => 32.0,
                (_, Some(next)) if matches!(next.style, BlockStyle::Heading(_)) => 24.0,
                (BlockContent::Task { .. }, Some(next))
                    if matches!(next.content, BlockContent::Task { .. }) =>
                {
                    7.0
                }
                (_, _) if matches!(block.style, BlockStyle::Heading(1 | 2)) => 18.0,
                (_, _) if matches!(block.style, BlockStyle::Heading(_)) => 15.0,
                _ => 14.0,
            };
            let Some((x, y, width)) = flow.position(block.indent) else {
                break;
            };
            let format = match block.style {
                BlockStyle::Heading(level) => {
                    &typography.headings[usize::from(level.clamp(1, 6) - 1)]
                }
                BlockStyle::Code => &typography.code,
                BlockStyle::Body | BlockStyle::Quote => &typography.body,
            };
            if let BlockContent::Graphic { graphic, .. } = &block.content {
                let asset = scene.images.get(graphic);
                let pixels = asset.and_then(Option::as_ref);
                let formula = matches!(graphic, Graphic::Math { .. });
                let margin = if formula { 14.0 } else { 0.0 };
                let (slot_width, slot_height) = self.graphic_slot(graphic, pixels, width, false);
                let extent = slot_height + 2.0 * margin + gap;
                if rank < start {
                    // Reverse scrolling must use the same slot even when this
                    // tail is the first part of the graphic ever measured.
                    frame.row_extents.push((row, extent));
                }
                let y = if rank < start { y - extent } else { y };
                if y + slot_height + margin <= 0.0 && rank < start {
                    continue;
                }
                let left = if formula {
                    x + (width - slot_width) / 2.0
                } else {
                    x
                };
                let slot = D2D_RECT_F {
                    left,
                    top: y + margin,
                    right: left + slot_width,
                    bottom: y + margin + slot_height,
                };
                frame
                    .source_regions
                    .push(SourceRegion { row, bounds: slot });
                if let Some(pixels) = pixels {
                    let bounds =
                        fit_graphic(slot, (pixels.natural_width, pixels.natural_height), formula);
                    surface.draw_bitmap(&surface.bitmap(graphic, pixels)?, &bounds);
                    if crate::images::viewable(graphic) {
                        frame.pictures.push(PictureHit {
                            bounds,
                            graphic: graphic.clone(),
                            link: None,
                        });
                    }
                    frame.graphics_drawn += 1;
                } else {
                    let pending = asset.is_none();
                    let kind = match graphic {
                        Graphic::Math { .. } => 0,
                        Graphic::Image(_) => 1,
                        Graphic::Mermaid(_) => 2,
                    };
                    surface.asset_placeholder(slot);
                    unsafe {
                        surface
                            .target
                            .PushAxisAlignedClip(&slot, D2D1_ANTIALIAS_MODE_ALIASED);
                        surface.target.DrawTextLayout(
                            Vector2 {
                                X: slot.left + 10.0,
                                Y: slot.top + (slot_height - 20.0) / 2.0,
                            },
                            &typography.asset_labels[kind + if pending { 0 } else { 3 }],
                            &surface.muted,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        surface.target.PopAxisAlignedClip();
                    }
                    frame.assets_pending += usize::from(pending);
                }
                if rank < start {
                    continue;
                }
                flow.advance_with_gap(slot_height + 2.0 * margin, gap);
                frame.row_extents.push((row, flow.cursor() - y));
                frame.count += 1;
                continue;
            }
            if matches!(block.style, BlockStyle::Heading(_))
                && let Some(heading) = scene.layout.heading_on_line(block.source.start_line)
            {
                let folded = scene.folded.contains(&heading.anchor);
                unsafe {
                    surface.target.DrawTextLayout(
                        Vector2 {
                            X: x - 18.0,
                            Y: y + (format.GetFontSize() - 15.0).max(0.0) / 2.0,
                        },
                        &typography.fold_markers[usize::from(folded)],
                        &surface.muted,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
                frame.hits.push(Hit {
                    bounds: D2D_RECT_F {
                        left: x - 22.0,
                        top: y,
                        right: x,
                        bottom: y + 27.0,
                    },
                    target: Interaction::Fold(heading.anchor.clone()),
                });
            }
            match &block.content {
                BlockContent::TableRow {
                    header,
                    cells,
                    align,
                } => {
                    let widths = self.table_columns(scene.layout, row, width, cells.len())?;
                    let mut layouts = Vec::with_capacity(cells.len());
                    let mut row_height: f32 = 32.0;
                    for (index, cell) in cells.iter().enumerate() {
                        let padding = table::padding(width, widths.len()).min(widths[index] * 0.2);
                        let text_width = (widths[index] - 2.0 * padding).max(1.0);
                        let layout = self.measure(
                            (row, index),
                            TextSpec {
                                alignment: align.get(index).copied(),
                                ..TextSpec::rich(
                                    cell,
                                    if *header { &typography.bold } else { format },
                                    text_width,
                                )
                            },
                            &mut frame,
                            scene.images,
                        )?;
                        row_height = row_height.max(layout.height + 16.0);
                        layouts.push((layout, padding, text_width));
                    }
                    let row_bounds = D2D_RECT_F {
                        left: x,
                        top: y,
                        right: x + width,
                        bottom: y + row_height,
                    };
                    surface.table_row(row_bounds, *header, gap != 0.0, &widths);
                    let mut left = x;
                    for ((cell, padding, text_width), span) in layouts.iter().zip(widths.iter()) {
                        surface.draw_text(
                            &mut frame,
                            cell,
                            left + padding,
                            y + (row_height - cell.height) / 2.0,
                            *text_width,
                        );
                        left += span;
                    }
                    flow.advance_with_gap(row_height, gap);
                }
                BlockContent::Rule => {
                    surface.horizontal_line(x, x + width, y + 7.5);
                    flow.advance_with_gap(15.0, gap);
                }
                BlockContent::Task {
                    text,
                    checked,
                    marker,
                } => {
                    let bounds = D2D_RECT_F {
                        left: x + 1.0,
                        top: y + 2.0,
                        right: x + 17.0,
                        bottom: y + 18.0,
                    };
                    let text_width = (width - 24.0).max(1.0);
                    let layout = self.measure(
                        (row, 0),
                        TextSpec::rich(text, format, text_width),
                        &mut frame,
                        scene.images,
                    )?;
                    unsafe {
                        let checkbox = D2D1_ROUNDED_RECT {
                            rect: bounds,
                            radiusX: 3.0,
                            radiusY: 3.0,
                        };
                        surface
                            .target
                            .DrawRoundedRectangle(&checkbox, &surface.muted, 1.0, None);
                        if *checked {
                            surface
                                .target
                                .FillRoundedRectangle(&checkbox, &surface.soft_panel);
                            surface.target.DrawLine(
                                Vector2 {
                                    X: x + 4.0,
                                    Y: y + 10.0,
                                },
                                Vector2 {
                                    X: x + 8.0,
                                    Y: y + 14.0,
                                },
                                &surface.link,
                                1.5,
                                None,
                            );
                            surface.target.DrawLine(
                                Vector2 {
                                    X: x + 8.0,
                                    Y: y + 14.0,
                                },
                                Vector2 {
                                    X: x + 14.0,
                                    Y: y + 6.0,
                                },
                                &surface.link,
                                1.5,
                                None,
                            );
                        }
                    }
                    surface.draw_text(&mut frame, &layout, x + 24.0, y, text_width);
                    frame.hits.push(Hit {
                        bounds,
                        target: Interaction::Task {
                            bounds,
                            marker: marker.clone(),
                            checked: *checked,
                        },
                    });
                    flow.advance_with_gap(layout.height.max(18.0), gap);
                }
                BlockContent::Code {
                    text,
                    language,
                    highlights,
                } => {
                    let padding = (width / 8.0).min(12.0);
                    let content_width = (width - 2.0 * padding).max(1.0);
                    let measured = self.measure(
                        (row, 0),
                        TextSpec {
                            code: Some(highlights),
                            ..TextSpec::plain(text, format, content_width)
                        },
                        &mut frame,
                        scene.images,
                    )?;
                    let text_top = y + 41.0;
                    let text_bottom = text_top + measured.height.max(18.0);
                    let maximum = (measured.width - content_width).max(0.0);
                    let scrollable = maximum > 0.5 && content_width >= 24.0;
                    let height = text_bottom - y + padding + if scrollable { 12.0 } else { 0.0 };
                    let panel = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x,
                            top: y,
                            right: x + width,
                            bottom: y + height,
                        },
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    let content_right = x + width - padding;
                    let copy_width = content_width.min(30.0);
                    let bounds = D2D_RECT_F {
                        left: content_right - copy_width,
                        top: y + 7.0,
                        right: content_right,
                        bottom: y + 33.0,
                    };
                    unsafe {
                        surface
                            .target
                            .FillRoundedRectangle(&panel, &surface.code_background);
                        surface
                            .target
                            .DrawRoundedRectangle(&panel, &surface.border, 1.0, None);
                    }
                    surface.draw_code_copy(
                        bounds,
                        scene.code_hover.strength(CodeControl::Copy(row)),
                        scene.code_copied.contains_key(&row),
                    );
                    surface.horizontal_line(x + padding, content_right, y + 37.5);
                    frame.hits.push(Hit {
                        bounds,
                        target: Interaction::CopyCode(row),
                    });
                    let offset = scene
                        .code_offsets
                        .get(&row)
                        .copied()
                        .unwrap_or_default()
                        .min(maximum);
                    let caption_right = bounds.left - 8.0;
                    let caption_width = caption_right - (x + padding);
                    if caption_width >= 40.0
                        && let Some(language) =
                            language.as_deref().filter(|label| !label.is_empty())
                    {
                        let language = match language.char_indices().nth(96) {
                            Some((end, _)) => Cow::Owned(format!("{}…", &language[..end])),
                            None => Cow::Borrowed(language),
                        };
                        let label = self.measure(
                            (row, 1),
                            TextSpec::plain(&language, &typography.caption, caption_width),
                            &mut frame,
                            scene.images,
                        )?;
                        unsafe {
                            let caption_clip = D2D_RECT_F {
                                left: x + padding,
                                top: y + 8.0,
                                right: caption_right,
                                bottom: y + 32.0,
                            };
                            surface
                                .target
                                .PushAxisAlignedClip(&caption_clip, D2D1_ANTIALIAS_MODE_ALIASED);
                            surface.target.DrawTextLayout(
                                Vector2 {
                                    X: x + padding,
                                    Y: y + 12.0,
                                },
                                &label.layout,
                                &surface.ink,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                            surface.target.PopAxisAlignedClip();
                        }
                    }
                    if scrollable {
                        let rail = CodeRail::new(
                            row,
                            D2D_RECT_F {
                                left: x + padding,
                                right: content_right,
                                top: text_bottom + 4.0,
                                bottom: text_bottom + 16.0,
                            },
                            maximum,
                            offset,
                        );
                        surface.draw_code_rail(
                            rail,
                            if scene.code_drag_row == Some(row) {
                                1.0
                            } else {
                                scene.code_hover.strength(CodeControl::Scroll(row))
                            },
                        );
                        frame.code_rails.push(rail);
                    }
                    let clip = D2D_RECT_F {
                        left: x + padding,
                        right: content_right,
                        top: text_top,
                        bottom: text_bottom,
                    };
                    unsafe {
                        surface
                            .target
                            .PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
                    }
                    surface.draw_text(
                        &mut frame,
                        &measured,
                        clip.left - offset,
                        text_top,
                        content_width + offset,
                    );
                    if let Some(hit) = frame.text_hits.last_mut()
                        && hit.text.key == measured.key
                    {
                        hit.bounds = clip;
                    }
                    unsafe {
                        surface.target.PopAxisAlignedClip();
                    }
                    flow.advance_with_gap(height, gap);
                }
                BlockContent::Details { summary, open, .. } => {
                    let collapsed = *open == scene.details.contains(&row);
                    let text_width = (width - 24.0).max(1.0);
                    let measured = self.measure(
                        (row, 0),
                        TextSpec::rich(summary, &typography.bold, text_width),
                        &mut frame,
                        scene.images,
                    )?;
                    let height = measured.height.max(18.0);
                    let bounds = D2D_RECT_F {
                        left: x,
                        top: y,
                        right: x + width,
                        bottom: y + height + 5.0,
                    };
                    unsafe {
                        surface.target.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: bounds,
                                radiusX: 5.0,
                                radiusY: 5.0,
                            },
                            &surface.soft_panel,
                        );
                        surface.target.DrawTextLayout(
                            Vector2 { X: x + 3.0, Y: y },
                            &typography.fold_markers[usize::from(collapsed)],
                            &surface.ink,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                    }
                    surface.draw_text(&mut frame, &measured, x + 24.0, y, text_width);
                    frame.hits.push(Hit {
                        bounds,
                        target: Interaction::Details(row),
                    });
                    flow.advance_with_gap(height + 5.0, gap);
                }
                content => {
                    let quote = block.style == BlockStyle::Quote;
                    let padding = if quote { (width / 8.0).min(12.0) } else { 0.0 };
                    let text_width = (width - 2.0 * padding).max(1.0);
                    let spec = match content {
                        BlockContent::Text(text) => TextSpec::rich(text, format, text_width),
                        _ => TextSpec::plain("图片", format, text_width),
                    };
                    let layout = self.measure((row, 0), spec, &mut frame, scene.images)?;
                    let inset = if quote { 7.0 } else { 0.0 };
                    let height = layout.height.max(18.0) + 2.0 * inset;
                    if quote {
                        surface.draw_quote(x, y, width, height);
                    }
                    surface.draw_text(&mut frame, &layout, x + padding, y + inset, text_width);
                    let divider = matches!(block.style, BlockStyle::Heading(_))
                        && !next.is_some_and(|next| matches!(next.content, BlockContent::Rule));
                    if divider {
                        surface.horizontal_line(x, x + width, y + height + 9.5);
                    }
                    flow.advance_with_gap(height + if divider { 10.0 } else { 0.0 }, gap);
                }
            }
            frame.source_regions.push(SourceRegion {
                row,
                bounds: D2D_RECT_F {
                    left: if matches!(block.style, BlockStyle::Heading(_)) {
                        x - 22.0
                    } else {
                        x
                    },
                    top: y,
                    right: x + width,
                    bottom: flow.cursor() - gap,
                },
            });
            frame.row_extents.push((row, flow.cursor() - y));
            frame.count += 1;
        }
        // The border belongs to the document. A fixed viewport clip would
        // hide the first pixels of partially scrolled images and text.
        if width > 48.0 && height > 48.0 {
            let inset = ((width - CONTENT_WIDTH) * 0.5 - margin).max(0.0) + PAGE_EDGE;
            let top = if start == 0 {
                (PAGE_EDGE - scene.offset).max(-14.0)
            } else {
                -14.0
            };
            let bottom = if start + frame.count == scene.visible_rows.len() {
                (height.max(flow.cursor() + END_SPACE)) - PAGE_EDGE
            } else {
                height + 14.0
            };
            let page = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: inset,
                    top,
                    right: width - inset,
                    bottom,
                },
                radiusX: 12.0,
                radiusY: 12.0,
            };
            unsafe {
                // Follow the document edge, not the viewport. Painting a fixed
                // top/bottom band would cover partially scrolled text and images.
                if !surface.palette.high_contrast()
                    && scene.background.is_none_or(|(_, _, opacity)| opacity == 0)
                {
                    surface.paint_page_margin(page, width, height);
                }
                surface
                    .target
                    .DrawRoundedRectangle(&page, &surface.border, 1.0, None);
            }
        }
        frame.content_fits = start == 0
            && scene.offset == 0.0
            && frame.count == scene.visible_rows.len()
            && flow.cursor() + END_SPACE <= height;
        frame.keyboard_targets(height);
        if let Some(hit) = scene
            .keyboard_index
            .and_then(|index| frame.keyboard.get(index))
        {
            unsafe {
                surface
                    .target
                    .DrawRectangle(&hit.bounds, &surface.link, 2.0, None);
            }
        }
        Ok(frame)
    }

    fn graphic_slot(
        &self,
        graphic: &Graphic,
        pixels: Option<&Pixels>,
        width: f32,
        inline: bool,
    ) -> (f32, f32) {
        let math = matches!(graphic, Graphic::Math { .. });
        let natural = pixels.map(|pixels| (pixels.natural_width, pixels.natural_height));
        let size = if math {
            natural.unwrap_or(if inline { (42.0, 13.0) } else { (158.0, 40.0) })
        } else {
            // Once a picture occupies a visible slot, use that footprint for
            // the rest of the document visit, including during cache eviction.
            let mut slots = self.picture_slots.borrow_mut();
            *slots.entry((graphic.clone(), inline)).or_insert_with(|| {
                natural.unwrap_or(if inline { (72.0, 40.0) } else { (340.0, 204.0) })
            })
        };
        let maximum = if inline {
            if math { 96.0 } else { 64.0 }
        } else {
            f32::INFINITY
        };
        let scale = (width / size.0).min(maximum / size.1).min(1.0);
        ((size.0 * scale).max(1.0), (size.1 * scale).max(1.0))
    }

    fn measure(
        &self,
        key: TextKey,
        spec: TextSpec<'_>,
        frame: &mut Frame,
        images: &HashMap<Graphic, Option<Pixels>>,
    ) -> Result<Rc<MeasuredText>> {
        let mut cache = self.layouts.borrow_mut();
        if let Some((text, _)) = cache.current.entries.get(&key) {
            frame.layout_hits += 1;
            return Ok(Rc::clone(text));
        }
        // DirectWrite can measure plain text offscreen. Only effects and
        // inline bitmaps need the render target that owns this cache.
        let surface = || {
            self.surface.as_ref().ok_or_else(|| {
                windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)
            })
        };
        let mut text: Vec<_> = spec.text.encode_utf16().collect();
        let digits = spec.rich.map_or(0, |r| r.ordered_digits);
        // Lay out the marker in a separate gutter so continuation lines align
        // with the body. Preserve every UTF-16 index for links and search.
        let mut spec = spec;
        let mut marker = if digits > 0 {
            let style = frame.number_style;
            let badge = style >= 2;
            let em = unsafe { spec.format.GetFontSize() };
            let size = if badge { em * 0.85 } else { em };
            let units = digits + 2;
            let label = &text[..digits as usize + usize::from(!badge)];
            let layout = unsafe {
                let format = self.text_factory.CreateTextFormat(
                    self.typography.latin_bold.unwrap_or(w!("Segoe UI")),
                    None,
                    match style {
                        0 => DWRITE_FONT_WEIGHT_NORMAL,
                        1 => DWRITE_FONT_WEIGHT_BOLD,
                        _ => DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    },
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("zh-CN"),
                )?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                self.text_factory
                    .CreateTextLayout(label, &format, 2048., 256.)?
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            unsafe {
                layout.GetMetrics(&mut m)?;
            }
            let width = if badge {
                (m.width + size * 0.7).max(size * 1.9)
            } else {
                m.width
            };
            let height = if badge { size * 1.9 } else { m.height };
            let gap = if badge { em * 0.65 } else { em * 0.45 };
            let gutter = (width + gap).max(em * if badge { 3.0 } else { 2.5 });
            if gutter + em < spec.width {
                spec.width -= gutter;
                text[..units as usize].fill(0x200b);
                unsafe {
                    layout.SetMaxWidth(width)?;
                    layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                }
                Some(Marker {
                    layout,
                    units,
                    gutter,
                    width,
                    height,
                    top: 0.,
                    label_y: 0.,
                    gap,
                })
            } else {
                None
            }
        } else {
            None
        };
        let layout = unsafe {
            self.text_factory
                .CreateTextLayout(&text, spec.format, spec.width, 65_536.0)?
        };
        match spec.alignment {
            Some(RowAlignment::Right) => unsafe {
                layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?
            },
            Some(RowAlignment::Center) => unsafe {
                layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?
            },
            _ => (),
        }
        let mut links = Vec::new();
        let mut code_ranges = Vec::new();
        let mut placements = Vec::new();
        let mut bytes = text.len() * size_of::<u16>();
        if let Some(highlights) = spec.code {
            unsafe {
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            }
            let mut offsets = Utf16Offsets::new(spec.text);
            for run in highlights {
                let color = surface()?.code_color(run.rgb)?;
                unsafe {
                    layout.SetDrawingEffect(&color, offsets.range(&run.display))?;
                }
                bytes += size_of::<DWRITE_TEXT_RANGE>();
            }
        }
        if let Some(rich) = spec.rich {
            let mut offsets = Utf16Offsets::new(spec.text);
            for run in &rich.runs {
                if run.style == Default::default() {
                    continue;
                }
                let range = offsets.range(&run.display);
                unsafe {
                    if run.style.strong {
                        self.typography.strong(&layout, &text, range)?;
                    }
                    if run.style.emphasis {
                        layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range)?;
                    }
                    if run.style.strikethrough {
                        layout.SetStrikethrough(true, range)?;
                    }
                    if run.style.monospace {
                        self.typography.inline_font(&layout, range)?;
                        code_ranges.push(range);
                    }
                }
                bytes += size_of::<DWRITE_TEXT_RANGE>();
            }
            let mut offsets = Utf16Offsets::new(spec.text);
            for link in &rich.links {
                if link.destination.is_empty() {
                    continue;
                }
                let range = offsets.range(&link.display);
                unsafe {
                    layout.SetUnderline(true, range)?;
                    layout.SetDrawingEffect(&surface()?.link, range)?;
                }
                let end = range.startPosition + range.length;
                links.push((range.startPosition..end, link.destination.clone()));
                bytes += link.destination.len() + size_of::<(Range<u32>, String)>();
            }
            let mut offsets = Utf16Offsets::new(spec.text);
            for item in &rich.graphics {
                let range = offsets.range(&item.display);
                let asset = images.get(&item.graphic);
                if matches!(item.graphic, Graphic::Math { .. }) && matches!(asset, Some(None)) {
                    continue;
                }
                let pixels = asset.and_then(Option::as_ref);
                let (width, height) = self.graphic_slot(&item.graphic, pixels, spec.width, true);
                let bitmap = pixels
                    .map(|pixels| surface()?.bitmap(&item.graphic, pixels))
                    .transpose()?;
                let object: IDWriteInlineObject = InlineBox { width, height }.into();
                unsafe {
                    layout.SetInlineObject(&object, range)?;
                }
                placements.push((
                    range.startPosition,
                    width,
                    height,
                    asset.is_none(),
                    bitmap,
                    pixels.map(|pixels| (pixels.natural_width, pixels.natural_height)),
                    (pixels.is_some() && crate::images::viewable(&item.graphic)).then(|| {
                        let link = links
                            .iter()
                            .find(|(link, _)| link.contains(&range.startPosition))
                            .map(|(_, destination)| destination.clone());
                        (item.graphic.clone(), link)
                    }),
                ));
            }
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            layout.GetMetrics(&mut metrics)?;
        }
        // Separate DirectWrite layouts have unrelated ascents. Align plain
        // numbers by baseline and center badges on the first line only, even
        // when the body wraps. Keep offsets relative to the body for hit tests.
        if let Some(m) = &mut marker {
            let mut lines = vec![DWRITE_LINE_METRICS::default(); metrics.lineCount as usize];
            let mut label = [DWRITE_LINE_METRICS::default()];
            unsafe {
                layout.GetLineMetrics(Some(&mut lines), &mut 0)?;
                m.layout.GetLineMetrics(Some(&mut label), &mut 0)?;
            }
            if let Some(first) = lines.first() {
                if frame.number_style >= 2 {
                    let ink = unsafe { m.layout.GetOverhangMetrics()? };
                    let center = first.height * 0.5;
                    m.top = center - m.height * 0.5;
                    let ink_center =
                        (unsafe { m.layout.GetMaxHeight() } + ink.bottom - ink.top) * 0.5;
                    m.label_y = center - ink_center;
                } else {
                    m.top = first.baseline - label[0].baseline;
                    m.label_y = m.top;
                }
            }
        }
        let code_backgrounds = inline_code_bounds(&layout, &code_ranges, spec.width)?;
        bytes += code_backgrounds.len() * size_of::<D2D_RECT_F>();
        let mut graphics = Vec::with_capacity(placements.len());
        for (position, width, height, pending, bitmap, natural, picture) in placements {
            let (mut x, mut y) = (0.0, 0.0);
            let mut metric = DWRITE_HIT_TEST_METRICS::default();
            unsafe {
                layout.HitTestTextPosition(position, false, &mut x, &mut y, &mut metric)?;
            }
            let top = metric.top + (metric.height - height).max(0.0) / 2.0;
            let slot = D2D_RECT_F {
                left: metric.left,
                top,
                right: metric.left + width,
                bottom: top + height,
            };
            graphics.push(InlineGraphic {
                bounds: natural.map_or(slot, |size| fit_graphic(slot, size, false)),
                bitmap,
                pending,
                picture,
            });
        }
        let measured = Rc::new(MeasuredText {
            layout,
            key,
            units: text.len() as u32,
            height: marker.as_ref().map_or(metrics.height, |m| {
                metrics.height.max(m.top + m.height) - m.top.min(0.)
            }),
            width: metrics.widthIncludingTrailingWhitespace,
            links,
            code_backgrounds,
            marker,
            graphics,
        });
        cache.insert(key, Rc::clone(&measured), bytes);
        frame.layouts_built += 1;
        Ok(measured)
    }
}

/// Walk sorted UTF-8 ranges once. DirectWrite indexes code units, including
/// two units for supplementary characters such as emoji.
struct Utf16Offsets<'a> {
    text: &'a str,
    byte: usize,
    unit: u32,
}

impl<'a> Utf16Offsets<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            byte: 0,
            unit: 0,
        }
    }

    fn range(&mut self, bytes: &Range<usize>) -> DWRITE_TEXT_RANGE {
        let start = self.unit + self.text[self.byte..bytes.start].encode_utf16().count() as u32;
        let length = self.text[bytes.clone()].encode_utf16().count() as u32;
        self.byte = bytes.end;
        self.unit = start + length;
        DWRITE_TEXT_RANGE {
            startPosition: start,
            length,
        }
    }
}

fn inline_code_bounds(
    layout: &IDWriteTextLayout,
    ranges: &[DWRITE_TEXT_RANGE],
    width: f32,
) -> Result<Vec<D2D_RECT_F>> {
    let mut bounds = Vec::new();
    let mut metrics = Vec::new();
    for range in ranges {
        let hit_test = |buffer: &mut [DWRITE_HIT_TEST_METRICS], count: &mut u32| unsafe {
            layout.HitTestTextRange(
                range.startPosition,
                range.length,
                0.0,
                0.0,
                Some(buffer),
                count,
            )
        };
        let mut count = 0;
        if let Err(error) = hit_test(&mut metrics, &mut count) {
            if error.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult() {
                return Err(error);
            }
            metrics.resize(count as usize, DWRITE_HIT_TEST_METRICS::default());
            hit_test(&mut metrics, &mut count)?;
        }
        for metric in &metrics[..count as usize] {
            let left = metric.left.max(0.0);
            let right = (metric.left + metric.width).min(width);
            if metric.isText.as_bool() && left < right && metric.height > 2.0 {
                bounds.push(D2D_RECT_F {
                    left,
                    top: metric.top + 1.0,
                    right,
                    bottom: metric.top + metric.height - 1.0,
                });
            }
        }
    }
    Ok(bounds)
}

impl Surface {
    fn asset_placeholder(&self, bounds: D2D_RECT_F) {
        let tile = D2D1_ROUNDED_RECT {
            rect: bounds,
            radiusX: 4.0,
            radiusY: 4.0,
        };
        unsafe {
            self.target.FillRoundedRectangle(&tile, &self.soft_panel);
            self.target
                .DrawRoundedRectangle(&tile, &self.border, 1.0, None);
        }
    }

    fn draw_code_copy(&self, bounds: D2D_RECT_F, hover: f32, copied: bool) {
        let palette = self.palette;
        let weight = (hover * 100.0) as u16;
        let button = D2D1_ROUNDED_RECT {
            rect: bounds,
            radiusX: 6.0,
            radiusY: 6.0,
        };
        let x = (bounds.left + bounds.right) / 2.0;
        let y = (bounds.top + bounds.bottom) / 2.0;
        let brush = &self.code_control;
        unsafe {
            brush.SetColor(&palette.code.mix(palette.selection, weight).d2d(1.0));
            self.target.FillRoundedRectangle(&button, brush);
            brush.SetColor(&palette.border.mix(palette.accent, weight).d2d(1.0));
            self.target.DrawRoundedRectangle(&button, brush, 1.0, None);
            let icon = if copied && !palette.high_contrast() {
                let brightness: u16 = palette.code.0.into_iter().map(u16::from).sum();
                if brightness < 384 {
                    Color::hex(0x71DF91)
                } else {
                    Color::hex(0x16743C)
                }
            } else {
                palette.muted.mix(palette.ink, weight)
            };
            brush.SetColor(&icon.d2d(1.0));
            let line = |ax, ay, bx, by, width| {
                self.target.DrawLine(
                    Vector2 {
                        X: x + ax,
                        Y: y + ay,
                    },
                    Vector2 {
                        X: x + bx,
                        Y: y + by,
                    },
                    brush,
                    width,
                    None,
                );
            };
            if copied {
                line(-6.0, 0.0, -2.0, 4.0, 2.0);
                line(-2.0, 4.0, 6.0, -4.0, 2.0);
            } else {
                line(-6.0, 2.0, -6.0, -7.0, 1.4);
                line(-6.0, -7.0, 2.0, -7.0, 1.4);
                self.target.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x - 3.0,
                            top: y - 4.0,
                            right: x + 6.0,
                            bottom: y + 7.0,
                        },
                        radiusX: 1.8,
                        radiusY: 1.8,
                    },
                    brush,
                    1.4,
                    None,
                );
            }
        }
    }

    fn draw_code_rail(&self, rail: CodeRail, hover: f32) {
        let center = (rail.bounds.top + rail.bounds.bottom) / 2.0;
        let brush = &self.code_control;
        let rounded = |left, right, half| D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left,
                top: center - half,
                right,
                bottom: center + half,
            },
            radiusX: half,
            radiusY: half,
        };
        let palette = self.palette;
        unsafe {
            brush.SetColor(
                &palette
                    .code
                    .mix(palette.muted, 13 + (hover * 12.0) as u16)
                    .d2d(1.0),
            );
            self.target
                .FillRoundedRectangle(&rounded(rail.bounds.left, rail.bounds.right, 2.0), brush);
            brush.SetColor(
                &palette
                    .muted
                    .mix(palette.accent, (hover * 100.0) as u16)
                    .d2d(1.0),
            );
            self.target.FillRoundedRectangle(
                &rounded(
                    rail.thumb_left,
                    rail.thumb_left + rail.thumb_width,
                    2.0 + 1.5 * hover,
                ),
                brush,
            );
        }
    }

    fn horizontal_line(&self, left: f32, right: f32, y: f32) {
        unsafe {
            self.target.DrawLine(
                Vector2 { X: left, Y: y },
                Vector2 { X: right, Y: y },
                &self.border,
                1.0,
                None,
            );
        }
    }

    fn draw_quote(&self, x: f32, y: f32, width: f32, height: f32) {
        let panel = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: x - 6.0,
                top: y,
                right: x + width,
                bottom: y + height,
            },
            radiusX: 5.0,
            radiusY: 5.0,
        };
        let rail = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                right: x - 3.0,
                ..panel.rect
            },
            radiusX: 1.5,
            radiusY: 1.5,
        };
        unsafe {
            self.target.FillRoundedRectangle(&panel, &self.soft_panel);
            self.target.FillRoundedRectangle(&rail, &self.accent);
        }
    }

    fn draw_backdrop(&self, image: Option<(u64, &Pixels, u8)>) -> std::result::Result<bool, i32> {
        let mut cache = self.backdrop.borrow_mut();
        let Some((stamp, pixels, opacity)) = image else {
            *cache = None;
            return Ok(false);
        };
        if opacity == 0 || self.palette.high_contrast() {
            return Ok(false);
        }
        if cache
            .as_ref()
            .is_none_or(|(revision, _)| *revision != stamp)
        {
            match create_bitmap(&self.target, pixels) {
                Ok(bitmap) => *cache = Some((stamp, Some(bitmap))),
                Err(error) => {
                    *cache = Some((stamp, None));
                    return Err(error.code().0);
                }
            }
        }
        let Some((_, Some(bitmap))) = cache.as_ref() else {
            return Ok(false);
        };
        unsafe {
            let area = self.target.GetSize();
            let scale = (area.width / pixels.width as f32).max(area.height / pixels.height as f32);
            let horizontal = (area.width - pixels.width as f32 * scale) / 2.0;
            let vertical = (area.height - pixels.height as f32 * scale) / 2.0;
            let rect = D2D_RECT_F {
                left: horizontal,
                top: vertical,
                right: area.width - horizontal,
                bottom: area.height - vertical,
            };
            // Blend toward the theme's paper even at the strongest setting to keep text readable.
            self.target.DrawBitmap(
                bitmap,
                Some(&rect),
                crate::background::strength(opacity),
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        Ok(true)
    }

    fn paint_page_margin(&self, page: D2D1_ROUNDED_RECT, width: f32, height: f32) {
        // A centered stroke with its inner edge exactly on the page contour
        // avoids a second full-page fill or a new layer for each scroll frame.
        let r = page.rect;
        let margin = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: r.left - PAGE_EDGE,
                top: r.top - PAGE_EDGE,
                right: r.right + PAGE_EDGE,
                bottom: r.bottom + PAGE_EDGE,
            },
            radiusX: page.radiusX + PAGE_EDGE,
            radiusY: page.radiusY + PAGE_EDGE,
        };
        unsafe {
            // In the middle of a long document both rounded ends are outside
            // the viewport. Two flat side strips suffice for that common case.
            let ends_visible = r.top + page.radiusY > 0. || r.bottom - page.radiusY < height;
            if ends_visible {
                self.target
                    .DrawRoundedRectangle(&margin, &self.page_margin, PAGE_EDGE * 2., None);
            }
            if !ends_visible || r.left > PAGE_EDGE {
                for (left, right) in [(0., r.left), (r.right, width)] {
                    self.target.FillRectangle(
                        &D2D_RECT_F {
                            left,
                            right,
                            top: 0.,
                            bottom: height,
                        },
                        &self.page_margin,
                    );
                }
            }
        }
    }

    fn recolor(&mut self, palette: Palette) {
        if self.palette == palette {
            return;
        }
        self.palette = palette;
        // Layouts retain these effect objects, so repaint them in place.
        unsafe {
            self.ink.SetColor(&palette.ink.d2d(1.0));
            self.border.SetColor(&palette.border.d2d(1.0));
            self.page_margin.SetColor(&page_margin(palette).d2d(1.0));
            self.muted.SetColor(&palette.muted.d2d(1.0));
            self.marker_ink.SetColor(&palette.accent.d2d(1.0));
            self.marker_fill
                .SetColor(&palette.preview.mix(palette.accent, 12).d2d(1.0));
            self.accent.SetColor(&preview_accent(palette).d2d(1.0));
            self.soft_panel
                .SetColor(&soft_panel_color(palette).d2d(1.0));
            self.link.SetColor(&palette.link.d2d(1.0));
            self.code_background.SetColor(&palette.code.d2d(1.0));
            self.selection.SetColor(&palette.selection.d2d(0.62));
            for (rgb, brush) in self.code_colors.get_mut() {
                brush.SetColor(&palette.syntax(*rgb).d2d(1.0));
            }
        }
    }
    fn draw_text(&self, frame: &mut Frame, text: &Rc<MeasuredText>, x: f32, y: f32, width: f32) {
        let row_y = y;
        let y = row_y - text.marker.as_ref().map_or(0., |m| m.top.min(0.));
        unsafe {
            let gutter = text.marker.as_ref().map_or(0., |m| m.gutter);
            let x = x + gutter;
            let width = width - gutter;
            if let Some(m) = &text.marker {
                let right = x - m.gap;
                let rect = D2D_RECT_F {
                    left: right - m.width,
                    right,
                    top: y + m.top,
                    bottom: y + m.top + m.height,
                };
                if frame.number_style >= 2 {
                    let radius = if frame.number_style == 2 {
                        m.height / 2.
                    } else {
                        6.
                    };
                    let panel = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: radius,
                        radiusY: radius,
                    };
                    self.target.FillRoundedRectangle(&panel, &self.marker_fill);
                    self.target
                        .DrawRoundedRectangle(&panel, &self.border, 1., None);
                }
                self.target.DrawTextLayout(
                    Vector2 {
                        X: rect.left,
                        Y: y + m.label_y,
                    },
                    &m.layout,
                    if frame.number_style == 0 {
                        &self.ink
                    } else {
                        &self.marker_ink
                    },
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
            for background in &text.code_backgrounds {
                let panel = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + (background.left - 1.5).max(0.0),
                        top: y + background.top,
                        right: x + (background.right + 1.5).min(width),
                        bottom: y + background.bottom,
                    },
                    radiusX: 3.0,
                    radiusY: 3.0,
                };
                self.target
                    .FillRoundedRectangle(&panel, &self.code_background);
            }
            let highlights = |range: DWRITE_TEXT_RANGE, limit| {
                let mut boxes = inline_code_bounds(&text.layout, &[range], limit)?;
                if let Some(m) = &text.marker
                    && range.startPosition < m.units
                {
                    boxes.insert(
                        0,
                        D2D_RECT_F {
                            left: -m.gap - m.width,
                            right: -m.gap,
                            top: m.top,
                            bottom: m.top + m.height,
                        },
                    );
                }
                Ok::<_, windows::core::Error>(boxes)
            };
            let hits = &frame.matches.hits;
            let first = hits.partition_point(|h| h.key() < text.key);
            let more = &frame.matches.continuations;
            let at = more.partition_point(|(h, _)| h.key() < text.key);
            let pieces = hits[first..]
                .iter()
                .take_while(|h| h.key() == text.key)
                .enumerate()
                .map(|(i, h)| (*h, first + i))
                .chain(
                    more[at..]
                        .iter()
                        .take_while(|(h, _)| h.key() == text.key)
                        .copied(),
                );
            for (hit, index) in pieces {
                let active = index == frame.matches.current;
                let range = DWRITE_TEXT_RANGE {
                    startPosition: hit.start,
                    length: hit.end - hit.start,
                };
                if let Ok(boxes) = highlights(range, f32::MAX) {
                    for rect in boxes {
                        let bounds = D2D_RECT_F {
                            left: x + rect.left,
                            right: x + rect.right,
                            top: y + rect.top,
                            bottom: y + rect.bottom,
                        };
                        self.target.FillRectangle(&bounds, &self.selection);
                        if active {
                            frame.hit_bounds.get_or_insert((text.key.0, bounds));
                            self.target.DrawRectangle(&bounds, &self.accent, 1.0, None);
                        }
                    }
                }
            }
            if let Some(selection) = frame.selection {
                let range = selection.in_item(text.key.0, text.key.1, text.units);
                if !range.is_empty() {
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: range.start,
                        length: range.end - range.start,
                    };
                    if let Ok(boxes) = highlights(range, width) {
                        for rect in boxes {
                            let bounds = D2D_RECT_F {
                                left: x + rect.left,
                                top: y + rect.top,
                                right: x + rect.right,
                                bottom: y + rect.bottom,
                            };
                            self.target.FillRectangle(&bounds, &self.selection);
                        }
                    }
                }
            }
            self.target.DrawTextLayout(
                Vector2 { X: x, Y: y },
                &text.layout,
                &self.ink,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            for graphic in &text.graphics {
                let bounds = graphic.bounds;
                let bounds = D2D_RECT_F {
                    left: x + bounds.left,
                    top: y + bounds.top,
                    right: x + bounds.right,
                    bottom: y + bounds.bottom,
                };
                let Some(bitmap) = &graphic.bitmap else {
                    self.asset_placeholder(bounds);
                    frame.assets_pending += usize::from(graphic.pending);
                    continue;
                };
                self.draw_bitmap(bitmap, &bounds);
                if let Some((graphic, link)) = &graphic.picture {
                    frame.pictures.push(PictureHit {
                        bounds,
                        graphic: graphic.clone(),
                        link: link.clone(),
                    });
                }
                frame.graphics_drawn += 1;
            }
        }
        let gutter = text.marker.as_ref().map_or(0., |m| m.gutter);
        frame.text_hits.push(TextHit {
            body_y: y,
            bounds: D2D_RECT_F {
                left: x,
                top: row_y,
                right: x + width,
                bottom: row_y + text.height,
            },
            x: x + gutter,
            text: Rc::clone(text),
        });
    }

    fn code_color(&self, rgb: [u8; 3]) -> Result<ID2D1SolidColorBrush> {
        let mut colors = self.code_colors.borrow_mut();
        if let Some(color) = colors.get(&rgb) {
            return Ok(color.clone());
        }
        let brush = unsafe {
            self.target
                .CreateSolidColorBrush(&self.palette.syntax(rgb).d2d(1.0), None)?
        };
        colors.insert(rgb, brush.clone());
        Ok(brush)
    }

    fn bitmap(&self, key: &Graphic, pixels: &Pixels) -> Result<PreviewBitmap> {
        let mut bitmaps = self.bitmaps.borrow_mut();
        if !bitmaps.contains_key(key) {
            // Keep explicit formula colors. Plain black glyphs use the theme's
            // text brush through their existing alpha channel.
            let theme_ink = matches!(key, Graphic::Math { .. })
                && pixels
                    .values
                    .chunks_exact(4)
                    .all(|pixel| pixel[..3] == [0, 0, 0]);
            bitmaps.insert(
                key.to_owned(),
                PreviewBitmap {
                    bitmap: create_bitmap(&self.target, pixels)?,
                    theme_ink,
                },
            );
        }
        Ok(bitmaps[key].clone())
    }

    fn draw_bitmap(&self, asset: &PreviewBitmap, bounds: &D2D_RECT_F) {
        unsafe {
            if asset.theme_ink {
                let previous = self.target.GetAntialiasMode();
                self.target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                self.target.FillOpacityMask(
                    &asset.bitmap,
                    &self.ink,
                    D2D1_OPACITY_MASK_CONTENT_GRAPHICS,
                    Some(bounds),
                    None,
                );
                self.target.SetAntialiasMode(previous);
            } else {
                self.target.DrawBitmap(
                    &asset.bitmap,
                    Some(bounds),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
    }
}

fn fit_graphic(slot: D2D_RECT_F, size: (f32, f32), centered: bool) -> D2D_RECT_F {
    let available = (slot.right - slot.left, slot.bottom - slot.top);
    let scale = (available.0 / size.0).min(available.1 / size.1).min(1.0);
    let (width, height) = (size.0 * scale, size.1 * scale);
    let left = slot.left
        + if centered {
            (available.0 - width) / 2.0
        } else {
            0.0
        };
    let top = slot.top + (available.1 - height) / 2.0;
    D2D_RECT_F {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn page_margin(palette: Palette) -> Color {
    if palette.dark {
        palette.chrome
    } else {
        palette.chrome.mix(palette.border, 9)
    }
}

fn preview_accent(palette: Palette) -> Color {
    if palette.high_contrast() {
        palette.ink
    } else {
        palette.accent.mix(palette.preview, 24)
    }
}

fn soft_panel_color(palette: Palette) -> Color {
    if palette.high_contrast() {
        palette.preview
    } else {
        palette.preview.mix(palette.code, 48)
    }
}

pub(crate) fn create_bitmap(target: &ID2D1RenderTarget, pixels: &Pixels) -> Result<ID2D1Bitmap> {
    let size = D2D_SIZE_U {
        width: pixels.width,
        height: pixels.height,
    };
    let properties = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    unsafe {
        target.CreateBitmap(
            size,
            Some(pixels.values.as_ptr().cast()),
            pixels.width * 4,
            &properties,
        )
    }
}
