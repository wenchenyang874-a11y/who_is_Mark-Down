use std::{
    fs::File,
    io::Read,
    path::{Component, Path},
};

use windows::Win32::{
    Graphics::Imaging::*,
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
};

pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub values: Vec<u8>,
}

pub fn load_batch(root: &Path, items: Vec<String>) -> Vec<(String, Option<Pixels>)> {
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let factory: Option<IWICImagingFactory> = if initialized {
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() }
    } else {
        None
    };
    let decoded = items
        .into_iter()
        .map(|key| {
            let pixels = factory
                .as_ref()
                .and_then(|factory| decode(factory, root, &key));
            (key, pixels)
        })
        .collect();
    drop(factory);
    if initialized {
        unsafe {
            CoUninitialize();
        }
    }
    decoded
}

/// The host grants access only to images relative to the open document. Use
/// bounded byte and pixel reads and keep decoders on the background thread.
fn decode(factory: &IWICImagingFactory, root: &Path, destination: &str) -> Option<Pixels> {
    let text = decode_uri(destination)?;
    if text.contains(['\0', ':']) {
        return None;
    }
    let relative = Path::new(&text);
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let path = root.join(relative).canonicalize().ok()?;
    if !path.starts_with(root) || !path.is_file() {
        return None;
    }

    const MAX_INPUT: u64 = 32 * 1024 * 1024;
    let input = File::open(path).ok()?;
    if input.metadata().ok()?.len() > MAX_INPUT {
        return None;
    }
    let mut bytes = Vec::new();
    input.take(MAX_INPUT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_INPUT {
        return None;
    }

    unsafe {
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(&bytes).ok()?;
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
        })
    }
}

fn decode_uri(value: &str) -> Option<String> {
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
    String::from_utf8(decoded).ok()
}
