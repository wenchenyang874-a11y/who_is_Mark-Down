use std::{ffi::OsStr, iter, ptr};

use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HWND},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_UNICODETEXT,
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
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, size_of_val(data.as_slice()))?;
        let result = (|| {
            let buffer = GlobalLock(memory).cast::<u16>();
            if buffer.is_null() {
                return Err(Error::from_thread());
            }
            ptr::copy_nonoverlapping(data.as_ptr(), buffer, data.len());
            // Unlocking the last lock may return FALSE when it succeeds.
            let _ = GlobalUnlock(memory);
            OpenClipboard(Some(owner))?;
            let transfer = EmptyClipboard().and_then(|()| {
                SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0)))
            });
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
