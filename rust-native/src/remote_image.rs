use std::{
    ffi::{OsStr, c_void},
    io,
};

use url::Url;
use windows::{
    Win32::Networking::WinHttp::*,
    core::{Error, PCWSTR, w},
};

struct Handle(*mut c_void);

impl Handle {
    fn new(value: *mut c_void) -> io::Result<Self> {
        if value.is_null() {
            Err(win32(Error::from_thread()))
        } else {
            Ok(Self(value))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn win32(error: Error) -> io::Error {
    let code = error.code().0;
    io::Error::from_raw_os_error(if code as u32 & 0xffff_0000 == 0x8007_0000 {
        code & 0xffff
    } else {
        code
    })
}

pub fn get(url: &Url, limit: usize) -> io::Result<Vec<u8>> {
    fetch(url, limit, None, &|_| true)
}

pub fn release(url: &Url, limit: usize, progress: &dyn Fn(usize) -> bool) -> io::Result<Vec<u8>> {
    fetch(url, limit, Some(5), progress)
}

fn fetch(
    url: &Url,
    limit: usize,
    hops: Option<usize>,
    progress: &dyn Fn(usize) -> bool,
) -> io::Result<Vec<u8>> {
    if !progress(0) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if hops.is_some() && !crate::update::trusted(url) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    let host = crate::wide(OsStr::new(url.host_str().ok_or_else(invalid)?));
    let port = url.port_or_known_default().ok_or_else(invalid)?;
    let suffix = &url[url::Position::BeforePath..url::Position::AfterQuery];
    let target = crate::wide(OsStr::new(suffix));
    let https = url.scheme() == "https";
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("WIMD/2"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 2000, 3000, 3000, 3000).map_err(win32)?;
        let connection = Handle::new(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            if https {
                WINHTTP_FLAG_SECURE
            } else {
                WINHTTP_OPEN_REQUEST_FLAGS(0)
            },
        ))?;
        let disabled = (WINHTTP_DISABLE_COOKIES
            | WINHTTP_DISABLE_AUTHENTICATION
            | if hops.is_some() {
                WINHTTP_DISABLE_REDIRECTS
            } else {
                0
            })
        .to_le_bytes();
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&disabled),
        )
        .map_err(win32)?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(win32)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(win32)?;
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(std::ptr::from_mut(&mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(win32)?;
        if let Some(left) = hops {
            if left > 0 && matches!(status, 301 | 302 | 303 | 307 | 308) {
                let mut location = [0u16; 4096];
                let mut bytes = size_of_val(&location) as u32;
                WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_LOCATION,
                    PCWSTR::null(),
                    Some(location.as_mut_ptr().cast()),
                    &mut bytes,
                    std::ptr::null_mut(),
                )
                .map_err(win32)?;
                let target =
                    String::from_utf16(&location[..bytes as usize / 2]).map_err(|_| invalid())?;
                let next = url.join(&target).map_err(|_| invalid())?;
                return fetch(&next, limit, Some(left - 1), progress);
            }
            if status != 200 {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        if !(200..300).contains(&status) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let started = std::time::Instant::now();
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 16384];
        loop {
            if started.elapsed()
                > std::time::Duration::from_secs(if hops.is_some() { 180 } else { 10 })
            {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let mut count = 0;
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut count,
            )
            .map_err(win32)?;
            if count == 0 {
                return Ok(bytes);
            }
            if bytes.len() + count as usize > limit {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            if !progress(bytes.len() + count as usize) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            bytes.extend_from_slice(&buffer[..count as usize]);
        }
    }
}
