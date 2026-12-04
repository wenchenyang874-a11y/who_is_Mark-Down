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
