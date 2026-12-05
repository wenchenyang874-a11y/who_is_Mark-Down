use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    rc::Rc,
};
use wimd_markdown::{BlockContent, BlockStyle, Layout, RichText, RowAlignment, ViewportFlow};
use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, HWND},
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
                    D2D1_PIXEL_FORMAT,
                },
                *,
            },
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
    },
    core::{BOOL, Result, w},
};
use windows_numerics::Vector2;

use crate::images::Pixels;

pub struct Preview {
    graphics: ID2D1Factory,
    text_factory: IDWriteFactory,
    body: IDWriteTextFormat,
    bold: IDWriteTextFormat,
    code: IDWriteTextFormat,
    headings: [IDWriteTextFormat; 3],
    fold_markers: [IDWriteTextLayout; 2],
    copy_label: IDWriteTextLayout,
    surface: Option<Surface>,
    layouts: RefCell<TextCache>,
}

struct Surface {
    target: ID2D1HwndRenderTarget,
    size: D2D_SIZE_U,
    dpi: f32,
    ink: ID2D1SolidColorBrush,
    border: ID2D1SolidColorBrush,
    link: ID2D1SolidColorBrush,
    code_background: ID2D1SolidColorBrush,
    bitmaps: RefCell<HashMap<String, ID2D1Bitmap>>,
}

pub struct Scene<'a> {
    pub layout: &'a Layout,
    pub revision: Option<u64>,
    pub visible_rows: &'a [usize],
    pub start: usize,
    pub folded: &'a HashSet<String>,
    pub images: &'a HashMap<String, Option<Pixels>>,
}

#[derive(Clone)]
pub enum Interaction {
    Task { marker: Range<usize>, checked: bool },
    Fold(String),
    Link(String),
    CopyCode(usize),
}

struct Hit {
    bounds: D2D_RECT_F,
    target: Interaction,
}

struct TextHit {
    bounds: D2D_RECT_F,
    text: Rc<MeasuredText>,
}

#[derive(Default)]
pub struct Frame {
    pub count: usize,
    pub layouts_built: usize,
    pub layout_hits: usize,
    hits: Vec<Hit>,
    text_hits: Vec<TextHit>,
}

impl Frame {
    pub fn interaction_at(&self, x: f32, y: f32) -> Option<Interaction> {
        let inside = |bounds: &D2D_RECT_F| {
            x >= bounds.left && x < bounds.right && y >= bounds.top && y < bounds.bottom
        };
        if let Some(hit) = self.hits.iter().find(|hit| inside(&hit.bounds)) {
            return Some(hit.target.clone());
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
                        x - hit.bounds.left,
                        y - hit.bounds.top,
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
}

struct MeasuredText {
    layout: IDWriteTextLayout,
    height: f32,
    links: Vec<(Range<u32>, String)>,
    code_backgrounds: Vec<D2D_RECT_F>,
}

type TextKey = (usize, usize);

struct TextSpec<'a> {
    text: &'a str,
    rich: Option<&'a RichText>,
    format: &'a IDWriteTextFormat,
    width: f32,
    alignment: Option<RowAlignment>,
}

impl<'a> TextSpec<'a> {
    fn plain(text: &'a str, format: &'a IDWriteTextFormat, width: f32) -> Self {
        Self {
            text,
            rich: None,
            format,
            width,
            alignment: None,
        }
    }

    fn rich(text: &'a RichText, format: &'a IDWriteTextFormat, width: f32) -> Self {
        Self {
            rich: Some(text),
            ..Self::plain(&text.text, format, width)
        }
    }
}

/// Only measured viewport text enters the cache. Dimensions and revision
/// invalidate it, and retained text has both a size and an entry budget.
#[derive(Default)]
struct TextCache {
    context: Option<(Option<u64>, u32, u32)>,
    entries: HashMap<TextKey, (Rc<MeasuredText>, usize)>,
    order: VecDeque<TextKey>,
    bytes: usize,
}

impl TextCache {
    fn prepare(&mut self, context: (Option<u64>, u32, u32)) {
        if self.context != Some(context) {
            *self = Self {
                context: Some(context),
                ..Self::default()
            };
        }
    }

