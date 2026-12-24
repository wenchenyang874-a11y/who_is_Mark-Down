use std::{
    borrow::Cow,
    collections::VecDeque,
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

const MAX_INPUT: usize = 32 * 1024 * 1024;

#[derive(Clone)]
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
        encode_png(self.pixels).map(|bytes| ("png", bytes))
    }
}

fn encode_png(pixels: Pixels) -> Option<Vec<u8>> {
    let Pixels {
        width,
        height,
        mut values,
        ..
    } = pixels;
    for pixel in values.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let image = tiny_skia::Pixmap::from_vec(values, tiny_skia::IntSize::from_wh(width, height)?)?;
    image.encode_png().ok()
}

pub fn viewable(graphic: &Graphic) -> bool {
    matches!(graphic, Graphic::Image(_) | Graphic::Mermaid(_))
}

pub struct Original {
    bytes: Vec<u8>,
    path: Option<PathBuf>,
}

impl Original {
    fn memory(bytes: Vec<u8>) -> Self {
        Self { bytes, path: None }
    }
}

/// Compressed inputs are shared across preview and viewer. Keep one small,
/// document-scoped cache, separate from the pixel cache and its GPU copies.
#[derive(Default)]
pub struct Originals(VecDeque<(Graphic, Arc<Original>)>);

impl Originals {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn get(&self, key: &Graphic) -> Option<Arc<Original>> {
        self.0
            .iter()
            .find(|(graphic, _)| graphic == key)
            .map(|(_, data)| data.clone())
    }

    pub fn insert(&mut self, key: Graphic, data: Arc<Original>) {
        const LIMIT: usize = 24 * 1024 * 1024;
        self.0.retain(|(existing, _)| *existing != key);
        self.0.push_back((key, data));
        while self.0.len() > 8
            || self
                .0
                .iter()
                .map(|(_, data)| data.bytes.len())
                .sum::<usize>()
                > LIMIT
        {
            self.0.pop_front();
        }
    }
}

