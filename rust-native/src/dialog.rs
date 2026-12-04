use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use windows::{
    Win32::{Foundation::HWND, UI::Controls::Dialogs::*},
    core::{PCWSTR, PWSTR, w},
};

pub fn file(owner: HWND, save: bool, log_file: bool) -> Result<Option<PathBuf>, u32> {
    let mut buffer = vec![0_u16; 32_768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: if log_file {
            w!("诊断日志 (*.jsonl)\0*.jsonl\0\0")
        } else {
            w!("Markdown 文件 (*.md;*.markdown)\0*.md;*.markdown\0所有文件 (*.*)\0*.*\0\0")
        },
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        lpstrDefExt: if log_file { w!("jsonl") } else { w!("md") },
        lpstrTitle: if log_file {
            w!("导出本次诊断日志")
        } else {
            PCWSTR::null()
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
