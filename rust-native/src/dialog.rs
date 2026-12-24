use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use windows::{
    Win32::{Foundation::HWND, UI::Controls::Dialogs::*},
    core::{PCWSTR, PWSTR, w},
};

#[derive(Clone, Copy)]
pub enum FileKind {
    Markdown,
    Log,
    Pdf,
    Html,
    Background,
    Image,
    Picture(&'static str),
}

pub fn file(owner: HWND, save: bool, kind: FileKind) -> Result<Option<PathBuf>, u32> {
    let mut buffer = vec![0_u16; 32_768];
    let (picture_filter, picture_extension) = match kind {
        FileKind::Picture(ext) => (
            format!("{} 图片 (*.{ext})\0*.{ext}\0\0", ext.to_ascii_uppercase())
                .encode_utf16()
                .collect::<Vec<_>>(),
            ext.encode_utf16().chain([0]).collect::<Vec<_>>(),
        ),
        _ => (Vec::new(), Vec::new()),
    };
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: match kind {
            FileKind::Log => w!("诊断日志 (*.jsonl)\0*.jsonl\0\0"),
            FileKind::Html => w!("HTML 文件 (*.html)\0*.html\0\0"),
            FileKind::Pdf => w!("PDF 文件 (*.pdf)\0*.pdf\0\0"),
            FileKind::Picture(_) => PCWSTR(picture_filter.as_ptr()),
            FileKind::Image => w!(
                "本地图片 (*.png;*.jpg;*.jpeg;*.gif;*.bmp;*.webp;*.svg)\0*.png;*.jpg;*.jpeg;*.gif;*.bmp;*.webp;*.svg\0\0"
            ),
            FileKind::Background => w!(
                "图片文件 (*.png;*.jpg;*.jpeg;*.bmp;*.webp;*.gif;*.tif;*.tiff)\0*.png;*.jpg;*.jpeg;*.bmp;*.webp;*.gif;*.tif;*.tiff\0\0"
            ),
            FileKind::Markdown => {
                w!("Markdown 文件 (*.md;*.markdown)\0*.md;*.markdown\0所有文件 (*.*)\0*.*\0\0")
            }
        },
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        lpstrDefExt: match kind {
            FileKind::Markdown => w!("md"),
            FileKind::Log => w!("jsonl"),
            FileKind::Html => w!("html"),
            FileKind::Pdf => w!("pdf"),
            FileKind::Picture(_) => PCWSTR(picture_extension.as_ptr()),
            FileKind::Background | FileKind::Image => PCWSTR::null(),
        },
        lpstrTitle: match kind {
            FileKind::Log => w!("导出本次诊断日志"),
            FileKind::Html => w!("导出为 HTML"),
            FileKind::Pdf => w!("导出为 PDF"),
            FileKind::Picture(_) => w!("另存图片"),
            FileKind::Image => w!("插入图片（复制到文档的 img 目录）"),
            FileKind::Background => w!("选择预览背景"),
            FileKind::Markdown => PCWSTR::null(),
        },
        Flags: OFN_NOCHANGEDIR
            | OFN_EXPLORER
            | OFN_PATHMUSTEXIST
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    let selected = unsafe {
        if save {
            GetSaveFileNameW(&mut dialog)
        } else {
            GetOpenFileNameW(&mut dialog)
        }
    };
    if selected.as_bool() {
        let end = buffer
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(buffer.len());
        return Ok(Some(OsString::from_wide(&buffer[..end]).into()));
    }
    let error = unsafe { CommDlgExtendedError() }.0;
    if error == 0 { Ok(None) } else { Err(error) }
}

pub fn folder(owner: HWND) -> windows::core::Result<Option<PathBuf>> {
    use windows::Win32::{System::Com::*, UI::Shell::*};
    // Show runs a nested modal loop. The caller holds no editor/sidebar borrow.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let picker: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            picker.SetOptions(
                picker.GetOptions()?
                    | FOS_PICKFOLDERS
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_NOCHANGEDIR,
            )?;
            picker.SetTitle(w!("打开工作区文件夹"))?;
            match picker.Show(Some(owner)) {
                Ok(()) => (),
                Err(error) if error.code().0 == 0x8007_04c7_u32 as i32 => return Ok(None),
                Err(error) => return Err(error),
            }
            let path = picker.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let value = OsString::from_wide(path.as_wide());
            CoTaskMemFree(Some(path.0.cast()));
            Ok(Some(PathBuf::from(value)))
        })();
        CoUninitialize();
        result
    }
}

