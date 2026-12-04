#![windows_subsystem = "windows"]

mod diagnostics;
mod markdown;
mod preview;
mod worker;

use std::{cell::RefCell, ffi::OsStr, os::windows::ffi::OsStrExt, path::PathBuf, time::Instant};

use diagnostics::Diagnostics;
use markdown::Block;
use preview::Preview;
use serde_json::json;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{Direct2D::Common::D2D_SIZE_U, Gdi::*},
        System::LibraryLoader::{
            GetModuleHandleW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            LoadLibraryExW,
        },
        UI::{HiDpi::*, Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
    },
    core::{Error, PCWSTR, Result, w},
};
use worker::{Response, Worker};

const WORK_READY: u32 = WM_APP + 1;
const STARTED: u32 = WM_APP + 2;
const PARSE_TIMER: usize = 1;

// Stable Scintilla message values from the pinned release's Scintilla.iface.
const SCI_SETTEXT: u32 = 2181;
const SCI_GETTEXT: u32 = 2182;
const SCI_GETTEXTLENGTH: u32 = 2183;
const SCI_SETCODEPAGE: u32 = 2037;
const SCI_SETMARGINTYPEN: u32 = 2240;
const SCI_SETMARGINWIDTHN: u32 = 2242;
const SCI_STYLESETFORE: u32 = 2051;
const SCI_STYLESETSIZE: u32 = 2055;
const SCI_STYLESETFONT: u32 = 2056;
const SCI_STYLECLEARALL: u32 = 2050;
const SCI_SETWRAPMODE: u32 = 2268;
const SCI_SETTECHNOLOGY: u32 = 2630;
const SCI_SETIMEINTERACTION: u32 = 2678;
const SCI_EMPTYUNDOBUFFER: u32 = 2175;
const SCI_SETMARGINS: u32 = 2252;
const SCEN_CHANGE: usize = 768;
const STYLE_DEFAULT: usize = 32;
const STYLE_LINENUMBER: usize = 33;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

struct App {
    editor: HWND,
    preview: HWND,
    left_label: HWND,
    right_label: HWND,
    diagnostics: Diagnostics,
    worker: Worker,
    renderer: Preview,
    blocks: Vec<Block>,
    preview_start: usize,
    revision: u64,
    painted_revision: Option<u64>,
    applied_revision: Option<u64>,
    setting_text: bool,
}

