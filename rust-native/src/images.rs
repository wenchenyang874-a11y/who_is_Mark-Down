use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use resvg::{tiny_skia, usvg};
use url::Url;
use wimd_markdown::Graphic;
use windows::Win32::{
    Graphics::Imaging::*,
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
};

use crate::{document::Failure, engines::Engines};

const MAX_INPUT: usize = 16 * 1024 * 1024;

pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub values: Vec<u8>,
    pub natural_width: f32,
    pub natural_height: f32,
}

pub struct ResolvedGraphic {
    pub pixels: Pixels,
    pub svg: Option<Vec<u8>>,
}

impl ResolvedGraphic {
    pub fn export_image(self) -> Option<(&'static str, Vec<u8>)> {
        if let Some(svg) = self.svg {
            return Some(("svg", svg));
        }
        let Pixels {
            width,
            height,
            mut values,
            ..
        } = self.pixels;
        for pixel in values.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let image =
            tiny_skia::Pixmap::from_vec(values, tiny_skia::IntSize::from_wh(width, height)?)?;
        Some(("png", image.encode_png().ok()?))
    }
}

/// Decodes on a worker thread. Resources are scoped to the current document,
/// with explicit limits for network reads, image expansion and helper runtime.
pub struct Loader<'a> {
    root: Option<&'a Path>,
    scratch: &'a Path,
    engines: Engines,
    factory: Option<IWICImagingFactory>,
    initialized: bool,
}

impl<'a> Loader<'a> {
    pub fn new(root: Option<&'a Path>, scratch: &'a Path) -> Result<Self, Failure> {
        let engines = Engines::adjacent()?;
        let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        let factory = if initialized {
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() }
        } else {
            None
        };
        Ok(Self {
            root,
            scratch,
            engines,
            factory,
            initialized,
        })
    }

    pub fn resolve(
        &self,
        graphic: &Graphic,
        include_svg: bool,
    ) -> Result<ResolvedGraphic, Failure> {
        let bytes = match graphic {
            Graphic::Image(destination) => read_image(self.root, destination),
            Graphic::Math { source, display } => {
                bounded_file(&self.engines.math(self.scratch, source, *display)?)
            }
            Graphic::Mermaid(source) => bounded_file(&self.engines.mermaid(self.scratch, source)?),
        }
        .map_err(|error| Failure::at("graphic_read", error))?;
        let xml = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        let result = if xml.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'<') {
            svg(xml, include_svg, !matches!(graphic, Graphic::Math { .. }))
        } else {
            self.factory
                .as_ref()
                .and_then(|factory| decode_raster(factory, &bytes))
                .map(|pixels| ResolvedGraphic { pixels, svg: None })
        };
        result.ok_or_else(|| Failure::at("graphic_decode", io::ErrorKind::InvalidData.into()))
    }
}

impl Drop for Loader<'_> {
    fn drop(&mut self) {
        self.factory = None;
        if self.initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn read_image(root: Option<&Path>, destination: &str) -> io::Result<Vec<u8>> {
    if let Some(data) = destination.strip_prefix("data:") {
        let (meta, body) = data.split_once(',').ok_or(io::ErrorKind::InvalidData)?;
        if !meta.starts_with("image/") || body.len() > MAX_INPUT * 4 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let bytes = decode_uri(body).ok_or(io::ErrorKind::InvalidData)?;
        let bytes = if meta.ends_with(";base64") {
            STANDARD
                .decode(bytes)
                .map_err(|_| io::ErrorKind::InvalidData)?
        } else {
            bytes
        };
        return if bytes.len() <= MAX_INPUT {
            Ok(bytes)
        } else {
            Err(io::ErrorKind::FileTooLarge.into())
        };
    }
    if let Ok(url) = Url::parse(destination) {
        return crate::remote_image::get(&url, MAX_INPUT);
    }
    let root = root.ok_or(io::ErrorKind::NotFound)?;
    let local = resolve_relative(root, destination).ok_or(io::ErrorKind::InvalidInput)?;
    let root = root.canonicalize()?;
    let local = local.canonicalize()?;
    if !local.starts_with(root) || !local.is_file() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    bounded_file(&local)
}

pub fn resolve_relative(root: &Path, destination: &str) -> Option<PathBuf> {
    let base = Url::from_directory_path(root).ok()?;
    base.join(destination).ok()?.to_file_path().ok()
}

fn bounded_file(path: &Path) -> io::Result<Vec<u8>> {
    let input = File::open(path)?;
    if input.metadata()?.len() > MAX_INPUT as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let mut bytes = Vec::new();
    input.take(MAX_INPUT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_INPUT {
        Err(io::ErrorKind::FileTooLarge.into())
    } else {
        Ok(bytes)
    }
}

fn svg(bytes: &[u8], include_svg: bool, resolve_system_fonts: bool) -> Option<ResolvedGraphic> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let fonts = if resolve_system_fonts {
        FONTS
            .get_or_init(|| {
                let mut fonts = usvg::fontdb::Database::new();
                fonts.load_system_fonts();
                fonts.set_sans_serif_family("Microsoft YaHei");
                Arc::new(fonts)
            })
            .clone()
    } else {
        Arc::new(usvg::fontdb::Database::new())
    };
    let options = usvg::Options {
        font_family: "Microsoft YaHei".into(),
        fontdb: fonts,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(bytes, &options).ok()?;
    let size = tree.size();
    let width = size.width();
    let height = size.height();
    let scale = (1600.0 / width.max(height)).min(2.0);
    let mut pixmap = tiny_skia::Pixmap::new(
        (width * scale).ceil().max(1.0) as u32,
        (height * scale).ceil().max(1.0) as u32,
    )?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let (w, h) = (pixmap.width(), pixmap.height());
    let mut values = pixmap.take();
    for pixel in values.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(ResolvedGraphic {
        pixels: Pixels {
            width: w,
            height: h,
            values,
            natural_width: width,
            natural_height: height,
        },
        svg: include_svg.then(|| tree.to_string(&usvg::WriteOptions::default()).into_bytes()),
    })
}

fn decode_raster(factory: &IWICImagingFactory, bytes: &[u8]) -> Option<Pixels> {
    unsafe {
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut width = 0;
        let mut height = 0;
        frame.GetSize(&mut width, &mut height).ok()?;
        // Cap dimensions before WIC expands a compressed image. Smaller
        // decoded copies are sufficient for the prototype's visible panes.
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 64 * 1024 * 1024 {
            return None;
        }
        let ratio = (1280.0 / f64::from(width.max(height))).min(1.0);
        let width = (f64::from(width) * ratio).max(1.0) as u32;
        let height = (f64::from(height) * ratio).max(1.0) as u32;
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, width, height, WICBitmapInterpolationModeFant)
            .ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let mut values = vec![0; (width * height * 4) as usize];
        converter
            .CopyPixels(std::ptr::null(), width * 4, &mut values)
            .ok()?;
        Some(Pixels {
            width,
            height,
            values,
            natural_width: width as f32,
            natural_height: height as f32,
        })
    }
}

fn decode_uri(value: &str) -> Option<Vec<u8>> {
    let mut bytes = value.bytes();
    let mut decoded = Vec::with_capacity(value.len());
    while let Some(next) = bytes.next() {
        if next == b'%' {
            let upper = char::from(bytes.next()?).to_digit(16)? as u8;
            let lower = char::from(bytes.next()?).to_digit(16)? as u8;
            decoded.push(upper * 16 + lower);
        } else {
            decoded.push(next);
        }
    }
    Some(decoded)
}