// Use the dialog manager for modal keyboard routing (Enter/Escape/Tab).
// The stack buffer remains live until DialogBoxIndirectParamW returns.
pub fn input(owner: HWND, title: &str, initial: &str) -> Option<String> {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    };
    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
        use crate::appearance;
        use windows::Win32::Graphics::Gdi::HDC;
        unsafe {
            match m {
                WM_CTLCOLORDLG => appearance::brush(false).0 as isize,
                WM_CTLCOLOREDIT => appearance::control_color(HDC(w.0 as *mut _), true).0,
                WM_CTLCOLORBTN => appearance::button_background().0,
                WM_DRAWITEM => appearance::paint_button(l).0,
                WM_INITDIALOG => {
                    appearance::window_frame(h);
                    for n in [1, 2] {
                        if let Ok(btn) = GetDlgItem(Some(h), n) {
                            appearance::initialize_child(btn, appearance::BUTTON);
                        }
                    }
                    SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
                    let _ = SetDlgItemTextW(h, 100, PCWSTR(l.0 as *const u16));
                    SendDlgItemMessageW(h, 100, 0xc5, WPARAM(255), LPARAM(0));
                    1
                }
                WM_COMMAND if matches!(w.0 & 65535, 1 | 2) => {
                    let id = w.0 & 65535;
                    if id == 1 {
                        let buf = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut u16;
                        GetDlgItemTextW(h, 100, std::slice::from_raw_parts_mut(buf, 256));
                    }
                    let _ = EndDialog(h, id as isize);
                    1
                }
                _ => 0,
            }
        }
    }
    // Standard DLGTEMPLATE followed by DWORD-aligned DLGITEMTEMPLATEs.
    let mut t: Vec<u16> = vec![0x08c0, 0x80c8, 0, 0, 3, 0, 0, 242, 59, 0, 0];
    t.extend(title.encode_utf16().chain([0, 9]));
    t.extend("Microsoft YaHei UI".encode_utf16().chain([0]));
    for (x, y, width, id, class, flags, label) in [
        (9, 9, 224, 100, 0x81, 0x0080, ""),
        (123, 34, 52, 1, 0x80, 11, "确定"),
        (181, 34, 52, 2, 0x80, 11, "取消"),
    ] {
        if !t.len().is_multiple_of(2) {
            t.push(0);
        }
        t.extend([
            flags,
            if id == 100 { 0x5081 } else { 0x5001 },
            0,
            0,
            x,
            y,
            width,
            16,
            id,
            0xffff,
            class,
        ]);
        t.extend(label.encode_utf16().chain([0, 0]));
    }
    let mut data = vec![0u32; t.len().div_ceil(2)];
    unsafe {
        std::ptr::copy_nonoverlapping(t.as_ptr(), data.as_mut_ptr().cast(), t.len());
    }
    let mut buf = [0u16; 256];
    for (unit, c) in buf[..255].iter_mut().zip(initial.encode_utf16()) {
        *unit = c;
    }
    let result = unsafe {
        DialogBoxIndirectParamW(
            None,
            data.as_ptr().cast(),
            Some(owner),
            Some(proc),
            LPARAM(buf.as_mut_ptr() as isize),
        )
    };
    (result == 1)
        .then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|v| *v == 0).unwrap_or(255)]))
}