    fn insert(&mut self, key: TextKey, value: Rc<MeasuredText>, bytes: usize) {
        const MAX_ENTRIES: usize = 192;
        const MAX_TEXT_BYTES: usize = 192 * 1024;
        if bytes > MAX_TEXT_BYTES {
            return;
        }
        while self.entries.len() >= MAX_ENTRIES || self.bytes + bytes > MAX_TEXT_BYTES {
            if let Some(old) = self.order.pop_front() {
                self.bytes -= self.entries.remove(&old).expect("queued cache entry").1;
            }
        }
        self.entries.insert(key, (value, bytes));
        self.order.push_back(key);
        self.bytes += bytes;
    }
}

impl Preview {
    pub fn new() -> Result<Self> {
        unsafe {
            let graphics = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let text_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |size, bold, code| {
                text_factory.CreateTextFormat(
                    if code {
                        w!("Consolas")
                    } else {
                        w!("Microsoft YaHei UI")
                    },
                    None,
                    if bold {
                        DWRITE_FONT_WEIGHT_SEMI_BOLD
                    } else {
                        DWRITE_FONT_WEIGHT_NORMAL
                    },
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("zh-CN"),
                )
            };
            let body = format(16.0, false, false)?;
            let bold = format(16.0, true, false)?;
            let code = format(15.0, false, true)?;
            let headings = [
                format(30.0, true, false)?,
                format(24.0, true, false)?,
                format(19.0, true, false)?,
            ];
            let label = |text: &str, width| {
                let text: Vec<_> = text.encode_utf16().collect();
                text_factory.CreateTextLayout(&text, &body, width, 32.0)
            };
            let fold_markers = [label("▾", 20.0)?, label("▸", 20.0)?];
            let copy_label = label("复制", 44.0)?;
            Ok(Self {
                graphics,
                text_factory,
                body,
                bold,
                code,
                headings,
                fold_markers,
                copy_label,
                surface: None,
                layouts: RefCell::new(TextCache::default()),
            })
        }
    }

    fn reset_surface(&mut self) {
        self.surface = None;
        *self.layouts.get_mut() = TextCache::default();
    }

