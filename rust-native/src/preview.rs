use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ops::Range,
};
use wimd_markdown::{BlockContent, BlockStyle, Layout, RowAlignment, ViewportFlow};
use windows::{
    Win32::{
        Foundation::HWND,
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
    core::{Result, w},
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
    surface: Option<Surface>,
}

struct Surface {
    target: ID2D1HwndRenderTarget,
    ink: ID2D1SolidColorBrush,
    border: ID2D1SolidColorBrush,
    bitmaps: RefCell<HashMap<String, ID2D1Bitmap>>,
}

pub struct Scene<'a> {
    pub layout: &'a Layout,
    pub visible_rows: &'a [usize],
    pub start: usize,
    pub folded: &'a HashSet<String>,
    pub images: &'a HashMap<String, Option<Pixels>>,
}

#[derive(Clone)]
pub enum Interaction {
    Task { marker: Range<usize>, checked: bool },
    Fold(String),
}

pub struct Hit {
    pub bounds: D2D_RECT_F,
    pub target: Interaction,
}

#[derive(Default)]
pub struct Frame {
    pub count: usize,
    pub hits: Vec<Hit>,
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
            Ok(Self {
                graphics,
                text_factory,
                body,
                bold,
                code,
                headings,
                surface: None,
            })
        }
    }

    pub fn resize(&mut self) {
        self.surface = None;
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
                self.surface = Some(Surface {
                    target,
                    ink,
                    border,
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
                self.surface = None;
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
        for &index in &scene.visible_rows[start..] {
            let block = &scene.layout.blocks[index];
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
                let marker = self.text_layout(if folded { "▸" } else { "▾" }, &self.body, 20.0)?;
                unsafe {
                    surface.target.DrawTextLayout(
                        Vector2 {
                            X: x - 18.0,
                            Y: y + 4.0,
                        },
                        &marker,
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
                        let layout = self.text_layout(
                            cell,
                            if *header { &self.bold } else { format },
                            (cell_width - 12.0).max(1.0),
                        )?;
                        unsafe {
                            layout.SetTextAlignment(match align.get(index) {
                                Some(RowAlignment::Right) => DWRITE_TEXT_ALIGNMENT_TRAILING,
                                Some(RowAlignment::Center) => DWRITE_TEXT_ALIGNMENT_CENTER,
                                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
                            })?;
                        }
                        row_height = row_height.max(text_height(&layout)? + 12.0);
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
                            surface.target.DrawTextLayout(
                                Vector2 {
                                    X: left + 6.0,
                                    Y: y + 6.0,
                                },
                                cell,
                                &surface.ink,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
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
                    let layout =
                        self.text_layout(text.trim_start(), format, (width - 24.0).max(1.0))?;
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
                        surface.target.DrawTextLayout(
                            Vector2 { X: x + 24.0, Y: y },
                            &layout,
                            &surface.ink,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                    }
                    frame.hits.push(Hit {
                        bounds,
                        target: Interaction::Task {
                            marker: marker.clone(),
                            checked: *checked,
                        },
                    });
                    flow.advance(text_height(&layout)?.max(18.0), false);
                }
                content => {
                    let display = match content {
                        BlockContent::Text(text) => text.as_str(),
                        BlockContent::Image { alt, .. } if !alt.is_empty() => alt.as_str(),
                        _ => "图片",
                    };
                    let layout = self.text_layout(display, format, width)?;
                    let height = text_height(&layout)?.max(18.0);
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
                        surface.target.DrawTextLayout(
                            Vector2 { X: x, Y: y },
                            &layout,
                            &surface.ink,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                    }
                    flow.advance(height, false);
                }
            }
            frame.count += 1;
        }
        Ok(frame)
    }

    fn text_layout(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        width: f32,
    ) -> Result<IDWriteTextLayout> {
        let text: Vec<_> = text.encode_utf16().collect();
        unsafe {
            self.text_factory
                .CreateTextLayout(&text, format, width, 65_536.0)
        }
    }
}

fn text_height(layout: &IDWriteTextLayout) -> Result<f32> {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    unsafe {
        layout.GetMetrics(&mut metrics)?;
    }
    Ok(metrics.height)
}

impl Surface {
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