fn main() {
    let entry = Instant::now();
    let mut args = std::env::args_os().skip(1);
    let mut log = None;
    let mut document = None;
    while let Some(arg) = args.next() {
        if arg == OsStr::new("--log") {
            log = args.next().map(PathBuf::from);
        } else {
            document = Some(PathBuf::from(arg));
        }
    }
    let diagnostics = Diagnostics::new(entry, log.as_deref());
    if let Err(error) = unsafe { run(diagnostics, document) } {
        if let Some(log) = log {
            let diagnostic =
                Diagnostics::new(entry, Some(&log.with_extension("startup-error.jsonl")));
            diagnostic.event("startup_error", json!({"hresult": error.code().0}));
            // This error path has no live window. Give the writer a bounded
            // chance to disclose why the sample could not open.
            std::thread::sleep(std::time::Duration::from_millis(100));
        } else {
            unsafe {
                let _ = MessageBoxW(
                    None,
                    w!("无法启动原生样机。请检查 Scintilla.dll 是否与程序位于同一目录。"),
                    w!("WIMD 原生样机"),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
        std::process::exit(1);
    }
}

unsafe fn run(diagnostics: Diagnostics, document: Option<PathBuf>) -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        let executable = std::env::current_exe().map_err(Error::from)?;
        let dll = executable.with_file_name("Scintilla.dll");
        let dll: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
        // Keep this module loaded for the life of the control class. Only the
        // exact app-local library and trusted system dependencies are searched.
        let _scintilla = LoadLibraryExW(
            PCWSTR(dll.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )?;
        diagnostics.event("editor_library_loaded", json!({}));
        let module = GetModuleHandleW(None)?;
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        let host_class = w!("WimdNativeProbe");
        let preview_class = w!("WimdNativeProbePreview");
        let classes: [(PCWSTR, WNDPROC); 2] = [
            (host_class, Some(main_proc)),
            (preview_class, Some(preview_proc)),
        ];
        for (class, proc) in classes {
            let registered = RegisterClassW(&WNDCLASSW {
                lpfnWndProc: proc,
                hInstance: module.into(),
                hCursor: cursor,
                hbrBackground: GetSysColorBrush(COLOR_WINDOW),
                lpszClassName: class,
                ..Default::default()
            });
            if registered == 0 {
                return Err(Error::from_thread());
            }
        }
        let host = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            host_class,
            w!("WIMD 原生样机"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1100,
            730,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        let child = |class, title, flags| {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                title,
                WS_CHILD | WS_VISIBLE | flags,
                0,
                0,
                0,
                0,
                Some(host),
                None,
                Some(module.into()),
                None,
            )
        };
        let editor = child(
            w!("Scintilla"),
            w!("Markdown 源文"),
            WS_TABSTOP | WS_VSCROLL,
        )?;
        let preview = child(preview_class, w!("实时预览"), WS_TABSTOP)?;
        let left_label = child(w!("STATIC"), w!("Markdown 源文"), WINDOW_STYLE::default())?;
        let right_label = child(w!("STATIC"), w!("实时预览"), WINDOW_STYLE::default())?;
        let font = GetStockObject(DEFAULT_GUI_FONT);
        for label in [left_label, right_label] {
            SendMessageW(
                label,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(0)),
            );
        }
        configure_editor(editor);
        diagnostics.event("editor_configured", json!({}));
        let worker = Worker::new(host, document);
        let _ = ShowWindow(host, SW_SHOWNORMAL);
        diagnostics.event("window_shown", json!({}));
        let renderer = Preview::new()?;
        diagnostics.event("preview_backend_ready", json!({}));
        APP.with_borrow_mut(|slot| {
            *slot = Some(App {
                editor,
                preview,
                left_label,
                right_label,
                diagnostics,
                worker,
                renderer,
                blocks: Vec::new(),
                preview_start: 0,
                revision: 0,
                painted_revision: None,
                applied_revision: None,
                setting_text: false,
            })
        });
        layout(host);
        let _ = SetFocus(Some(editor));
        PostMessageW(Some(host), STARTED, WPARAM(0), LPARAM(0))?;
        let mut message = MSG::default();
        loop {
            match GetMessageW(&mut message, None, 0, 0).0 {
                -1 => return Err(Error::from_thread()),
                0 => break,
                _ => {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
        APP.with_borrow_mut(|slot| {
            slot.take();
        });
        Ok(())
    }
}

unsafe fn configure_editor(editor: HWND) {
    unsafe {
        call(editor, SCI_SETTECHNOLOGY, 1, 0);
        call(editor, SCI_SETCODEPAGE, 65001, 0);
        call(editor, SCI_SETIMEINTERACTION, 1, 0);
        call(
            editor,
            SCI_STYLESETFONT,
            STYLE_DEFAULT,
            c"Consolas".as_ptr() as isize,
        );
        call(editor, SCI_STYLESETSIZE, STYLE_DEFAULT, 12);
        call(editor, SCI_STYLESETFORE, STYLE_DEFAULT, 0x382819);
        call(editor, SCI_STYLECLEARALL, 0, 0);
        call(editor, SCI_STYLESETFORE, STYLE_LINENUMBER, 0x817565);
        call(editor, SCI_SETMARGINS, 1, 0);
        call(editor, SCI_SETMARGINTYPEN, 0, 1);
        call(editor, SCI_SETMARGINWIDTHN, 0, 45);
        call(editor, SCI_SETWRAPMODE, 1, 0);
    }
}

unsafe fn call(window: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

fn layout(window: HWND) {
    let handles = APP.with_borrow(|slot| {
        slot.as_ref()
            .map(|app| (app.editor, app.preview, app.left_label, app.right_label))
    });
    if let Some((editor, preview, left_label, right_label)) = handles {
        unsafe {
            let mut size = RECT::default();
            if GetClientRect(window, &mut size).is_err() {
                return;
            }
            let dpi = GetDpiForWindow(window).max(96) as i32;
            let scale = |value| value * dpi / 96;
            let mid = size.right / 2;
            let top = scale(34);
            let _ = MoveWindow(
                left_label,
                scale(12),
                scale(10),
                (mid - scale(12)).max(0),
                scale(22),
                true,
            );
            let _ = MoveWindow(
                right_label,
                mid + scale(12),
                scale(10),
                (size.right - mid).max(0),
                scale(22),
                true,
            );
            let _ = MoveWindow(
                editor,
                0,
                top,
                (mid - 1).max(0),
                (size.bottom - top).max(0),
                true,
            );
            let _ = MoveWindow(
                preview,
                mid + 1,
                top,
                (size.right - mid - 1).max(0),
                (size.bottom - top).max(0),
                true,
            );
        }
    }
}

unsafe extern "system" fn main_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_SIZE => layout(window),
            WM_DPICHANGED => {
                let rect = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    window,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                layout(window);
            }
            WM_COMMAND if (wparam.0 >> 16) & 0xffff == SCEN_CHANGE => {
                let changed = APP.with_borrow_mut(|slot| {
                    let Some(app) = slot.as_mut() else {
                        return false;
                    };
                    if app.setting_text || lparam.0 != app.editor.0 as isize {
                        return false;
                    }
                    app.revision += 1;
                    true
                });
                if changed {
                    SetTimer(Some(window), PARSE_TIMER, 85, None);
                }
            }
            WM_TIMER if wparam.0 == PARSE_TIMER => {
                let _ = KillTimer(Some(window), PARSE_TIMER);
                submit_editor();
            }
            WORK_READY => receive_work(),
            STARTED => APP.with_borrow(|slot| {
                if let Some(app) = slot.as_ref() {
                    app.diagnostics.event("input_message_loop_ready", json!({}));
                }
            }),
            WM_DESTROY => {
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

fn submit_editor() {
    let requested = APP.with_borrow(|slot| slot.as_ref().map(|app| (app.editor, app.revision)));
    if let Some((editor, revision)) = requested {
        let text = unsafe {
            let length = call(editor, SCI_GETTEXTLENGTH, 0, 0).max(0) as usize;
            let mut buffer = vec![0_u8; length + 1];
            call(
                editor,
                SCI_GETTEXT,
                buffer.len(),
                buffer.as_mut_ptr() as isize,
            );
            buffer.truncate(length);
            String::from_utf8_lossy(&buffer).into_owned()
        };
        APP.with_borrow(|slot| {
            if let Some(app) = slot.as_ref() {
                app.diagnostics.event(
                    "preview_requested",
                    json!({"revision": revision, "bytes": text.len()}),
                );
                app.worker.submit(revision, text);
            }
        });
    }
}

fn receive_work() {
    loop {
        let result = APP.with_borrow(|slot| {
            slot.as_ref()
                .and_then(|app| app.worker.receiver.try_recv().ok())
        });
        match result {
            Some(Response::Loaded(Ok(text))) => {
                let target = APP.with_borrow_mut(|slot| {
                    let app = slot.as_mut()?;
                    if app.revision != 0 {
                        return None;
                    }
                    app.setting_text = true;
                    app.revision = 1;
                    Some(app.editor)
                });
                if let Some(target) = target {
                    let value = text.replace('\0', "\u{fffd}");
                    let value =
                        std::ffi::CString::new(value).expect("NUL characters were replaced");
                    unsafe {
                        call(target, SCI_SETTEXT, 0, value.as_ptr() as isize);
                        call(target, SCI_EMPTYUNDOBUFFER, 0, 0);
                    }
                    APP.with_borrow_mut(|slot| {
                        if let Some(app) = slot.as_mut() {
                            app.setting_text = false;
                            app.diagnostics.event("editor_document_applied", json!({}));
                        }
                    });
                    submit_editor();
                }
            }
            Some(Response::Loaded(Err(error))) => {
                let target = APP.with_borrow(|slot| {
                    slot.as_ref().map(|app| {
                        app.diagnostics.event(
                            "document_read_failed",
                            json!({"os_error": error.raw_os_error()}),
                        );
                        app.right_label
                    })
                });
                if let Some(label) = target {
                    unsafe {
                        let _ = SetWindowTextW(label, w!("无法打开文档"));
                    }
                }
            }
            Some(Response::Parsed {
                revision,
                blocks,
                elapsed_ms,
            }) => {
                let target = APP.with_borrow_mut(|slot| {
                    let app = slot.as_mut()?;
                    if app.revision != revision {
                        app.diagnostics.event("preview_superseded", json!({"revision": revision}));
                        return None;
                    }
                    app.preview_start = app.preview_start.min(blocks.len().saturating_sub(1));
                    app.diagnostics.event("markdown_parsed", json!({"revision": revision, "blocks": blocks.len(), "parse_ms": elapsed_ms}));
                    app.applied_revision = Some(revision);
                    app.blocks = blocks;
                    Some(app.preview)
                });
                if let Some(target) = target {
                    unsafe {
                        let _ = InvalidateRect(Some(target), None, false);
                    }
                }
            }
            None => return,
        }
    }
}

unsafe extern "system" fn preview_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_SIZE => {
                APP.with_borrow_mut(|slot| {
                    if let Some(app) = slot.as_mut() {
                        app.renderer.resize();
                    }
                });
                let _ = InvalidateRect(Some(window), None, false);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let _ = BeginPaint(window, &mut paint);
                let mut area = RECT::default();
                if GetClientRect(window, &mut area).is_ok() {
                    let size = D2D_SIZE_U {
                        width: area.right.max(0) as u32,
                        height: area.bottom.max(0) as u32,
                    };
                    let dpi = GetDpiForWindow(window).max(96) as f32;
                    APP.with_borrow_mut(|slot| {
                        if let Some(app) = slot.as_mut() {
                            let started = Instant::now();
                            match app.renderer.draw(
                                window,
                                size,
                                dpi,
                                &app.blocks,
                                app.preview_start,
                            ) {
                                Ok(drawn)
                                    if drawn > 0
                                        && app.painted_revision != app.applied_revision =>
                                {
                                    app.painted_revision = app.applied_revision;
                                    app.diagnostics.event(
                                        "preview_first_draw",
                                        json!({
                                            "revision": app.applied_revision, "blocks_drawn": drawn,
                                            "draw_ms": started.elapsed().as_secs_f64() * 1000.0,
                                        }),
                                    );
                                }
                                Err(error) => app.diagnostics.event(
                                    "preview_draw_failed",
                                    json!({"hresult": error.code().0}),
                                ),
                                _ => {}
                            }
                        }
                    });
                }
                let _ = EndPaint(window, &paint);
            }
            WM_MOUSEWHEEL => {
                let delta = (wparam.0 >> 16) as i16;
                APP.with_borrow_mut(|slot| {
                    if let Some(app) = slot.as_mut() {
                        let step = 3 * ((delta as i32).unsigned_abs() as usize / 120).max(1);
                        app.preview_start = if delta > 0 {
                            app.preview_start.saturating_sub(step)
                        } else {
                            (app.preview_start + step).min(app.blocks.len().saturating_sub(1))
                        };
                    }
                });
                let _ = InvalidateRect(Some(window), None, false);
            }
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}
