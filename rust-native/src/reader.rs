//! Native read-only Rich Edit control for screen readers and keyboard reading.

use std::ffi::OsStr;

use windows::{
    Win32::{
        Foundation::{ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{COLOR_WINDOW, DEFAULT_GUI_FONT, GetStockObject, HBRUSH},
        System::LibraryLoader::{GetModuleHandleW, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        UI::{
            Controls::RichEdit::{EM_SETTEXTMODE, MSFTEDIT_CLASS, TM_PLAINTEXT},
            Input::KeyboardAndMouse::SetFocus,
            WindowsAndMessaging::*,
        },
    },
    core::{Error, PCWSTR, Result, w},
};

const READER: PCWSTR = w!("WimdAccessiblePreview");
const EDIT: i32 = 201;

pub fn show(owner: HWND, text: &str) -> Result<()> {
    unsafe {
        if GetModuleHandleW(w!("Msftedit.dll")).is_err() {
            LoadLibraryExW(w!("Msftedit.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        }
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: READER,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut _),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            let error = Error::from_thread();
            if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(error);
            }
        }
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            READER,
            w!("WIMD 辅助阅读 · 预览快照"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            800,
            640,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        )?;
        let value = crate::wide(OsStr::new(text));
        let editor = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            MSFTEDIT_CLASS,
            PCWSTR::null(),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32),
            0,
            0,
            1,
            1,
            Some(window),
            Some(HMENU(EDIT as isize as *mut _)),
            Some(instance.into()),
            None,
        );
        let editor = match editor {
            Ok(editor) => editor,
            Err(error) => {
                let _ = DestroyWindow(window);
                return Err(error);
            }
        };
        // Rendered text may include an RTF prefix from a Markdown code block.
        SendMessageW(
            editor,
            EM_SETTEXTMODE,
            Some(WPARAM(TM_PLAINTEXT.0 as usize)),
            Some(LPARAM(0)),
        );
        let font = GetStockObject(DEFAULT_GUI_FONT);
        SendMessageW(
            editor,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(0)),
        );
        if let Err(error) = SetWindowTextW(editor, PCWSTR(value.as_ptr())) {
            let _ = DestroyWindow(window);
            return Err(error);
        }
        resize(window, editor);
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        let _ = SetFocus(Some(editor));
        Ok(())
    }
}

fn resize(window: HWND, editor: HWND) {
    unsafe {
        let mut area = RECT::default();
        if GetClientRect(window, &mut area).is_ok() {
            let _ = MoveWindow(editor, 0, 0, area.right, area.bottom, true);
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_SIZE => {
                if let Ok(editor) = GetDlgItem(Some(window), EDIT) {
                    resize(window, editor);
                }
                LRESULT(0)
            }
            WM_SETFOCUS => {
                if let Ok(editor) = GetDlgItem(Some(window), EDIT) {
                    let _ = SetFocus(Some(editor));
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}
