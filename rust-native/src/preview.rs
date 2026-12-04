use pulldown_cmark::HeadingLevel;
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct2D::{
                Common::{D2D_SIZE_U, D2D1_COLOR_F},
                D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
                D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_METRICS,
                DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
            },
        },
    },
    core::{Result, w},
};
use windows_numerics::Vector2;

use crate::markdown::{Block, BlockStyle};

pub struct Preview {
    graphics: ID2D1Factory,
    text_factory: IDWriteFactory,
    body: IDWriteTextFormat,
    code: IDWriteTextFormat,
    headings: [IDWriteTextFormat; 3],
    surface: Option<Surface>,
}

struct Surface {
    target: ID2D1HwndRenderTarget,
    ink: ID2D1SolidColorBrush,
}

/// Device objects belong to this UI thread. A new HWND target can be created
/// after device loss using the existing document blocks and text formats.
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
                code,
                headings,
                surface: None,
            })
        }
    }

    pub fn resize(&mut self) {
        // A resize invalidates the swap chain dimensions, not the text model.
        self.surface = None;
    }

    pub fn draw(
        &mut self,
        window: HWND,
        size: D2D_SIZE_U,
        dpi: f32,
        blocks: &[Block],
        start: usize,
    ) -> Result<usize> {
        if size.width == 0 || size.height == 0 {
            return Ok(0);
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
                self.surface = Some(Surface { target, ink });
            }
            let surface = self.surface.as_ref().expect("surface was just initialized");
            surface.target.BeginDraw();
            surface.target.Clear(Some(&D2D1_COLOR_F {
                r: 0.98,
                g: 0.985,
                b: 0.994,
                a: 1.0,
            }));
            let content = self.draw_blocks(surface, size, dpi, &blocks[start.min(blocks.len())..]);
            let end = surface.target.EndDraw(None, None);
            if end.is_err() {
                self.surface = None;
            }
            end.and(content)
        }
    }

    unsafe fn draw_blocks(
        &self,
        surface: &Surface,
        size: D2D_SIZE_U,
        dpi: f32,
        blocks: &[Block],
    ) -> Result<usize> {
        let width = (size.width as f32 * 96.0 / dpi - 48.0).max(1.0);
        let height = size.height as f32 * 96.0 / dpi;
        let mut y = 22.0;
        let mut drawn = 0;
        for block in blocks {
            if y >= height {
                break;
            }
            let format = match block.style {
                BlockStyle::Heading(HeadingLevel::H1) => &self.headings[0],
                BlockStyle::Heading(HeadingLevel::H2) => &self.headings[1],
                BlockStyle::Heading(_) => &self.headings[2],
                BlockStyle::Code => &self.code,
                BlockStyle::Body => &self.body,
            };
            let value: Vec<u16> = block.text.encode_utf16().collect();
            unsafe {
                let layout = self
                    .text_factory
                    .CreateTextLayout(&value, format, width, 65_536.0)?;
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics)?;
                surface.target.DrawTextLayout(
                    Vector2 { X: 24.0, Y: y },
                    &layout,
                    &surface.ink,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                y += metrics.height.max(18.0) + 12.0;
            }
            drawn += 1;
        }
        Ok(drawn)
    }
}