pub struct Picture {
    pub pixels: Pixels,
    original: Arc<Original>,
    pub extension: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub enum SaveFormat {
    Original,
    Png,
    Html,
}

pub fn save_picture(
    picture: &Picture,
    format: SaveFormat,
    target: &Path,
    stage: impl Fn(&'static str),
) -> Result<(), Failure> {
    let expected = match format {
        SaveFormat::Original => picture.extension,
        SaveFormat::Png => Some("png"),
        SaveFormat::Html => Some("html"),
    };
    let extension = target.extension().and_then(|value| value.to_str());
    let correct_extension = expected.zip(extension).is_some_and(|(expected, actual)| {
        actual.eq_ignore_ascii_case(expected)
            || expected == "jpg" && actual.eq_ignore_ascii_case("jpeg")
            || expected == "tif" && actual.eq_ignore_ascii_case("tiff")
    });
    if !correct_extension
        || picture
            .original
            .path
            .as_ref()
            .is_some_and(|source| target.canonicalize().is_ok_and(|path| path == *source))
    {
        return Err(Failure::at(
            "picture_target",
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    stage("snapshot");
    let existing = match bounded_file_with_limit(target, 160 * 1024 * 1024) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(Failure::at("picture_snapshot", error)),
    };
    stage("encode");
    let bytes = match format {
        SaveFormat::Original => Cow::Borrowed(picture.original.bytes.as_slice()),
        SaveFormat::Html => {
            // Embed decoded pixels only. Never inline untrusted SVG markup,
            // scripts, remote URLs or the absolute source path.
            let png = encode_png(picture.pixels.clone()).ok_or_else(decode_error)?;
            Cow::Owned(format!(r#"<!doctype html><meta charset="utf-8"><title>WIMD</title><style>body{{margin:0;display:grid;min-height:100vh;place-items:center;background:#222}}img{{max-width:100%;height:auto}}</style><img alt="WIMD" src="data:image/png;base64,{}">"#,STANDARD.encode(png)).into_bytes())
        }
        SaveFormat::Png => Cow::Owned(
            encode_png(picture.pixels.clone())
                .ok_or_else(|| Failure::at("picture_encode", io::ErrorKind::InvalidData.into()))?,
        ),
    };
    if bytes.len() > MAX_INPUT {
        return Err(Failure::at(
            "picture_size",
            io::ErrorKind::FileTooLarge.into(),
        ));
    }
    crate::document::replace(target, &bytes, existing.as_deref(), stage)
}

pub struct PreviewImage {
    pub pixels: Pixels,
    pub original: Option<Arc<Original>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Decode {
    Preview,
    Export,
    Viewer,
    Background,
}

pub fn background(path: &Path) -> Result<(Vec<u8>, Pixels), Failure> {
    let bytes = bounded_file_with_limit(path, 16 * 1024 * 1024)
        .map_err(|error| Failure::at("background_read", error))?;
    let loader = Loader::new(None, Path::new("."))?;
    let pixels = loader
        .factory
        .as_ref()
        .and_then(|factory| decode_raster(factory, &bytes, Decode::Background))
        .map(|(pixels, _)| pixels)
        .ok_or_else(|| Failure::at("background_decode", io::ErrorKind::InvalidData.into()))?;
    Ok((bytes, pixels))
}

fn decode_error() -> Failure {
    Failure::at("graphic_decode", io::ErrorKind::InvalidData.into())
}

impl Loader<'_> {
    pub fn load_preview(&self, graphic: &Graphic) -> Result<PreviewImage, Failure> {
        let source = self.read(graphic)?;
        let (image, _) = self.decode(graphic, &source, Decode::Preview)?;
        Ok(PreviewImage {
            pixels: image.pixels,
            original: viewable(graphic).then(|| Arc::new(source)),
        })
    }

    pub fn load_picture(
        &self,
        graphic: &Graphic,
        cached: Option<Arc<Original>>,
        stage: impl Fn(&'static str),
    ) -> Result<Picture, Failure> {
        stage("read");
        let original = match cached {
            Some(data) => data,
            None => Arc::new(self.read(graphic)?),
        };
        stage("decode");
        let (image, extension) = self.decode(graphic, &original, Decode::Viewer)?;
        Ok(Picture {
            pixels: image.pixels,
            original,
            extension,
        })
    }

    pub fn load_clipboard(
        &self,
        graphic: &Graphic,
        cached: Option<Arc<Original>>,
        stage: impl Fn(&'static str),
    ) -> Result<(Pixels, bool), Failure> {
        stage("read");
        let original = match cached {
            Some(data) => data,
            None => Arc::new(self.read(graphic)?),
        };
        stage("decode");
        if let Ok((image, _)) = self.decode(graphic, &original, Decode::Viewer) {
            return Ok((image.pixels, true));
        }
        // The preview can still display a downscaled copy of a raster larger than the viewer limit.
        stage("decode_preview");
        self.decode(graphic, &original, Decode::Preview)
            .map(|(image, _)| (image.pixels, false))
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

    // HTML must be self-contained. Never fetch a URL or embed original SVG markup.
    pub fn offline_png(&self, destination: &str) -> Option<Vec<u8>> {
        if destination.starts_with(['/', '\\'])
            || (Url::parse(destination).is_ok() && !destination.starts_with("data:"))
        {
            return None;
        }
        let original = read_image(self.root, destination).ok()?;
        let (image, _) = self
            .decode(
                &Graphic::Image(destination.into()),
                &original,
                Decode::Export,
            )
            .ok()?;
        encode_png(image.pixels)
    }

    pub fn resolve_for_export(&self, graphic: &Graphic) -> Result<ResolvedGraphic, Failure> {
        self.decode(graphic, &self.read(graphic)?, Decode::Export)
            .map(|(image, _)| image)
    }

    fn read(&self, graphic: &Graphic) -> Result<Original, Failure> {
        match graphic {
            Graphic::Image(destination) => read_image(self.root, destination),
            Graphic::Math { source, display } => {
                bounded_file(&self.engines.math(self.scratch, source, *display)?)
                    .map(Original::memory)
            }
            Graphic::Mermaid(source) => {
                bounded_file(&self.engines.mermaid(self.scratch, source)?).map(Original::memory)
            }
        }
        .map_err(|error| Failure::at("graphic_read", error))
    }

    fn decode(
        &self,
        graphic: &Graphic,
        source: &Original,
        mode: Decode,
    ) -> Result<(ResolvedGraphic, Option<&'static str>), Failure> {
        let bytes = source.bytes.as_slice();
        let xml = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        let result = if xml.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'<') {
            svg(xml, mode, !matches!(graphic, Graphic::Math { .. }))
                .map(|image| (image, Some("svg")))
        } else {
            self.factory
                .as_ref()
                .and_then(|factory| decode_raster(factory, bytes, mode))
                .map(|(pixels, extension)| (ResolvedGraphic { pixels, svg: None }, extension))
        };
        result.ok_or_else(decode_error)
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

fn read_image(root: Option<&Path>, destination: &str) -> io::Result<Original> {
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
            Ok(Original::memory(bytes))
        } else {
            Err(io::ErrorKind::FileTooLarge.into())
        };
    }
    if let Ok(url) = Url::parse(destination) {
        return crate::remote_image::get(&url, MAX_INPUT).map(Original::memory);
    }
    let root = root.ok_or(io::ErrorKind::NotFound)?;
    let local = resolve_relative(root, destination).ok_or(io::ErrorKind::InvalidInput)?;
    let root = root.canonicalize()?;
    let local = local.canonicalize()?;
    if !local.starts_with(root) || !local.is_file() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(Original {
        bytes: bounded_file(&local)?,
        path: Some(local),
    })
}

pub fn resolve_relative(root: &Path, destination: &str) -> Option<PathBuf> {
    let base = Url::from_directory_path(root).ok()?;
    base.join(destination).ok()?.to_file_path().ok()
}

// A fresh name prevents collisions. A stale completion drops the temporary
// file instead of inserting a link into a different document.
pub enum Import {
    File(PathBuf),
    Png(Vec<u8>),
    Dib(Vec<u8>),
}

fn dib_png(data: &[u8]) -> Option<Vec<u8>> {
    let word = |i: usize| Some(u16::from_le_bytes(data.get(i..i + 2)?.try_into().ok()?));
    let int = |i: usize| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?));
    let header = int(0)? as usize;
    let width = int(4)?;
    let signed = int(8)? as i32;
    let height = signed.unsigned_abs();
    let bits = word(14)?;
    let encoding = int(16)?;
    if !matches!(header, 40 | 108 | 124)
        || word(12)? != 1
        || !matches!(bits, 24 | 32)
        || !matches!(encoding, 0 | 3)
        || width == 0
        || height == 0
        || width.max(height) > 8192
        || int(32)? != 0
    {
        return None;
    }
    if encoding == 3
        && (bits != 32 || int(40)? != 0xff0000 || int(44)? != 0xff00 || int(48)? != 0xff)
    {
        return None;
    }
    let alpha = encoding == 3 && header >= 108 && int(52)? == 0xff000000;
    let offset = header + if header == 40 && encoding == 3 { 12 } else { 0 };
    let bpp = usize::from(bits / 8);
    let stride = (width as usize * bpp).next_multiple_of(4);
    let rows = data.get(offset..offset + stride * height as usize)?;
    let mut values = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let i = if signed < 0 { y } else { height - 1 - y } as usize * stride;
        for p in rows[i..i + width as usize * bpp].chunks_exact(bpp) {
            let a = if alpha { p[3] } else { 255 };
            values.extend(
                p[..3]
                    .iter()
                    .map(|c| ((u16::from(*c) * u16::from(a) + 127) / 255) as u8),
            );
            values.push(a);
        }
    }
    encode_png(Pixels {
        width,
        height,
        values,
        natural_width: width as f32,
        natural_height: height as f32,
    })
}

pub fn import_image(
    doc: &Path,
    input: Import,
    folder: &str,
) -> io::Result<(tempfile::TempPath, String)> {
    use std::io::Write;
    let (source, bytes) = match input {
        Import::File(path) => {
            let bytes = bounded_file(&path)?;
            (path, bytes)
        }
        Import::Png(bytes) if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => {
            (PathBuf::from("截图"), bytes)
        }
        Import::Dib(data) => (
            PathBuf::from("截图"),
            dib_png(&data).ok_or(io::ErrorKind::InvalidData)?,
        ),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    if bytes.len() > MAX_INPUT {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    // Verify the actual format and pixel bounds before creating a file.
    let xml = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    let ext = if xml.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'<') {
        if usvg::Tree::from_data(xml, &usvg::Options::default()).is_err() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        "svg"
    } else {
        let loader = Loader::new(None, Path::new(".")).map_err(|_| io::ErrorKind::Unsupported)?;
        loader
            .factory
            .as_ref()
            .and_then(|factory| decode_raster(factory, &bytes, Decode::Viewer))
            .and_then(|(_, ext)| ext)
            .ok_or(io::ErrorKind::InvalidData)?
    };
    let root = doc
        .parent()
        .ok_or(io::ErrorKind::InvalidInput)?
        .canonicalize()?;
    use std::os::windows::fs::MetadataExt;
    let folder = crate::navigation::relative_folder(folder).ok_or(io::ErrorKind::InvalidInput)?;
    let mut dir = root.clone();
    for part in folder.split('/') {
        dir.push(part);
        if let Err(e) = std::fs::create_dir(&dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        if dir.symlink_metadata()?.file_attributes() & 0x400 != 0 || dir.canonicalize()? != dir {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    let mut out = tempfile::Builder::new()
        .prefix("image-")
        .suffix(&format!(".{ext}"))
        .tempfile_in(dir)?;
    out.write_all(&bytes)?;
    out.as_file().sync_all()?;
    let alt = source
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    let name = out.path().file_name().unwrap().to_string_lossy();
    let encoded = folder
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('#', "%23")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('&', "%26");
    let text = format!("![{alt}](./{encoded}/{name})");
    Ok((out.into_temp_path(), text))
}

fn bounded_file(path: &Path) -> io::Result<Vec<u8>> {
    bounded_file_with_limit(path, MAX_INPUT)
}

fn bounded_file_with_limit(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let input = File::open(path)?;
    if input.metadata()?.len() > limit as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let mut bytes = Vec::new();
    input.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        Err(io::ErrorKind::FileTooLarge.into())
    } else {
        Ok(bytes)
    }
}

fn svg(bytes: &[u8], mode: Decode, resolve_system_fonts: bool) -> Option<ResolvedGraphic> {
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
    let dimension = if mode == Decode::Viewer {
        4096.0
    } else {
        1600.0
    };
    let scale = (dimension / width.max(height)).min(2.0);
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
        svg: (mode == Decode::Export)
            .then(|| tree.to_string(&usvg::WriteOptions::default()).into_bytes()),
    })
}

fn decode_raster(
    factory: &IWICImagingFactory,
    bytes: &[u8],
    mode: Decode,
) -> Option<(Pixels, Option<&'static str>)> {
    unsafe {
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let extension = if mode == Decode::Viewer {
            let container = decoder.GetContainerFormat().ok()?;
            [
                (GUID_ContainerFormatPng, "png"),
                (GUID_ContainerFormatJpeg, "jpg"),
                (GUID_ContainerFormatGif, "gif"),
                (GUID_ContainerFormatBmp, "bmp"),
                (GUID_ContainerFormatTiff, "tif"),
                (GUID_ContainerFormatIco, "ico"),
                (GUID_ContainerFormatWebp, "webp"),
            ]
            .into_iter()
            .find_map(|(format, extension)| (format == container).then_some(extension))
        } else {
            None
        };
        let frame = decoder.GetFrame(0).ok()?;
        let mut width = 0;
        let mut height = 0;
        frame.GetSize(&mut width, &mut height).ok()?;
        // Cap dimensions before WIC expands a compressed image. Smaller
        // decoded copies are sufficient for the prototype's visible panes.
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 64 * 1024 * 1024 {
            return None;
        }
        let ratio = if mode == Decode::Viewer {
            if width.max(height) > 8192 || u64::from(width) * u64::from(height) > 32 * 1024 * 1024 {
                return None;
            }
            1.0
        } else {
            let limit = if mode == Decode::Background {
                1920.0
            } else {
                1280.0
            };
            (limit / f64::from(width.max(height))).min(1.0)
        };
        let (source, width, height): (IWICBitmapSource, _, _) = if ratio < 1.0 {
            let width = (f64::from(width) * ratio).max(1.0) as u32;
            let height = (f64::from(height) * ratio).max(1.0) as u32;
            let scaler = factory.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&frame, width, height, WICBitmapInterpolationModeFant)
                .ok()?;
            (scaler.into(), width, height)
        } else {
            (frame.into(), width, height)
        };
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &source,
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
        Some((
            Pixels {
                width,
                height,
                values,
                natural_width: width as f32,
                natural_height: height as f32,
            },
            extension,
        ))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_dib_folder_and_stale_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let doc = tmp.path().join("a.md");
        let dib = crate::preview_actions::picture_dib(Pixels {
            width: 1,
            height: 1,
            values: vec![1, 2, 3, 255],
            natural_width: 1.,
            natural_height: 1.,
        });
        assert!(dib_png(&dib[..124]).is_none());
        let (file, link) = import_image(&doc, Import::Dib(dib), "./素材/图 #1").unwrap();
        assert!(link.starts_with("![截图](./素材/图%20%231/"));
        let path = file.to_path_buf();
        assert!(path.is_file());
        let bytes = std::fs::read(&path).unwrap();
        assert!(import_image(&doc, Import::Png(bytes.clone()), "../bad").is_err());
        let (second, _) = import_image(&doc, Import::Png(bytes), "img").unwrap();
        assert!(second.is_file());
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn picture_save_protects_source_and_changed_destination() {
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("source.png");
        let target = work.path().join("copy.png");
        let png = encode_png(Pixels {
            width: 1,
            height: 1,
            values: vec![0, 0, 255, 255],
            natural_width: 1.0,
            natural_height: 1.0,
        })
        .unwrap();
        std::fs::write(&source, &png).unwrap();
        let loader = Loader::new(Some(work.path()), work.path()).unwrap();
        let picture = loader
            .load_picture(&Graphic::Image("source.png".into()), None, |_| {})
            .unwrap();
        let html = work.path().join("test.html");
        save_picture(&picture, SaveFormat::Html, &html, |_| {}).unwrap();
        let body = std::fs::read_to_string(&html).unwrap();
        assert!(body.contains(&format!("data:image/png;base64,{}", STANDARD.encode(&png))));
        assert!(!body.contains("source.png"));
        std::fs::remove_file(html).unwrap();
        let denied = save_picture(&picture, SaveFormat::Png, &source, |_| {}).unwrap_err();
        assert_eq!(denied.phase, "picture_target");

        std::fs::write(&target, b"original destination").unwrap();
        let conflict = save_picture(&picture, SaveFormat::Original, &target, |phase| {
            if phase == "write" {
                std::fs::write(&target, b"updated destination").unwrap();
            }
        })
        .unwrap_err();
        assert!(conflict.conflict());
        assert_eq!(std::fs::read(&source).unwrap(), png);
        assert_eq!(std::fs::read(&target).unwrap(), b"updated destination");
        assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 2);
    }
}