    pub fn drop_images(&mut self) {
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
            if let Some(surface) = self.surface.as_mut() {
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
            self.layouts
                .get_mut()
                .prepare((scene.revision, size.width, dpi.to_bits()));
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
                let ink = target.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.09,
                        g: 0.13,
                        b: 0.2,
                        a: 1.0,
                    },
                    None,
                )?;
                let border = target.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.78,
                        g: 0.81,
                        b: 0.85,
                        a: 1.0,
                    },
                    None,
                )?;
                let link = target.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.10,
                        g: 0.32,
                        b: 0.65,
                        a: 1.0,
                    },
                    None,
                )?;
                let code_background = target.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 233.0 / 255.0,
                        g: 238.0 / 255.0,
                        b: 246.0 / 255.0,
                        a: 1.0,
                    },
                    None,
                )?;
                self.surface = Some(Surface {
                    target,
                    size,
                    dpi,
                    ink,
                    border,
                    link,
                    code_background,
                    bitmaps: RefCell::new(HashMap::new()),
                });
            }
            let surface = self.surface.as_ref().expect("surface initialized");
            surface.target.BeginDraw();
            surface.target.Clear(Some(&D2D1_COLOR_F {
                r: 0.98,
                g: 0.985,
                b: 0.994,
                a: 1.0,
            }));
            surface
                .bitmaps
                .borrow_mut()
                .retain(|key, _| scene.images.contains_key(key));
            let content = self.draw_blocks(surface, size, dpi, scene);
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
        let mut flow = ViewportFlow::new(
            size.width as f32 * 96.0 / dpi,
            size.height as f32 * 96.0 / dpi,
        );
        let mut frame = Frame::default();
        let start = scene.visible_rows.partition_point(|row| *row < scene.start);
        for &row in &scene.visible_rows[start..] {
            let block = &scene.layout.blocks()[row];
            let Some((x, y, width)) = flow.position(block.indent) else {
                break;
            };
            let format = match block.style {
                BlockStyle::Heading(1) => &self.headings[0],
                BlockStyle::Heading(2) => &self.headings[1],
                BlockStyle::Heading(_) => &self.headings[2],
                BlockStyle::Code => &self.code,
                BlockStyle::Body | BlockStyle::Quote => &self.body,
            };
            if let BlockContent::Image { destination, .. } = &block.content
                && let Some(Some(pixels)) = scene.images.get(destination)
                && let Ok(image_height) = surface.image(destination, pixels, x, y, width)
            {
                flow.advance(image_height, false);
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
                            Y: y + 4.0,
                        },
                        &self.fold_markers[usize::from(folded)],
                        &surface.ink,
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
                    let cell_width = ViewportFlow::column_width(width, cells.len());
                    let mut layouts = Vec::with_capacity(cells.len());
                    let mut row_height: f32 = 30.0;
                    for (index, cell) in cells.iter().enumerate() {
                        let layout = self.measure(
                            (row, index),
                            TextSpec {
                                alignment: align.get(index).copied(),
                                ..TextSpec::rich(
                                    cell,
                                    if *header { &self.bold } else { format },
                                    (cell_width - 12.0).max(1.0),
                                )
                            },
                            surface,
                            &mut frame,
                        )?;
                        row_height = row_height.max(layout.height + 12.0);
                        layouts.push(layout);
                    }
                    for (index, cell) in layouts.iter().enumerate() {
                        let left = x + index as f32 * cell_width;
                        let bounds = D2D_RECT_F {
                            left,
                            top: y,
                            right: left + cell_width,
                            bottom: y + row_height,
                        };
                        unsafe {
                            if *header {
                                surface.target.FillRectangle(&bounds, &surface.border);
                            }
                            surface
                                .target
                                .DrawRectangle(&bounds, &surface.border, 1.0, None);
                        }
                        surface.draw_text(
                            &mut frame,
                            cell,
                            left + 6.0,
                            y + 6.0,
                            (cell_width - 12.0).max(1.0),
                        );
                    }
                    flow.advance(row_height, true);
                }
                BlockContent::Rule => {
                    unsafe {
                        surface.target.DrawLine(
                            Vector2 { X: x, Y: y + 5.0 },
                            Vector2 {
                                X: x + width,
                                Y: y + 5.0,
                            },
                            &surface.border,
                            1.0,
                            None,
                        );
                    }
                    flow.advance(8.0, false);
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
                        surface,
                        &mut frame,
                    )?;
                    unsafe {
                        surface
                            .target
                            .DrawRectangle(&bounds, &surface.ink, 1.0, None);
                        if *checked {
                            surface.target.DrawLine(
                                Vector2 {
                                    X: x + 4.0,
                                    Y: y + 10.0,
                                },
                                Vector2 {
                                    X: x + 8.0,
                                    Y: y + 14.0,
                                },
                                &surface.ink,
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
                                &surface.ink,
                                1.5,
                                None,
                            );
                        }
                    }
                    surface.draw_text(&mut frame, &layout, x + 24.0, y, text_width);
                    frame.hits.push(Hit {
                        bounds,
                        target: Interaction::Task {
                            marker: marker.clone(),
                            checked: *checked,
                        },
                    });
                    flow.advance(layout.height.max(18.0), false);
                }
                BlockContent::Code { text, .. } => {
                    let padding = (width / 8.0).min(12.0);
                    let content_width = (width - 2.0 * padding).max(1.0);
                    let measured = self.measure(
                        (row, 0),
                        TextSpec::plain(text, format, content_width),
                        surface,
                        &mut frame,
                    )?;
                    let text_top = y + 41.0;
                    let height = text_top - y + measured.height.max(18.0) + padding;
                    let panel = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x,
                            top: y,
                            right: x + width,
                            bottom: y + height,
                        },
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    let content_right = x + width - padding;
                    let bounds = D2D_RECT_F {
                        left: (content_right - 50.0).max(x + padding),
                        top: y + 8.0,
                        right: content_right,
                        bottom: y + 33.0,
                    };
                    unsafe {
                        surface
                            .target
                            .FillRoundedRectangle(&panel, &surface.code_background);
                        surface
                            .target
                            .DrawRectangle(&bounds, &surface.border, 1.0, None);
                        surface.target.DrawTextLayout(
                            Vector2 {
                                X: bounds.left + 7.0,
                                Y: bounds.top + 2.0,
                            },
                            &self.copy_label,
                            &surface.link,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                    }
                    frame.hits.push(Hit {
                        bounds,
                        target: Interaction::CopyCode(row),
                    });
                    surface.draw_text(&mut frame, &measured, x + padding, text_top, content_width);
                    flow.advance(height, false);
                }
                content => {
                    let spec = match content {
                        BlockContent::Text(text) => TextSpec::rich(text, format, width),
                        BlockContent::Image { alt, .. } if !alt.is_empty() => {
                            TextSpec::plain(alt, format, width)
                        }
                        _ => TextSpec::plain("图片", format, width),
                    };
                    let layout = self.measure((row, 0), spec, surface, &mut frame)?;
                    let height = layout.height.max(18.0);
                    unsafe {
                        if block.style == BlockStyle::Quote {
                            surface.target.DrawLine(
                                Vector2 { X: x - 8.0, Y: y },
                                Vector2 {
                                    X: x - 8.0,
                                    Y: y + height,
                                },
                                &surface.border,
                                2.0,
                                None,
                            );
                        }
                    }
                    surface.draw_text(&mut frame, &layout, x, y, width);
                    flow.advance(height, false);
                }
            }
            frame.count += 1;
        }
        Ok(frame)
    }

    fn measure(
        &self,
        key: TextKey,
        spec: TextSpec<'_>,
        surface: &Surface,
        frame: &mut Frame,
    ) -> Result<Rc<MeasuredText>> {
        let mut cache = self.layouts.borrow_mut();
        if let Some((text, _)) = cache.entries.get(&key) {
            frame.layout_hits += 1;
            return Ok(Rc::clone(text));
        }
        let text: Vec<_> = spec.text.encode_utf16().collect();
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
        let mut bytes = text.len() * size_of::<u16>();
        if let Some(rich) = spec.rich {
            let mut offsets = Utf16Offsets::new(spec.text);
            for run in &rich.runs {
                if run.style == Default::default() {
                    continue;
                }
                let range = offsets.range(&run.display);
                unsafe {
                    if run.style.strong {
                        layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range)?;
                    }
                    if run.style.emphasis {
                        layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range)?;
                    }
                    if run.style.strikethrough {
                        layout.SetStrikethrough(true, range)?;
                    }
                    if run.style.monospace {
                        layout.SetFontFamilyName(w!("Consolas"), range)?;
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
                    layout.SetDrawingEffect(&surface.link, range)?;
                }
                let end = range.startPosition + range.length;
                links.push((range.startPosition..end, link.destination.clone()));
                bytes += link.destination.len() + size_of::<(Range<u32>, String)>();
            }
        }
        let height = text_height(&layout)?;
        let code_backgrounds = inline_code_bounds(&layout, &code_ranges, spec.width)?;
        bytes += code_backgrounds.len() * size_of::<D2D_RECT_F>();
        let measured = Rc::new(MeasuredText {
            layout,
            height,
            links,
            code_backgrounds,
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

fn text_height(layout: &IDWriteTextLayout) -> Result<f32> {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    unsafe {
        layout.GetMetrics(&mut metrics)?;
    }
    Ok(metrics.height)
}

impl Surface {
    fn draw_text(&self, frame: &mut Frame, text: &Rc<MeasuredText>, x: f32, y: f32, width: f32) {
        unsafe {
            for background in &text.code_backgrounds {
                let panel = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + background.left,
                        top: y + background.top,
                        right: x + background.right,
                        bottom: y + background.bottom,
                    },
                    radiusX: 3.0,
                    radiusY: 3.0,
                };
                self.target
                    .FillRoundedRectangle(&panel, &self.code_background);
            }
            self.target.DrawTextLayout(
                Vector2 { X: x, Y: y },
                &text.layout,
                &self.ink,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        if !text.links.is_empty() {
            frame.text_hits.push(TextHit {
                bounds: D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + text.height,
                },
                text: Rc::clone(text),
            });
        }
    }

    fn image(&self, key: &str, pixels: &Pixels, x: f32, y: f32, width: f32) -> Result<f32> {
        let mut bitmaps = self.bitmaps.borrow_mut();
        if !bitmaps.contains_key(key) {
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
            let bitmap = unsafe {
                self.target.CreateBitmap(
                    size,
                    Some(pixels.values.as_ptr().cast()),
                    pixels.width * 4,
                    &properties,
                )?
            };
            bitmaps.insert(key.to_owned(), bitmap);
        }
        let width = width.min(pixels.width as f32);
        let height = width * pixels.height as f32 / pixels.width as f32;
        let bounds = D2D_RECT_F {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        unsafe {
            self.target.DrawBitmap(
                &bitmaps[key],
                Some(&bounds),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        Ok(height)
    }
}
