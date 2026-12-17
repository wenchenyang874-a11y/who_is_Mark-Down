use std::{ffi::OsStr, iter, ptr};

use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HWND},
        Graphics::Gdi::{BI_BITFIELDS, BITMAPV5HEADER, LCS_GM_IMAGES},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::{CF_DIBV5, CF_UNICODETEXT},
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{Error, PCWSTR, Result, w},
};

pub const CODE_COPY_LIMIT: usize = 4 * 1024 * 1024;

pub fn copy_text(owner: HWND, text: &str) -> Result<()> {
    let data: Vec<_> = text
        .encode_utf16()
        .map(|unit| if unit == 0 { 0xfffd } else { unit })
        .chain(iter::once(0))
        .collect();
    let bytes =
        unsafe { std::slice::from_raw_parts(data.as_ptr().cast(), size_of_val(data.as_slice())) };
    put_clipboard(owner, u32::from(CF_UNICODETEXT.0), bytes)
}

pub fn picture_dib(mut pixels: crate::images::Pixels) -> Vec<u8> {
    let header = BITMAPV5HEADER {
        bV5Size: size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: pixels.width as i32,
        bV5Height: -(pixels.height as i32),
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: pixels.values.len() as u32,
        bV5RedMask: 0x00ff_0000,
        bV5GreenMask: 0x0000_ff00,
        bV5BlueMask: 0x0000_00ff,
        bV5AlphaMask: 0xff00_0000,
        bV5CSType: u32::from_be_bytes(*b"sRGB"),
        bV5Intent: LCS_GM_IMAGES as u32,
        ..Default::default()
    };
    let mut dib = Vec::with_capacity(size_of::<BITMAPV5HEADER>() + pixels.values.len());
    // BITMAPV5HEADER has a packed 124-byte representation and no padding.
    const _: () = assert!(size_of::<BITMAPV5HEADER>() == 124);
    let header_bytes =
        unsafe { std::slice::from_raw_parts((&raw const header).cast(), size_of_val(&header)) };
    dib.extend_from_slice(header_bytes);
    for pixel in pixels.values.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    dib.append(&mut pixels.values);
    dib
}

pub fn copy_picture(owner: HWND, dib: &[u8]) -> Result<()> {
    put_clipboard(owner, u32::from(CF_DIBV5.0), dib)
}

fn put_clipboard(owner: HWND, format: u32, bytes: &[u8]) -> Result<()> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let result = (|| {
            let buffer = GlobalLock(memory).cast::<u8>();
            if buffer.is_null() {
                return Err(Error::from_thread());
            }
            ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, bytes.len());
            // Unlocking the last lock may return FALSE when it succeeds.
            let _ = GlobalUnlock(memory);
            OpenClipboard(Some(owner))?;
            let transfer =
                EmptyClipboard().and_then(|()| SetClipboardData(format, Some(HANDLE(memory.0))));
            let _ = CloseClipboard();
            transfer.map(|_| ())
        })();
        if result.is_err() {
            let _ = GlobalFree(Some(memory));
        }
        result
    }
}

/// WIMD delegates user-activated absolute URLs to their Windows handler.
pub fn external_uri(destination: &str) -> Option<&str> {
    let destination = destination.trim();
    let (scheme, body) = destination.split_once(':')?;
    let mut chars = scheme.bytes();
    if !chars.next()?.is_ascii_alphabetic()
        || !chars.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        || scheme.eq_ignore_ascii_case("javascript")
        || scheme.eq_ignore_ascii_case("vbscript")
        || body.is_empty()
        || destination.chars().any(char::is_control)
    {
        return None;
    }
    Some(destination)
}

pub fn launch_link(owner: HWND, uri: &str) -> std::result::Result<(), isize> {
    let address = crate::wide(OsStr::new(uri));
    let result = unsafe {
        ShellExecuteW(
            Some(owner),
            w!("open"),
            PCWSTR(address.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    }
    .0 as isize;
    if result > 32 { Ok(()) } else { Err(result) }
}

// Copy the owned bytes before closing the clipboard. Decoding, validating
// and writing all happen on the import worker, never under the clipboard lock.
pub fn pasted_image(owner: HWND) -> Option<crate::images::Import> {
    use crate::images::Import;
    use windows::Win32::{
        Foundation::HGLOBAL,
        System::{DataExchange::*, Memory::GlobalSize, Ole::CF_DIB},
    };
    unsafe {
        let png = RegisterClipboardFormatW(w!("PNG"));
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0.into()).is_ok() {
            return None;
        }
        let formats = [png, CF_DIBV5.0.into(), CF_DIB.0.into()];
        if !formats
            .iter()
            .any(|f| *f != 0 && IsClipboardFormatAvailable(*f).is_ok())
        {
            return None;
        }
        OpenClipboard(Some(owner)).ok()?;
        let value = formats.into_iter().filter(|id| *id != 0).find_map(|id| {
            let mem = HGLOBAL(GetClipboardData(id).ok()?.0);
            let size = GlobalSize(mem);
            if size == 0 || size > 32 * 1024 * 1024 {
                return None;
            }
            let ptr = GlobalLock(mem).cast::<u8>();
            if ptr.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
            let _ = GlobalUnlock(mem);
            if id == png && !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return None;
            }
            Some(if id == png {
                Import::Png(bytes)
            } else {
                Import::Dib(bytes)
            })
        });
        let _ = CloseClipboard();
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_bitmap_keeps_full_dimensions_top_row_and_straight_alpha() {
        let dib = picture_dib(crate::images::Pixels {
            width: 1,
            height: 2,
            natural_width: 1.0,
            natural_height: 2.0,
            values: vec![0, 32, 128, 128, 44, 55, 66, 255],
        });
        let read = |offset| u32::from_le_bytes(dib[offset..offset + 4].try_into().unwrap());
        assert_eq!(read(0), 124);
        assert_eq!(read(4), 1);
        assert_eq!(read(8) as i32, -2);
        assert_eq!(read(52), 0xff00_0000);
        assert_eq!(&dib[124..], &[0, 64, 255, 128, 44, 55, 66, 255]);
    }
}
