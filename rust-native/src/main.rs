#![windows_subsystem = "windows"]
#![deny(clippy::disallowed_methods)]

mod app;
mod html_export;
mod productivity;
mod quick_open;
mod table_edit;
use productivity::*;
mod appearance;
mod appearance_fields;
mod appearance_window;
mod background;
mod button_motion;
mod caption;
mod chrome;
mod chrome_paint;
mod command_menu;
mod diagnostics;
mod dialog;
mod document;
mod draft;
mod editing;
mod editor;
mod engines;
mod find_bar;
mod fonts;
mod footer;
mod format_bar;
mod images;
mod keys;
mod math_spacing;
mod migration;
mod navigation;
mod pdf;
mod placement;
mod preview;
mod preview_actions;
mod preview_assets;
mod preview_selection;
mod reader;
mod remote_image;
mod repaint;
mod restart;
mod scrollbar;
mod search;
mod settings;
mod sidebar;
mod source_style;
mod theme_frame;
use theme_frame::motion;
mod update;
mod viewer;
mod wallpaper;
mod worker;

use app::{APP, App, Intent};
use diagnostics::Diagnostics;
use preview::Preview;
use serde_json::json;
use settings::{Mode, Settings, SidebarMode};
use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::PathBuf, time::Instant};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{Direct2D::Common::D2D_SIZE_U, Gdi::*},
        System::LibraryLoader::{
            GetModuleHandleW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            LoadLibraryExW,
        },
        UI::{
            Controls::{
                DRAWITEMSTRUCT, ICC_TREEVIEW_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
                NM_CUSTOMDRAW, NMHDR, TVS_DISABLEDRAGDROP, TVS_HASBUTTONS, TVS_HASLINES,
                TVS_LINESATROOT, TVS_NOHSCROLL, TVS_NOTOOLTIPS, TVS_SHOWSELALWAYS, WC_TREEVIEWW,
                WM_MOUSELEAVE,
            },
            HiDpi::*,
            Input::KeyboardAndMouse::{
                GetCapture, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE,
                TRACKMOUSEEVENT, TrackMouseEvent,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{Error, PCWSTR, Result, w},
};

const WORK_READY: u32 = WM_APP + 1;
const STARTED: u32 = WM_APP + 2;
const STARTUP_UPDATE: u32 = WM_APP + 4;
const HEARTBEAT: u32 = WM_APP + 3;
const PARSE_TIMER: usize = 1;
const CLOSE_TIMER: usize = 2;
const FIRST_FRAME_TIMER: usize = 4;
const NEW: usize = 101;
const OPEN: usize = 102;
const SAVE: usize = 103;
const SAVE_AS: usize = 104;
const QUIT: usize = 105;
const NEW_WINDOW: usize = 106;
const WORKSPACE: usize = 107;
const RELOAD: usize = 108;
const EXPORT_PDF: usize = 109;
const CANCEL_PDF: usize = 110;
const CYCLE: usize = 120;
const SPLIT: usize = 121;
const EDITOR: usize = 122;
const PREVIEW: usize = 123;
const NARROW_EDITOR: usize = 124;
const NARROW_PREVIEW: usize = 125;
const FOCUS_NEXT: usize = 126;
const FOCUS_PREVIOUS: usize = 127;
const ACCESSIBLE_PREVIEW: usize = 128;
const APPEARANCE: usize = 129;
const EXPORT_LOG: usize = 140;
const FIND: usize = 170;
const REPLACE_TEXT: usize = 171;
const BOLD: usize = 172;
const ITALIC: usize = 173;
const STRIKE: usize = 174;
const INLINE_CODE: usize = 175;
const HEADING_ONE: usize = 176;
const HEADING_TWO: usize = 177;
const HEADING_THREE: usize = 178;
const COMMAND_MENU: usize = 190;
const BACK: usize = 847;
const FORWARD: usize = 848;
const TOOLBAR_HEIGHT: i32 = 56;
const SIDEBAR_SPLITTER: usize = 158;
const SS_OWNERDRAW: WINDOW_STYLE = WINDOW_STYLE(0x000d);

#[derive(Clone, Copy)]
pub struct Window {
    host: HWND,
    editor: HWND,
    preview: HWND,
    left_label: HWND,
    right_label: HWND,
    editor_tab: HWND,
    preview_tab: HWND,
    split_tab: HWND,
    menu: HMENU,
    menu_button: HWND,
    open_button: HWND,
    save_button: HWND,
    find_button: HWND,
    formats: format_bar::Bar,
    appearance_button: HWND,
    splitter: HWND,
    sidebar_splitter: HWND,
    editor_scroll: HWND,
    preview_scroll: HWND,
    status: HWND,
    path: HWND,
    stats: HWND,
    cursor: HWND,
    sidebar: sidebar::Controls,
}

fn main() {
    let entry = Instant::now();
    let mut args = std::env::args_os().skip(1);
    let mut log = None;
    let mut root = settings::default_root();
    let mut document = None;
    let mut workspace = None;
    let mut explicit = false;
    let mut resume = None;

    while let Some(arg) = args.next() {
        if arg == OsStr::new("--log") {
            log = args.next().map(PathBuf::from);
        } else if arg == OsStr::new("--state-dir") {
            let Some(path) = args.next() else {
                std::process::exit(2);
            };
            explicit = true;
            root = Some(PathBuf::from(path));
        } else if arg == OsStr::new("--restore-update-session") {
            // A deferred launch must restore the same windows as an immediate one.
        } else if arg == OsStr::new("--resume-id") {
            resume = Some(
                args.next()
                    .and_then(|v| v.into_string().ok())
                    .unwrap_or_default(),
            );
        } else if arg == OsStr::new("--workspace") {
            let Some(path) = args.next() else {
                std::process::exit(2);
            };
            workspace = Some(PathBuf::from(path));
        } else if !arg.to_string_lossy().starts_with("--") {
            document = Some(PathBuf::from(arg));
        } else {
            std::process::exit(2);
        }
    }
    if !explicit && restart::installed() {
        let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
            std::process::exit(2)
        };
        root = Some(local.join("WIMD.v2"));
        if migration::import(&local).is_err() {
            unsafe {
                MessageBoxW(
                    None,
                    w!("旧版设置迁移失败，原文件已保留。请检查文件或目录权限后重试。"),
                    w!("WIMD"),
                    MB_OK | MB_ICONERROR,
                );
            }
            std::process::exit(1)
        }
        restart::start(&local, resume, &mut document, &mut workspace);
    }
    let diagnostics = Diagnostics::new(entry, log.clone(), root.as_deref());
    if let Err(error) = unsafe { run(diagnostics, root, document, workspace) } {
        if let Some(log) = log {
            let diagnostic =
                Diagnostics::new(entry, Some(log.with_extension("startup-error.jsonl")), None);
            diagnostic
                .log
                .event("startup_error", json!({"hresult": error.code().0}));
            std::thread::sleep(std::time::Duration::from_millis(100));
        } else {
            unsafe {
                let _ = MessageBoxW(
                    None,
                    w!("无法启动 WIMD，请检查 Scintilla.dll 与运行环境。"),
                    w!("WIMD"),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
        std::process::exit(1);
    }
}

pub fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

unsafe fn run(
    diagnostics: Diagnostics,
    root: Option<PathBuf>,
    document: Option<PathBuf>,
    workspace: Option<PathBuf>,
) -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        if !InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TREEVIEW_CLASSES,
        })
        .as_bool()
        {
            return Err(Error::from_thread());
        }
        let exe = std::env::current_exe().map_err(Error::from)?;
        let dll = wide(exe.with_file_name("Scintilla.dll").as_os_str());
        // Scintilla registers the control class when the pinned app-local DLL is loaded.
        let _library = LoadLibraryExW(
            PCWSTR(dll.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )?;
        diagnostics.log.event("editor_library_loaded", json!({}));
        let module = GetModuleHandleW(None)?;
        let icon = wide(exe.with_file_name("app.ico").as_os_str());
        let icon = LoadImageW(
            None,
            PCWSTR(icon.as_ptr()),
            IMAGE_ICON,
            0,
            0,
            LR_LOADFROMFILE | LR_DEFAULTSIZE,
        )
        .map_or_else(|_| HICON::default(), |icon| HICON(icon.0));
        let normal = WNDCLASS_STYLES::default();
        let classes: [(PCWSTR, WNDPROC, PCWSTR, WNDCLASS_STYLES); 5] = [
            (w!("WimdNativeProbe"), Some(main_proc), IDC_ARROW, normal),
            (
                w!("WimdNativeProbePreview"),
                Some(preview_proc),
                IDC_ARROW,
                normal,
            ),
            (
                w!("WimdNativeSplitter"),
                Some(splitter_proc),
                IDC_SIZEWE,
                CS_DBLCLKS,
            ),
            (
                w!("WimdScrollRail"),
                Some(scrollbar::proc),
                IDC_ARROW,
                normal,
            ),
            (
                w!("WimdSidebarSplitter"),
                Some(splitter_proc),
                IDC_SIZEWE,
                CS_DBLCLKS,
            ),
        ];
        for (class, proc, cursor, style) in classes {
            if RegisterClassW(&WNDCLASSW {
                style,
                lpfnWndProc: proc,
                hInstance: module.into(),
                hCursor: LoadCursorW(None, cursor)?,
                hIcon: icon,
                hbrBackground: GetSysColorBrush(COLOR_WINDOW),
                lpszClassName: class,
                ..Default::default()
            }) == 0
            {
                return Err(Error::from_thread());
            }
        }
        let menu = make_menu()?;
        let host = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            classes[0].0,
            w!("WIMD"),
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
        let child = |class, title, flags, id: usize| {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                title,
                WS_CHILD | flags,
                0,
                0,
                0,
                0,
                Some(host),
                (id != 0).then_some(HMENU(id as *mut _)),
                Some(module.into()),
                None,
            )
            .inspect(|&child| appearance::initialize_child(child, flags))
        };
        let editor = child(w!("Scintilla"), w!("源文"), WS_TABSTOP | WS_CLIPSIBLINGS, 0)?;
        let preview = child(
            classes[1].0,
            w!("实时预览"),
            WS_TABSTOP | WS_CLIPSIBLINGS,
            0,
        )?;
        let left_label = child(w!("STATIC"), w!("Markdown 源文"), WS_CLIPSIBLINGS, 0)?;
        let right_label = child(w!("STATIC"), w!("预览"), WS_CLIPSIBLINGS, 0)?;
        let status = child(
            w!("STATIC"),
            w!("就绪"),
            WS_VISIBLE | WS_CLIPSIBLINGS | WINDOW_STYLE(0x4080),
            833,
        )?;
        let path = child(w!("STATIC"), w!("未命名"), WINDOW_STYLE(0x8080), 830)?;
        let stats = child(w!("STATIC"), w!(""), WINDOW_STYLE(0x4082), 831)?;
        let cursor = child(w!("STATIC"), w!("行 1，列 1"), WINDOW_STYLE(0x4082), 832)?;
        let splitter = child(classes[2].0, w!("分隔条"), WS_TABSTOP | WS_CLIPSIBLINGS, 0)?;
        let sidebar_splitter = child(
            classes[4].0,
            w!("调整侧栏宽度"),
            WS_TABSTOP | WS_CLIPSIBLINGS,
            SIDEBAR_SPLITTER,
        )?;
        let editor_scroll = child(
            classes[3].0,
            w!("编辑区滚动条"),
            WS_TABSTOP | WS_CLIPSIBLINGS,
            scrollbar::EDITOR,
        )?;
        let preview_scroll = child(
            classes[3].0,
            w!("预览区滚动条"),
            WS_TABSTOP | WS_CLIPSIBLINGS,
            scrollbar::PREVIEW,
        )?;
        child(
            classes[3].0,
            w!("侧栏滚动条"),
            WS_TABSTOP | WS_CLIPSIBLINGS,
            scrollbar::SIDEBAR,
        )?;
        let editor_tab = child(w!("BUTTON"), w!("编辑"), appearance::BUTTON, NARROW_EDITOR)?;
        let preview_tab = child(w!("BUTTON"), w!("预览"), appearance::BUTTON, NARROW_PREVIEW)?;
        let split_tab = child(w!("BUTTON"), w!("分栏"), appearance::BUTTON, SPLIT)?;
        let menu_button = child(w!("BUTTON"), w!("菜单"), appearance::BUTTON, COMMAND_MENU)?;
        let open_button = child(w!("BUTTON"), w!("打开"), appearance::BUTTON, OPEN)?;
        let save_button = child(w!("BUTTON"), w!("保存"), appearance::BUTTON, SAVE)?;
        let find_button = child(w!("BUTTON"), w!("查找"), appearance::BUTTON, FIND)?;
        let appearance_button = child(w!("BUTTON"), w!("外观"), appearance::BUTTON, APPEARANCE)?;
        let tab_flags = appearance::BUTTON;
        let tree_flags = WS_TABSTOP
            | WS_CLIPSIBLINGS
            | WINDOW_STYLE(
                TVS_HASBUTTONS
                    | TVS_HASLINES
                    | TVS_LINESATROOT
                    | TVS_SHOWSELALWAYS
                    | TVS_DISABLEDRAGDROP
                    | TVS_NOHSCROLL
                    | TVS_NOTOOLTIPS,
            );
        let side = sidebar::Controls {
            panel: child(
                w!("STATIC"),
                w!(""),
                SS_OWNERDRAW | WS_CLIPSIBLINGS,
                sidebar::PANEL,
            )?,
            open_folder: child(w!("BUTTON"), w!("打开文件夹"), tab_flags, WORKSPACE)?,
            workspace_tab: child(
                w!("BUTTON"),
                w!("工作区"),
                tab_flags,
                sidebar::WORKSPACE_TAB,
            )?,
            recent_tab: child(w!("BUTTON"), w!("最近"), tab_flags, sidebar::RECENT_TAB)?,
            outline_tab: child(w!("BUTTON"), w!("目录"), tab_flags, sidebar::OUTLINE_TAB)?,
            toggle: child(
                w!("BUTTON"),
                w!("展开侧栏"),
                appearance::BUTTON,
                sidebar::SIDEBAR_TOGGLE,
            )?,
            workspace: child(
                WC_TREEVIEWW,
                w!("工作区文件树"),
                tree_flags,
                sidebar::WORKSPACE_TREE,
            )?,
            recent: child(
                WC_TREEVIEWW,
                w!("最近文件"),
                tree_flags,
                sidebar::RECENT_TREE,
            )?,
            outline: child(
                WC_TREEVIEWW,
                w!("文档目录"),
                tree_flags,
                sidebar::OUTLINE_TREE,
            )?,
        };
        sidebar::initialize(side);
        appearance::set_button_role(side.open_folder, appearance::ButtonRole::Quiet);
        appearance::set_button_role(side.toggle, appearance::ButtonRole::Quiet);
        appearance::set_button_role(open_button, appearance::ButtonRole::Primary);
        for item in [
            menu_button,
            save_button,
            find_button,
            appearance_button,
            side.toggle,
        ] {
            appearance::set_button_role(item, appearance::ButtonRole::Quiet);
        }
        editor::configure(editor);
        windows::Win32::UI::Shell::DragAcceptFiles(host, true);
        table_edit::attach(editor)?;
        diagnostics.log.event("editor_configured", json!({}));
        diagnostics.observe(host);
        let window = Window {
            host,
            editor,
            preview,
            left_label,
            right_label,
            editor_tab,
            preview_tab,
            split_tab,
            menu,
            menu_button,
            open_button,
            save_button,
            find_button,
            formats: format_bar::Bar::new(host)?,
            appearance_button,
            splitter,
            sidebar_splitter,
            editor_scroll,
            preview_scroll,
            status,
            path,
            stats,
            cursor,
            sidebar: side,
        };
        apply_chrome_fonts(window);
        APP.with_borrow_mut(|slot| *slot = Some(App::new(window, diagnostics, root)));
        appearance::activate(appearance::resolve(appearance::Theme::System));
        appearance::window_frame(window.host);
        apply_window_palette(window);
        keys::refresh();
        let _ = repaint::palette(host, false);
        layout(host);
        // Showing here used to expose white child rectangles while the
        // settings, document and Direct2D backend were still initializing.
        // Keep pumping the normal queue while the first model is prepared.
        if let Some(document) = document {
            app::open(document, None);
        } else {
            app::refresh_title();
        }
        if let Some(workspace) = workspace {
            sidebar::start_workspace(workspace);
        }
        // Never make a slow file, font or profile a prerequisite for a window.
        let mut first_frame = true;
        let timer = SetTimer(Some(host), FIRST_FRAME_TIMER, 100, None);
        // Even an empty window without a profile or worker replies needs a turn.
        PostMessageW(Some(host), WM_NULL, WPARAM(0), LPARAM(0))?;

        let mut message = MSG::default();
        loop {
            match GetMessageW(&mut message, None, 0, 0).0 {
                -1 => return Err(Error::from_thread()),
                0 => break,
                _ => {
                    motion::input(message.message, message.wParam.0);
                    if !update::route(&message) && !shortcut(host, &message) {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
            if first_frame && message.hwnd == host {
                let expired = timer == 0
                    || (message.message == WM_TIMER && message.wParam.0 == FIRST_FRAME_TIMER);
                let ready =
                    APP.with_borrow(|slot| slot.as_ref().is_some_and(|a| a.first_frame_ready()));
                if ready || expired {
                    first_frame = false;
                    let _ = KillTimer(Some(host), FIRST_FRAME_TIMER);
                    if IsWindow(Some(host)).as_bool() {
                        present_first_frame(host, !ready)?;
                        motion::warm();
                        // Readiness must describe an interactive window, not
                        // just a running queue behind a hidden host.
                        PostMessageW(Some(host), STARTED, WPARAM(0), LPARAM(0))?;
                    }
                }
            }
        }
        APP.with_borrow_mut(|slot| {
            slot.take();
        });
        let _ = DestroyMenu(menu);
        Ok(())
    }
}

// A hidden HWND cannot reliably paint Scintilla and the Direct2D surface.
// Cloak presentation only across the synchronous first paint. Do not apply
// WS_EX_COMPOSITED to the long-lived editor or change normal scroll painting.
fn present_first_frame(host: HWND, fallback: bool) -> Result<()> {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
    let cloak = |on: i32| unsafe {
        DwmSetWindowAttribute(
            host,
            DWMWA_CLOAK,
            (&raw const on).cast(),
            size_of::<i32>() as u32,
        )
    };
    let held = cloak(1).is_ok();
    app::log_event(
        "first_frame_begin",
        json!({"held":held,"fallback":fallback}),
    );
    unsafe {
        let _ = ShowWindow(host, SW_SHOWNORMAL);
    }
    app::focus_current();
    footer::cursor();
    footer::sample(host);
    unsafe {
        SetTimer(Some(host), footer::TIMER, 1000, None);
    }
    repaint::flush_children(host);
    if held {
        cloak(0)?;
    }
    wallpaper::sync(host);
    app::log_event("window_shown", json!({"held":held,"fallback":fallback}));
    Ok(())
}

fn secondary_label(child: HWND) -> bool {
    // Static controls can request their brushes during a synchronous layout.
    APP.with(|slot| {
        let Ok(app) = slot.try_borrow() else {
            return false;
        };
        let Some(w) = app.as_ref().map(|app| app.window) else {
            return false;
        };
        [w.left_label, w.right_label, w.path, w.stats, w.cursor].contains(&child)
    })
}

fn make_menu() -> Result<HMENU> {
    unsafe {
        let menu = CreatePopupMenu()?;
        for (index, (name, commands)) in [
            (
                w!("文件(&F)"),
                vec![
                    (NEW, w!("新建")),
                    (NEW_WINDOW, w!("新窗口")),
                    (OPEN, w!("打开…")),
                    (QUICK, w!("快速跳转…")),
                    (WORKSPACE, w!("打开工作区文件夹…")),
                    (RELOAD, w!("重新加载")),
                    (SAVE, w!("保存")),
                    (SAVE_AS, w!("另存为…")),
                    (HTML, w!("导出为 HTML…")),
                    (EXPORT_PDF, w!("导出为 PDF…")),
                    (CANCEL_PDF, w!("取消 PDF 导出")),
                ],
            ),
            (
                w!("编辑(&E)"),
                vec![
                    (FIND, w!("查找…")),
                    (REPLACE_TEXT, w!("替换…")),
                    (find_bar::NEXT, w!("查找下一个")),
                    (find_bar::PREVIOUS, w!("查找上一个")),
                    (DUP, w!("复制当前行")),
                    (DELETE_LINE, w!("删除当前行")),
                    (UP_LINE, w!("上移选中行\tAlt+↑")),
                    (DOWN_LINE, w!("下移选中行\tAlt+↓")),
                    (STATS, w!("文档统计…")),
                    (BOLD, w!("粗体")),
                    (ITALIC, w!("斜体")),
                    (STRIKE, w!("删除线")),
                    (INLINE_CODE, w!("行内代码")),
                    (HEADING_ONE, w!("一级标题")),
                    (HEADING_TWO, w!("二级标题")),
                    (HEADING_THREE, w!("三级标题")),
                ],
            ),
            (
                w!("视图(&V)"),
                vec![
                    (BACK, w!("后退\tAlt+←")),
                    (FORWARD, w!("前进\tAlt+→")),
                    (format_bar::TOGGLE, w!("显示或隐藏格式栏")),
                    (CYCLE, w!("循环切换")),
                    (SPLIT, w!("编辑 + 预览")),
                    (EDITOR, w!("仅编辑")),
                    (PREVIEW, w!("仅预览")),
                    (FOCUS_NEXT, w!("切换窗格焦点")),
                    (ACCESSIBLE_PREVIEW, w!("辅助阅读预览…")),
                    (APPEARANCE, w!("外观设置…")),
                ],
            ),
            (
                w!("帮助(&H)"),
                vec![
                    (825, w!("关于 WIMD…")),
                    (827, w!("检查更新…")),
                    (828, w!("启动时检查更新")),
                    (826, w!("打开日志文件夹")),
                    (EXPORT_LOG, w!("导出本次诊断日志…")),
                ],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let popup = CreatePopupMenu()?;
            for (id, label) in commands {
                AppendMenuW(popup, MF_STRING, id, label)?;
            }
            if index == 0 {
                let policies = CreatePopupMenu()?;
                for (id, name) in [
                    (811, w!("全局 · 询问")),
                    (812, w!("全局 · 自动重新加载")),
                    (813, w!("当前文件 · 继承全局")),
                    (814, w!("当前文件 · 询问")),
                    (815, w!("当前文件 · 自动重新加载")),
                ] {
                    AppendMenuW(policies, MF_STRING, id, name)?;
                }
                AppendMenuW(popup, MF_POPUP, policies.0 as usize, w!("外部修改处理"))?;
                AppendMenuW(popup, MF_STRING, 810, w!("图片保存目录…"))?;
                AppendMenuW(popup, MF_STRING, QUIT, w!("退出\tAlt+F4"))?;
            }
            if index == 2 {
                let modes = CreatePopupMenu()?;
                for (id, name) in [
                    (820, w!("沿用上次模式")),
                    (821, w!("仅编辑")),
                    (822, w!("编辑 + 预览")),
                    (823, w!("仅预览")),
                ] {
                    AppendMenuW(modes, MF_STRING, id, name)?;
                }
                AppendMenuW(popup, MF_POPUP, modes.0 as usize, w!("打开文件时的模式"))?;
                let panes = CreatePopupMenu()?;
                for (id, label) in [
                    (sidebar::WORKSPACE_TAB, w!("工作区")),
                    (sidebar::RECENT_TAB, w!("最近文件")),
                    (sidebar::OUTLINE_TAB, w!("文档目录")),
                    (sidebar::SIDEBAR_TOGGLE, w!("显示或隐藏侧栏")),
                ] {
                    AppendMenuW(panes, MF_STRING, id, label)?;
                }
                AppendMenuW(popup, MF_POPUP, panes.0 as usize, w!("侧栏"))?;
            }
            AppendMenuW(menu, MF_POPUP, popup.0 as usize, name)?;
            if index == 2 {
                AppendMenuW(menu, MF_STRING, 824, w!("快捷键设置(&K)…"))?;
            }
        }
        command_menu::style(menu)?;
        Ok(menu)
    }
}

fn shortcut(host: HWND, message: &MSG) -> bool {
    if format_bar::picker::shortcut(message) || appearance_window::message(message) {
        return true;
    }
    if viewer::shortcut(message) {
        return true;
    }
    if message.hwnd != host && !unsafe { IsChild(host, message.hwnd).as_bool() } {
        return false;
    }
    if message.message == WM_SYSKEYDOWN
        && matches!(message.wParam.0, 0x26 | 0x28)
        && message.lParam.0 & (1 << 29) != 0
        && unsafe { GetKeyState(0x11) } >= 0
        && APP.with_borrow(|s| s.as_ref().is_some_and(|a| a.window.editor == message.hwnd))
        && !editor::composing(message.hwnd)
    {
        productivity::line(if message.wParam.0 == 0x26 {
            UP_LINE
        } else {
            DOWN_LINE
        });
        return true;
    }
    if message.message == WM_SYSKEYDOWN && message.lParam.0 & (1 << 29) != 0 {
        if matches!(message.wParam.0, 0x25 | 0x27)
            && unsafe { GetKeyState(0x11) >= 0 && GetKeyState(0x10) >= 0 }
            && !editor::composing(message.hwnd)
        {
            let id = if message.wParam.0 == 0x25 {
                BACK
            } else {
                FORWARD
            };
            return unsafe { PostMessageW(Some(host), WM_COMMAND, WPARAM(id), LPARAM(0)).is_ok() };
        }
        let menu = match message.wParam.0 {
            0x46 => Some(0),
            0x45 => Some(1),
            0x56 => Some(2),
            0x48 => Some(4),
            _ => None,
        };
        if let Some(menu) = menu.filter(|_| !editor::composing(message.hwnd)) {
            open_menu(Some(menu));
            return true;
        }
    }
    if message.message != WM_KEYDOWN
        && !keys::system_f10(message.message, message.wParam, message.lParam)
    {
        return false;
    }
    let control = unsafe { GetKeyState(0x11) } < 0;
    let shift = unsafe { GetKeyState(0x10) } < 0;
    let from_editor = APP.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|app| message.hwnd == app.window.editor)
    });
    if !shift
        && matches!(message.wParam.0, 0x26 | 0x28)
        && !from_editor
        && !editor::composing(message.hwnd)
        && find_bar::history_key(message.hwnd, message.wParam.0 == 0x26, control)
    {
        return true;
    }
    if from_editor
        && control
        && !shift
        && message.wParam.0 == 0x56
        && !editor::composing(message.hwnd)
        && let Some(input) = preview_actions::pasted_image(message.hwnd)
    {
        app::paste_image(input);
        return true;
    }
    // Consume only plain Enter before TranslateMessage generates WM_CHAR.
    if from_editor
        && !control
        && !shift
        && message.wParam.0 == 0x0d
        && !editor::composing(message.hwnd)
        && editor::enter_list(message.hwnd)
    {
        return true;
    }
    if !control && message.wParam.0 == 0x09 && sidebar_tab(message.hwnd, shift) {
        return true;
    }
    if control
        && message.wParam.0 == 0x0d
        && !editor::composing(message.hwnd)
        && find_bar::newline(message.hwnd)
    {
        return true;
    }
    if !control
        && matches!(message.wParam.0, 0x09 | 0x0d)
        && !editor::composing(message.hwnd)
        && let Some(id) = find_bar::tab_or_enter(message.hwnd, shift, message.wParam.0 == 0x09)
    {
        return id == 0
            || unsafe { PostMessageW(Some(host), WM_COMMAND, WPARAM(id), LPARAM(0)).is_ok() };
    }
    let id = if !control && message.wParam.0 == 0x1b {
        if overlay_has_focus(message.hwnd) {
            sidebar::SIDEBAR_TOGGLE
        } else if find_bar::is_open(host) {
            find_bar::CLOSE
        } else {
            return false;
        }
    } else {
        let Some(id) = keys::resolve(message.wParam.0, control, shift, from_editor) else {
            return false;
        };
        id
    };
    if editor::composing(message.hwnd) {
        return false;
    }
    unsafe { PostMessageW(Some(host), WM_COMMAND, WPARAM(id), LPARAM(0)).is_ok() }
}

fn command(id: usize) {
    match id {
        format_bar::FIRST..=format_bar::TOGGLE => format_bar::command(id),
        COMMAND_MENU => open_menu(None),
        QUICK => quick_open::show(),
        BACK => app::jump::travel(app::jump::Direction::Back),
        FORWARD => app::jump::travel(app::jump::Direction::Forward),
        HTML => html_export::start(),
        STATS => productivity::statistics(),
        DUP | DELETE_LINE | UP_LINE | DOWN_LINE => productivity::line(id),
        NEW => app::request(Intent::New),
        OPEN => app::command_open(),
        WORKSPACE => app::command_workspace(),
        NEW_WINDOW => app::new_window(None, None),
        810..=815 => app::configure_file(id),
        820..=823 => app::configure_open_mode(id),
        824 => keys::show(),
        825 | 826 => footer::help(id),
        827 => {
            if let Some(host) = app::App::host() {
                update::check(host, false);
            }
        }
        828 => app::toggle_startup_updates(),
        RELOAD => app::reload(),
        sidebar::WORKSPACE_TAB => app::set_sidebar_mode(SidebarMode::Workspace),
        sidebar::RECENT_TAB => app::set_sidebar_mode(SidebarMode::Recent),
        sidebar::OUTLINE_TAB => app::set_sidebar_mode(SidebarMode::Outline),
        sidebar::SIDEBAR_TOGGLE => app::toggle_sidebar(),
        SAVE | SAVE_AS => app::save(id == SAVE_AS, None),
        EXPORT_PDF => app::export_pdf(),
        CANCEL_PDF => app::cancel_pdf(),
        FIND => find_bar::open(find_bar::Mode::Find),
        REPLACE_TEXT => find_bar::open(find_bar::Mode::Replace),
        find_bar::CLOSE => find_bar::close(),
        find_bar::CASE
        | find_bar::WORD
        | find_bar::RANGE
        | find_bar::REGEX
        | find_bar::SOURCE
        | find_bar::RENDERED
        | find_bar::TOGGLE => find_bar::button(id),
        find_bar::NEXT | find_bar::PREVIOUS => {
            if !App::host().is_some_and(find_bar::is_open) {
                find_bar::open(find_bar::Mode::Find);
            }
            find_bar::request(
                if id == find_bar::NEXT {
                    search::Action::Next
                } else {
                    search::Action::Previous
                },
                false,
            );
        }
        find_bar::REPLACE => find_bar::request(search::Action::Replace, false),
        find_bar::REPLACE_ALL => find_bar::request(search::Action::ReplaceAll, false),
        BOLD => app::format_editor(editing::Format::Bold),
        ITALIC => app::format_editor(editing::Format::Italic),
        STRIKE => app::format_editor(editing::Format::Strike),
        INLINE_CODE => app::format_editor(editing::Format::Code),
        HEADING_ONE..=HEADING_THREE => {
            app::format_editor(editing::Format::Heading(id - HEADING_ONE + 1))
        }
        QUIT => app::request(Intent::Close),
        SPLIT => app::set_mode(Mode::Split),
        EDITOR => app::set_mode(Mode::Editor),
        PREVIEW => app::set_mode(Mode::Preview),
        FOCUS_NEXT | FOCUS_PREVIOUS => focus_pane(id == FOCUS_PREVIOUS),
        ACCESSIBLE_PREVIEW => app::show_reader(),
        APPEARANCE => app::show_appearance(),
        CYCLE => {
            let next = APP.with_borrow(|slot| slot.as_ref().map(|app| app.settings.mode.next()));
            if let Some(mode) = next {
                app::set_mode(mode);
            }
        }
        NARROW_EDITOR | NARROW_PREVIEW => {
            if let Some(host) = App::host() {
                let split_narrow = Geometry::of(host)
                    .is_some_and(|area| area.width < area.scale(660))
                    && APP.with_borrow(|slot| {
                        slot.as_ref()
                            .is_some_and(|app| app.settings.mode == Mode::Split)
                    });
                if !split_narrow {
                    app::set_mode(if id == NARROW_EDITOR {
                        Mode::Editor
                    } else {
                        Mode::Preview
                    });
                    return;
                }
                APP.with_borrow_mut(|slot| {
                    if let Some(app) = slot.as_mut() {
                        app.narrow_preview = id == NARROW_PREVIEW;
                    }
                });
                layout_window(host, LayoutCause::Mode);
                app::focus_current();
                app::submit_preview();
            }
        }
        EXPORT_LOG => app::export_log(),
        _ => (),
    }
}

fn open_menu(section: Option<i32>) {
    let window = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window));
    if let Some(window) = window {
        command_menu::refresh(window.menu);
        let tracking = command_menu::Tracking::begin();
        let selected = chrome::show_menu(window.host, window.menu, window.menu_button, section);
        drop(tracking);
        if let Some(selected) = selected {
            command(selected);
        }
    }
}

fn focus_pane(reverse: bool) {
    let Some(window) = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window)) else {
        return;
    };
    let side = window.sidebar;
    let tree = [side.workspace, side.recent, side.outline]
        .into_iter()
        .find(|&tree| unsafe { IsWindowVisible(tree).as_bool() });
    let mut choices: Vec<_> = [tree.unwrap_or(side.toggle), window.editor, window.preview]
        .into_iter()
        .filter(|&item| unsafe { IsWindowVisible(item).as_bool() })
        .collect();
    if reverse {
        choices.reverse();
    }
    if choices.is_empty() {
        return;
    }
    unsafe {
        let current = GetFocus();
        let next = choices
            .iter()
            .position(|&item| item == current)
            .map_or(0, |index| (index + 1) % choices.len());
        let _ = SetFocus(Some(choices[next]));
    }
}

fn overlay_has_focus(hwnd: HWND) -> bool {
    APP.with_borrow(|slot| {
        slot.as_ref().is_some_and(|app| {
            app.sidebar_overlay
                && Geometry::of(app.window.host).is_some_and(|area| area.width < area.scale(900))
                && app.window.sidebar.focus_order().contains(&hwnd)
        })
    })
}

fn sidebar_tab(hwnd: HWND, reverse: bool) -> bool {
    let Some(window) = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window)) else {
        return false;
    };
    let sidebar = window.sidebar.focus_order();
    if !sidebar.contains(&hwnd) {
        return false;
    }
    let mut order = sidebar
        .into_iter()
        .chain([window.editor, window.preview])
        .filter(|&control| unsafe { IsWindowVisible(control).as_bool() })
        .collect::<Vec<_>>();
    if reverse {
        order.reverse();
    }
    let Some(index) = order.iter().position(|&control| control == hwnd) else {
        return false;
    };
    unsafe {
        let _ = SetFocus(Some(order[(index + 1) % order.len()]));
    }
    true
}

struct Geometry {
    width: i32,
    height: i32,
    dpi: i32,
}

impl Geometry {
    fn of(window: HWND) -> Option<Self> {
        let mut area = RECT::default();
        unsafe {
            GetClientRect(window, &mut area).ok()?;
            Some(Self {
                width: area.right,
                height: area.bottom,
                dpi: GetDpiForWindow(window).max(96) as i32,
            })
        }
    }

    fn scale(&self, value: i32) -> i32 {
        value * self.dpi / 96
    }
}

fn layout(host: HWND) {
    layout_window(host, LayoutCause::Regular);
}

enum LayoutCause {
    Regular,
    SplitDrag,
    Mode,
    Sidebar,
}

// Leave one DIP between each frame and the splitter HWND. A child
// covering the stroke clips it even when the splitter is transparent-looking.
const SPLIT_GAP: i32 = 20;
const SPLIT_PAD: i32 = 6;
thread_local! {
    // Erase can run synchronously during placement. Never reborrow App here.
    static FRAMES: std::cell::Cell<[RECT; 4]> = std::cell::Cell::new([RECT::default(); 4]);
}

fn layout_window(host: HWND, cause: LayoutCause) {
    let split_only = matches!(cause, LayoutCause::SplitDrag);
    let Some(area) = Geometry::of(host) else {
        return;
    };
    let Some((
        window,
        mode,
        ratio,
        show_editor,
        show_preview,
        side_mode,
        side_visible,
        side_width,
        overlay,
        find_controls,
        find_mode,
        formats_enabled,
        scope_changed,
        (editor_shown, preview_shown),
    )) = APP.with_borrow_mut(|slot| {
        let app = slot.as_mut()?;
        let mode = app.settings.mode;
        let narrow = mode == Mode::Split && area.width < area.scale(660);
        let old_scope = app.find.preview;
        let previous = (app.show_editor, app.show_preview);
        app.show_editor =
            mode == Mode::Editor || mode == Mode::Split && (!narrow || !app.narrow_preview);
        app.show_preview =
            mode == Mode::Preview || mode == Mode::Split && (!narrow || app.narrow_preview);
        if split_only && !(app.show_editor && app.show_preview) {
            return None;
        }
        if !app.show_preview || !app.show_editor {
            app.find.scope(app.show_preview, &app.layout);
        }
        app.suppress_scroll = true;
        Some((
            app.window,
            mode,
            app.settings.ratio,
            app.show_editor,
            app.show_preview,
            app.settings.sidebar,
            app.settings.sidebar_visible,
            app.settings.sidebar_width,
            app.sidebar_overlay,
            app.find.controls,
            app.find.mode,
            app.settings.formats,
            old_scope != app.find.preview,
            (
                !previous.0 && app.show_editor,
                !previous.1 && app.show_preview,
            ),
        ))
    })
    else {
        return;
    };
    unsafe {
        let old_focus = GetFocus();
        let both = show_editor && show_preview;
        let footer = area.scale(30);
        let title_height = caption::height(host);
        let band_top = title_height + area.scale(TOOLBAR_HEIGHT);
        let formats_visible = formats_enabled && show_editor;
        let toolbar = band_top
            + if formats_visible {
                area.scale(format_bar::HEIGHT)
            } else {
                0
            };
        let side_width = sidebar::width(&area, side_width);
        let overlay_drawn = overlay && area.width < area.scale(900);
        let side_drawn = overlay_drawn || side_visible && area.width >= area.scale(900);
        let panel_offset = if split_only {
            if side_drawn && !overlay_drawn {
                side_width + area.scale(4)
            } else {
                0
            }
        } else {
            sidebar::arrange(
                window.sidebar,
                &area,
                band_top,
                footer,
                side_mode,
                side_drawn,
                side_width,
            )
        };
        // The disclosure button occupies a dedicated column, including when
        // the format bar is hidden. It is not a docked pane or a splitter.
        let dock = if side_drawn {
            panel_offset
        } else {
            area.scale(sidebar::COLLAPSED)
        };
        // Keep the format row beside navigation even when the narrow sidebar
        // overlays the panes. Its splitter must span the whole sidebar.
        let format_left = if side_drawn {
            side_width + area.scale(4)
        } else {
            dock
        };
        let header_start = if overlay_drawn { side_width } else { dock };
        // Center both static labels on their pane title row, including during split drags.
        let title_top = toolbar + area.scale(9);
        let top = toolbar + area.scale(40);
        let inset = area.scale(10);
        let split_width = if both { area.scale(SPLIT_GAP) } else { 0 };
        let usable = (area.width - dock - split_width - inset * 2).max(0);
        let left_width = if both {
            let minimum = area.scale(230).min(usable / 2);
            (usable * ratio as i32 / 1000).clamp(minimum, usable - minimum)
        } else if show_editor {
            usable
        } else {
            0
        };
        let right_left = dock + inset + left_width + split_width;
        let right_width = (area.width - right_left - inset).max(0);
        let rail_width = area.scale(scrollbar::WIDTH);
        let pane_height = (area.height - footer - top - area.scale(10)).max(0);
        let edge = area.scale(5);
        let frame = |x: i32, width: i32, visible: bool| {
            if visible {
                RECT {
                    left: x - edge,
                    top: toolbar,
                    right: x + width + edge,
                    bottom: area.height - footer - edge,
                }
            } else {
                RECT::default()
            }
        };
        let frames = [
            RECT {
                left: edge,
                top: title_height + edge,
                right: area.width - edge,
                bottom: band_top - area.scale(6),
            },
            frame(dock + inset, left_width, show_editor),
            frame(right_left, right_width, show_preview),
            if formats_visible {
                RECT {
                    left: format_left + inset - edge,
                    top: band_top,
                    right: area.width - edge,
                    bottom: toolbar - area.scale(6),
                }
            } else {
                RECT::default()
            },
        ];
        if matches!(cause, LayoutCause::Mode) && !overlay_drawn {
            motion::mode(window, frames);
        }
        if !split_only {
            window
                .formats
                .arrange(&area, format_left, band_top, formats_visible);
        }
        let old_frames = FRAMES.replace(frames);
        // On a resize the host may only invalidate the newly exposed strip.
        // Erase old borders too, without disturbing any child surfaces.
        for (old, new) in old_frames.into_iter().zip(frames) {
            if old != new {
                for rect in [old, new] {
                    if rect.right > rect.left {
                        repaint::exposed(host, &rect, false);
                    }
                }
            }
        }
        if let Some(controls) = find_controls {
            let (preview, position) = APP.with_borrow(|slot| {
                let f = &slot.as_ref().unwrap().find;
                (f.preview, f.position)
            });
            let (x, width) = if preview {
                (right_left, right_width)
            } else {
                (dock + inset, left_width)
            };
            controls.arrange(
                &area,
                RECT {
                    left: x,
                    right: x + width - rail_width,
                    top,
                    bottom: top + pane_height,
                },
                find_mode.filter(|_| !overlay_drawn),
                both,
                preview,
                position,
            );
        }
        let position = |control, x, y, width, height, visible| {
            placement::place(
                control,
                RECT {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + height,
                },
                visible,
                true,
            );
        };
        let position_chrome = |control, x, y, width, height, visible| {
            placement::place(
                control,
                RECT {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + height,
                },
                visible,
                false,
            );
        };
        let toolbar_button = |control, x, width, visible| {
            placement::place(
                control,
                RECT {
                    left: x,
                    top: title_height + area.scale(10),
                    right: x + area.scale(width),
                    bottom: title_height + area.scale(10) + area.scale(34),
                },
                visible,
                false,
            )
        };
        let panes = [
            (
                window.editor,
                dock + inset,
                top,
                (left_width - rail_width).max(0),
                pane_height,
                show_editor,
            ),
            (
                window.preview,
                right_left,
                top,
                (right_width - rail_width).max(0),
                pane_height,
                show_preview,
            ),
            (
                window.editor_scroll,
                dock + inset + left_width - rail_width,
                top,
                rail_width,
                pane_height,
                show_editor,
            ),
            (
                window.preview_scroll,
                right_left + right_width - rail_width,
                top,
                rail_width,
                pane_height,
                show_preview,
            ),
            (
                window.splitter,
                dock + inset + left_width + area.scale(SPLIT_PAD),
                toolbar,
                area.scale(SPLIT_GAP - 2 * SPLIT_PAD),
                (area.height - footer - edge - toolbar).max(0),
                both,
            ),
            (
                window.left_label,
                header_start + inset + area.scale(6),
                title_top,
                (dock + left_width - header_start - inset).clamp(0, area.scale(180)),
                area.scale(24),
                show_editor,
            ),
            (
                window.right_label,
                right_left.max(header_start) + area.scale(6),
                title_top,
                (area.width - right_left.max(header_start) - inset).clamp(0, area.scale(110)),
                area.scale(24),
                show_preview,
            ),
        ];
        if split_only {
            // A split drag leaves the toolbar, sidebar and footer in place. Commit
            // the pane geometry together and repaint the host and moved children.
            move_split_panes(&panes);
            for dirty in [
                RECT {
                    left: header_start,
                    top: title_top,
                    right: area.width,
                    bottom: top,
                },
                RECT {
                    left: dock,
                    top,
                    right: area.width,
                    bottom: top + pane_height,
                },
            ] {
                repaint::exposed(host, &dirty, true);
            }
            for (control, _, _, _, _, visible) in panes {
                if visible {
                    repaint::moved_pane(control);
                }
            }
            finish_pane_layout(window);
            return;
        }
        // Moving the panes one at a time forces synchronous editor/preview
        // paints while the toolbar still contains bits from its old layout.
        // Commit the new rectangles together and coalesce their invalidations.
        if sidebar_dragging() || matches!(cause, LayoutCause::Mode | LayoutCause::Sidebar) {
            let places = panes
                .map(|(control, x, y, w, h, visible)| (control, pane_rect(x, y, w, h), visible));
            placement::batch(&places);
        } else {
            for (control, x, y, width, height, visible) in panes {
                if control == window.left_label || control == window.right_label {
                    position_chrome(control, x, y, width, height, visible);
                } else {
                    position(control, x, y, width, height, visible);
                }
            }
        }
        let controls_compact = area.width < area.scale(745);
        // Only the toolbar controls that really moved contribute to the dirty
        // region. A sidebar tab switch leaves every one of them in place, so it
        // must not invalidate the band at all.
        let mut band: Option<RECT> = None;
        let mut moved = 0_u32;
        for (button, x, width, visible) in [
            (window.menu_button, 10, 72, true),
            (window.open_button, 89, 78, true),
            (window.save_button, 173, 76, !controls_compact),
            (window.find_button, 254, 76, !controls_compact),
        ] {
            if let Some(dirty) = toolbar_button(button, area.scale(x), width, visible) {
                placement::include(&mut band, dirty);
                moved += 1;
            }
        }
        let appearance_x = area.width - area.scale(90);
        let first_mode = area.scale(if controls_compact { 176 } else { 338 });
        let last_mode = (appearance_x - area.scale(188)).max(first_mode);
        let modes = (area.width / 2 - area.scale(90)).clamp(first_mode, last_mode);
        for (index, (button, active)) in [
            (window.editor_tab, show_editor && !show_preview),
            (window.split_tab, show_editor && show_preview),
            (window.preview_tab, show_preview && !show_editor),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(dirty) =
                toolbar_button(button, modes + area.scale(index as i32 * 61), 57, true)
            {
                placement::include(&mut band, dirty);
                moved += 1;
            }
            appearance::set_tab(button, active);
        }
        if let Some(dirty) = toolbar_button(window.appearance_button, appearance_x, 79, true) {
            placement::include(&mut band, dirty);
            moved += 1;
        }
        placement::report(moved, band.is_some());
        if let Some(dirty) = band {
            repaint::exposed(host, &dirty, false);
        }
        let total = (area.width - 2 * inset).max(0);
        let [info, path, resources, coords] = footer::widths(&area, total);
        let mut x = inset;
        for (h, width) in [
            (window.status, info),
            (window.path, path),
            (window.stats, resources),
            (window.cursor, coords),
        ] {
            // MoveWindow can copy the newly expanded sidebar's pixels from the
            // old status location. Discard those bits when the footer moves.
            placement::place(
                h,
                RECT {
                    left: x,
                    top: (area.height - footer + area.scale(7)).max(0),
                    right: x + width,
                    bottom: area.height,
                },
                width > 0,
                false,
            );
            x += width;
        }
        footer::layout_changed(show_editor, show_preview);
        if side_drawn && sidebar::restack() {
            sidebar::raise_panel(window.sidebar);
        }
        scrollbar::sync_sidebar(
            host,
            side_drawn.then_some(match side_mode {
                SidebarMode::Workspace => window.sidebar.workspace,
                SidebarMode::Recent => window.sidebar.recent,
                SidebarMode::Outline => window.sidebar.outline,
            }),
            sidebar::restack(),
        );
        position_chrome(
            window.sidebar_splitter,
            side_width - area.scale(3),
            band_top,
            area.scale(7),
            (area.height - band_top - footer - edge).max(0),
            side_drawn,
        );
        if side_drawn && sidebar::restack() {
            let _ = SetWindowPos(
                window.sidebar_splitter,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
        if sidebar_dragging() {
            // The old splitter can be under an already valid child after
            // placement. Flush alone misses it. Keep the forced erase to the
            // right of the resized tree: its own buffered paint covers the old
            // splitter when expanding, including any newly exposed columns.
            repaint::sidebar_drag(
                host,
                RECT {
                    left: (side_width - area.scale(10)).max(0),
                    top: band_top,
                    right: area.width,
                    bottom: area.height - footer,
                },
            );
        }
        CheckMenuRadioItem(
            GetSubMenu(window.menu, 2),
            SPLIT as u32,
            PREVIEW as u32,
            match mode {
                Mode::Split => SPLIT,
                Mode::Editor => EDITOR,
                Mode::Preview => PREVIEW,
            } as u32,
            MF_BYCOMMAND.0,
        )
        .ok();
        if old_focus == window.editor && !show_editor {
            let _ = SetFocus(Some(window.preview));
        }
        if old_focus == window.preview && !show_preview {
            let _ = SetFocus(Some(window.editor));
        }
        if window.sidebar.focus_order().contains(&old_focus)
            && !IsWindowVisible(old_focus).as_bool()
        {
            let target = if !side_drawn {
                if show_editor {
                    window.editor
                } else {
                    window.preview
                }
            } else {
                match side_mode {
                    SidebarMode::Workspace => window.sidebar.workspace,
                    SidebarMode::Recent => window.sidebar.recent,
                    SidebarMode::Outline => window.sidebar.outline,
                }
            };
            let _ = SetFocus(Some(target));
        }
    }
    finish_pane_layout(window);
    if editor_shown {
        app::style_source();
    }
    if preview_shown && matches!(cause, LayoutCause::Regular) {
        // Widening a narrow split can reveal a preview after editor-only parsing.
        app::submit_preview();
    }
    if scope_changed {
        find_bar::request(search::Action::Count, true);
    }
}

type PanePosition = (HWND, i32, i32, i32, i32, bool);

fn pane_rect(x: i32, y: i32, width: i32, height: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    }
}

/// Commits split-drag geometry through one deferred batch.
///
/// The batch bypasses `placement::place`, so the cache must be synchronised
/// here: a later layout that computes the same rectangle would otherwise skip
/// the move and leave the pane where the drag left it. On failure the affected
/// entries are dropped so the next layout always moves those controls.
fn move_split_panes(panes: &[PanePosition]) {
    let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOREDRAW | SWP_NOCOPYBITS;
    let batch = || unsafe {
        let mut batch = BeginDeferWindowPos(panes.len() as i32)?;
        for &(control, x, y, width, height, _) in panes {
            batch = DeferWindowPos(batch, control, None, x, y, width, height, flags)?;
        }
        EndDeferWindowPos(batch)
    };
    let result = batch();
    if result.is_ok() {
        for &(control, x, y, width, height, visible) in panes {
            placement::adopt(control, pane_rect(x, y, width, height), visible);
        }
        return;
    }
    if let Err(error) = result {
        app::log_event(
            "split_pane_batch_failed",
            json!({"hresult": error.code().0}),
        );
    }
    for &(control, x, y, width, height, visible) in panes {
        let moved = unsafe { SetWindowPos(control, None, x, y, width, height, flags) };
        if moved.is_ok() {
            placement::adopt(control, pane_rect(x, y, width, height), visible);
        } else {
            placement::forget_control(control);
        }
    }
}

fn finish_pane_layout(window: Window) {
    let line = editor::first_source_line(window.editor);
    APP.with_borrow_mut(|slot| {
        if let Some(app) = slot.as_mut() {
            app.suppress_scroll = false;
            app.editor_line = line;
        }
    });
}

fn normal_dimensions(host: HWND) -> Option<(i32, i32)> {
    let mut value = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe {
        GetWindowPlacement(host, &mut value).ok()?;
        let dpi = GetDpiForWindow(host).max(96) as i32;
        let rect = value.rcNormalPosition;
        Some((
            ((rect.right - rect.left) * 96 / dpi).max(500),
            ((rect.bottom - rect.top) * 96 / dpi).max(360),
        ))
    }
}

fn restore_dimensions(host: HWND, value: Settings) {
    unsafe {
        let monitor = MonitorFromWindow(host, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let dpi = GetDpiForWindow(host).max(96) as i32;
        let work = info.rcWork;
        let width = (value.width * dpi / 96).min(work.right - work.left);
        let height = (value.height * dpi / 96).min(work.bottom - work.top);
        let _ = SetWindowPos(
            host,
            None,
            0,
            0,
            width,
            height,
            SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

unsafe extern "system" fn main_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if let Some(result) = caption::handle(window, message, wparam, lparam) {
            return result;
        }
        match message {
            WM_MENUSELECT => command_menu::select(window, wparam, lparam),
            WM_INITMENUPOPUP | WM_UNINITMENUPOPUP => {
                command_menu::level(HMENU(wparam.0 as _), message == WM_INITMENUPOPUP)
            }
            WM_ENTERIDLE if wparam.0 == MSGF_MENU as usize && lparam.0 != 0 => {
                command_menu::popup_ready(HWND(lparam.0 as _));
            }
            WM_MEASUREITEM if wparam.0 == 0 && lparam.0 != 0 => {
                if command_menu::measure(window, &mut *(lparam.0 as *mut _)) {
                    return LRESULT(1);
                }
            }
            WM_DRAWITEM => {
                if wparam.0 == 0
                    && lparam.0 != 0
                    && command_menu::draw(window, &*(lparam.0 as *const _))
                {
                    return LRESULT(1);
                }
                if wparam.0 == find_bar::PANEL && lparam.0 != 0 {
                    find_bar::paint(&*(lparam.0 as *const _));
                    return LRESULT(1);
                }
                if wparam.0 == sidebar::PANEL && lparam.0 != 0 {
                    sidebar::paint_panel(&*(lparam.0 as *const DRAWITEMSTRUCT));
                    return LRESULT(1);
                }
                return appearance::paint_button(lparam);
            }
            WM_SYSCOMMAND if (wparam.0 & 0xfff0) == SC_KEYMENU as usize => {
                let section = match (lparam.0 as u8).to_ascii_lowercase() {
                    b'f' => Some(0),
                    b'e' => Some(1),
                    b'v' => Some(2),
                    b'h' => Some(4),
                    _ => None,
                };
                open_menu(section);
            }
            WM_ERASEBKGND => {
                let mut area = RECT::default();
                if GetClientRect(window, &mut area).is_ok() {
                    let dpi = GetDpiForWindow(window).max(96) as i32;
                    let dc = HDC(wparam.0 as *mut _);
                    let palette = appearance::current();
                    let footer = (area.bottom - 30 * dpi / 96).max(0);
                    FillRect(
                        dc,
                        &RECT {
                            bottom: footer,
                            ..area
                        },
                        appearance::surround_brush(),
                    );
                    FillRect(
                        dc,
                        &RECT {
                            top: footer,
                            ..area
                        },
                        appearance::brush(false),
                    );
                    caption::paint(window, dc);
                    for (index, frame) in FRAMES.get().into_iter().enumerate() {
                        if frame.right <= frame.left {
                            continue;
                        }
                        let pane = matches!(index, 1 | 2);
                        let edge = if pane {
                            palette.border
                        } else {
                            palette.quiet_border()
                        };
                        chrome_paint::frame(dc, frame, dpi, palette.chrome, edge);
                        if pane {
                            let y = frame.top + 37 * dpi / 96;
                            appearance::fill(
                                dc,
                                &RECT {
                                    left: frame.left + 1,
                                    right: frame.right - 1,
                                    top: y,
                                    bottom: y + 1,
                                },
                                palette.quiet_border(),
                            );
                        }
                    }
                    chrome::footer_line(
                        HDC(wparam.0 as *mut _),
                        area,
                        30 * dpi / 96,
                        10 * dpi / 96,
                    );
                }
                return LRESULT(1);
            }
            WM_CTLCOLORBTN => return appearance::button_background(),
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                // Keep status messages (including failed saves) at full contrast.
                let child = HWND(lparam.0 as *mut _);
                if message == WM_CTLCOLORSTATIC && secondary_label(child) {
                    return appearance::control_ink(
                        HDC(wparam.0 as *mut _),
                        false,
                        appearance::current().secondary(),
                    );
                }
                return appearance::control_color(
                    HDC(wparam.0 as *mut _),
                    message != WM_CTLCOLORSTATIC,
                );
            }
            WM_THEMECHANGED | WM_SYSCOLORCHANGE | WM_SETTINGCHANGE => {
                motion::stop();
                if message == WM_SETTINGCHANGE
                    && let Some(ed) = APP.with_borrow(|s| s.as_ref().map(|a| a.window.editor))
                {
                    editor::update_caret_width(ed);
                }
                app::system_appearance_changed();
                motion::warm();
                return DefWindowProcW(window, message, wparam, lparam);
            }
            WM_SIZE => {
                motion::stop();
                if wparam.0 == SIZE_MINIMIZED as usize {
                    APP.with_borrow_mut(|slot| {
                        if let Some(renderer) = slot.as_mut().and_then(|app| app.renderer.as_mut())
                        {
                            renderer.trim_inactive_layouts();
                        }
                    });
                    motion::trim();
                }
                layout(window);
                app::publish_outline();
                viewer::owner_position_changed(window);
                wallpaper::sync(window);
            }
            WM_MOVE => {
                sidebar::dismiss_tip();
                viewer::owner_position_changed(window);
                wallpaper::sync(window);
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let dpi = GetDpiForWindow(window).max(96) as i32;
                info.ptMinTrackSize.x = 500 * dpi / 96;
                info.ptMinTrackSize.y = 360 * dpi / 96;
            }
            WM_EXITSIZEMOVE => {
                app::mark_layout_changed();
                viewer::owner_position_changed(window);
            }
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
                if let Some(windows) = APP.with_borrow(|slot| slot.as_ref().map(|app| app.window)) {
                    apply_chrome_fonts(windows);
                    editor::update_gutter(windows.editor, true);
                    editor::update_caret_width(windows.editor);
                }
                // Coverage masks and icon bitmaps are rasterized for one
                // physical scale; drop them so the new monitor rebuilds its
                // own instead of accumulating stale sizes.
                chrome_paint::invalidate();
                layout(window);
                viewer::owner_position_changed(window);
            }
            WM_DROPFILES => {
                productivity::drop_files(wparam);
                return LRESULT(0);
            }
            WM_COMMAND if (wparam.0 >> 16) & 0xffff == editor::SCEN_CHANGE && lparam.0 != 0 => {
                match wparam.0 & 0xffff {
                    find_bar::QUERY | find_bar::VALUE => find_bar::changed(
                        window,
                        HWND(lparam.0 as *mut _),
                        wparam.0 & 0xffff == find_bar::QUERY,
                    ),
                    0 if APP.with_borrow(|slot| {
                        slot.as_ref()
                            .is_some_and(|app| app.window.editor.0 as isize == lparam.0)
                    }) =>
                    {
                        motion::stop();
                        motion::clear_save(window);
                        editor::update_gutter(HWND(lparam.0 as *mut _), false);
                        app::edited()
                    }
                    _ => (),
                }
            }
            WM_COMMAND if matches!(wparam.0 & 0xffff, find_bar::QUERY | find_bar::VALUE) => {
                find_bar::focus_changed()
            }
            STARTUP_UPDATE => update::check(window, true),
            WM_COMMAND => command(wparam.0 & 0xffff),
            WM_NOTIFY if lparam.0 != 0 => {
                let notification = lparam.0 as *mut NMHDR;
                if (*notification).code == editor::SCN_UPDATEUI {
                    app::style_source();
                    app::editor_scrolled();
                    footer::cursor();
                    find_bar::paint_source();
                    if let Some(window) =
                        APP.with_borrow(|slot| slot.as_ref().map(|app| app.window))
                    {
                        scrollbar::refresh(window.editor_scroll);
                    }
                } else if (*notification).code == NM_CUSTOMDRAW {
                    return LRESULT(sidebar::custom_draw(notification) as isize);
                } else {
                    sidebar::notification(notification);
                }
            }
            WM_ACTIVATE if wparam.0 & 0xffff != 0 => {
                app::sync_recent();
                app::check_external()
            }
            WM_ACTIVATE => sidebar::dismiss_tip(),
            WM_TIMER if wparam.0 == motion::TIMER => motion::expire(window),
            WM_TIMER if wparam.0 == motion::SAVE_TIMER => motion::expire_save(window),
            WM_TIMER if wparam.0 == footer::COUNT_TIMER => {
                let _ = KillTimer(Some(window), footer::COUNT_TIMER);
                footer::measure();
            }
            WM_TIMER if wparam.0 == footer::TIMER => footer::sample(window),
            WM_TIMER if wparam.0 == FIRST_FRAME_TIMER => (),
            WM_TIMER if wparam.0 == PARSE_TIMER => {
                let _ = KillTimer(Some(window), PARSE_TIMER);
                app::settle_title();
                app::submit_preview();
            }
            WM_TIMER if wparam.0 == draft::TIMER => app::backup_tick(window),
            WM_TIMER if wparam.0 == CLOSE_TIMER => app::finish_close(),
            WM_TIMER if wparam.0 == find_bar::TIMER => {
                let _ = KillTimer(Some(window), find_bar::TIMER);
                find_bar::timer();
            }
            WM_QUERYENDSESSION if lparam.0 & 1 != 0 => {
                if let Some(ok) = restart::capture() {
                    return LRESULT(ok as isize);
                }
                if restart::active() && app::dirty() {
                    return LRESULT(0);
                }
                return DefWindowProcW(window, message, wparam, lparam);
            }
            WM_ENDSESSION if lparam.0 & 1 != 0 && restart::captured() => {
                if wparam.0 == 0 {
                    restart::cancel();
                } else {
                    app::end_update_session();
                }
                return LRESULT(0);
            }
            WM_CLOSE => {
                motion::stop();
                app::request(Intent::Close)
            }
            WORK_READY => {
                app::receive_work();
                restart::finish(window);
            }
            STARTED => {
                restart::finish(window);
                if !restart::pending() {
                    app::recover_orphan();
                }
                APP.with_borrow(|slot| {
                    if let Some(app) = slot.as_ref() {
                        app.ready_for_input();
                    }
                });
            }
            HEARTBEAT => APP.with_borrow(|slot| {
                if let Some(app) = slot.as_ref() {
                    app.diagnostics.log.acknowledge(wparam.0 as u64);
                }
            }),
            WM_DESTROY => {
                motion::shutdown(window);
                wallpaper::clear();
                sidebar::clear_icons();
                // Child handles can be recycled by the next window, so no
                // remembered placement may survive this one.
                placement::forget();
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

fn apply_window_palette(window: Window) {
    use windows::Win32::UI::Controls::{TVM_SETBKCOLOR, TVM_SETLINECOLOR, TVM_SETTEXTCOLOR};
    let palette = appearance::current();
    editor::set_palette(window.editor, palette);
    let navigation = palette.navigation();
    sidebar::update_icons(
        unsafe { GetDpiForWindow(window.host) }.max(96) as i32,
        palette,
    );
    unsafe {
        for tree in [
            window.sidebar.workspace,
            window.sidebar.recent,
            window.sidebar.outline,
        ] {
            for (message, color) in [
                (TVM_SETBKCOLOR, navigation),
                (TVM_SETTEXTCOLOR, palette.ink),
                (TVM_SETLINECOLOR, navigation),
            ] {
                SendMessageW(tree, message, None, Some(LPARAM(color.rgb().0 as isize)));
            }
        }
    }
}

fn apply_chrome_fonts(window: Window) {
    window.formats.fonts(window.host);
    let font = chrome::font(window.host);
    // Match the regular toolbar weight to avoid heavy mixed-script captions.
    for control in [
        window.left_label,
        window.right_label,
        window.status,
        window.path,
        window.stats,
        window.cursor,
        window.editor_tab,
        window.preview_tab,
        window.split_tab,
        window.menu_button,
        window.open_button,
        window.save_button,
        window.find_button,
        window.appearance_button,
        window.sidebar.workspace_tab,
        window.sidebar.recent_tab,
        window.sidebar.outline_tab,
        window.sidebar.toggle,
        window.sidebar.open_folder,
        window.sidebar.workspace,
        window.sidebar.recent,
        window.sidebar.outline,
    ] {
        unsafe {
            SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
        }
    }
    let area = Geometry::of(window.host);
    let height = area.as_ref().map_or(30, |area| area.scale(30));
    // Reserve the marker gap in TreeView itself so hit testing follows the icons.
    let indent = area.map_or(24, |area| area.scale(24));
    for tree in [window.sidebar.workspace, window.sidebar.outline] {
        unsafe {
            SendMessageW(
                tree,
                windows::Win32::UI::Controls::TVM_SETINDENT,
                Some(WPARAM(indent as usize)),
                None,
            );
        }
    }
    sidebar::update_icons(
        unsafe { GetDpiForWindow(window.host) }.max(96) as i32,
        appearance::current(),
    );
    for tree in [
        window.sidebar.workspace,
        window.sidebar.recent,
        window.sidebar.outline,
    ] {
        unsafe {
            SendMessageW(
                tree,
                windows::Win32::UI::Controls::TVM_SETITEMHEIGHT,
                Some(WPARAM(height as usize)),
                None,
            );
        }
    }
}

const SPLIT_DRAG_TIMER: usize = 1;
const LEFT_BUTTON_HELD: usize = 1;

#[derive(Clone, Copy)]
enum DragTarget {
    Sidebar(i32),
    Panes(u32),
}

#[derive(Clone, Copy)]
struct SplitDrag {
    sidebar: bool,
    grab: i32,
    pending: Option<(HWND, DragTarget)>,
    moves: usize,
    layouts: usize,
}

thread_local! {
    static SPLIT_DRAG: std::cell::Cell<Option<SplitDrag>> = const { std::cell::Cell::new(None) };
}

fn sidebar_dragging() -> bool {
    SPLIT_DRAG.get().is_some_and(|drag| drag.sidebar)
}

fn queue_split_drag(host: HWND, splitter: HWND, area: &Geometry, x: i32, sidebar_drag: bool) {
    let Some(mut drag) = SPLIT_DRAG.get() else {
        return;
    };
    let target = if sidebar_drag {
        let edge = x - drag.grab + area.scale(3);
        DragTarget::Sidebar(
            ((edge * 96 + area.dpi / 2) / area.dpi)
                .clamp(settings::SIDEBAR_MIN, settings::SIDEBAR_MAX),
        )
    } else {
        let dock = APP.with_borrow(|slot| {
            slot.as_ref().map_or(0, |app| {
                if area.width < area.scale(900) && app.sidebar_overlay {
                    0
                } else if app.settings.sidebar_visible && area.width >= area.scale(900) {
                    sidebar::width(area, app.settings.sidebar_width) + area.scale(4)
                } else {
                    area.scale(sidebar::COLLAPSED)
                }
            })
        });
        let usable = (area.width - dock - 2 * area.scale(10) - area.scale(SPLIT_GAP)).max(1);
        let left = x - dock - area.scale(10) - area.scale(SPLIT_PAD) - drag.grab;
        let ratio = ((left * 1000 + usable / 2) / usable).clamp(180, 820) as u32;
        DragTarget::Panes(ratio)
    };
    let already_pending = drag.pending.replace((host, target)).is_some();
    drag.moves += 1;
    SPLIT_DRAG.set(Some(drag));
    if !already_pending && unsafe { SetTimer(Some(splitter), SPLIT_DRAG_TIMER, 16, None) } == 0 {
        flush_split_drag(splitter);
    }
}

fn flush_split_drag(splitter: HWND) {
    let _ = unsafe { KillTimer(Some(splitter), SPLIT_DRAG_TIMER) };
    if let Some(mut drag) = SPLIT_DRAG.get()
        && let Some((host, target)) = drag.pending.take()
    {
        SPLIT_DRAG.set(Some(drag));
        let changed = match target {
            DragTarget::Panes(ratio) => change_ratio(host, ratio),
            DragTarget::Sidebar(width) => app::resize_sidebar(host, width),
        };
        if changed && let Some(mut active) = SPLIT_DRAG.get() {
            active.layouts += 1;
            SPLIT_DRAG.set(Some(active));
        }
    }
}

fn finish_split_drag(splitter: HWND, released: bool) {
    if released {
        flush_split_drag(splitter);
    } else {
        let _ = unsafe { KillTimer(Some(splitter), SPLIT_DRAG_TIMER) };
    }
    if let Some(drag) = SPLIT_DRAG.take() {
        app::log_event(
            "splitter_drag",
            json!({
                "released": released, "mouse_moves": drag.moves, "layouts": drag.layouts,
            }),
        );
    }
}

const SPLIT_FADE_TIMER: usize = 2;
const FADE_STEPS: isize = 6;

// Animate only the narrow splitter HWND. The drag timer owns layout separately.
fn fade_splitter(window: HWND, inside: bool, renew: bool) {
    let previous = repaint::hot(window);
    repaint::hover(window, inside, renew);
    if previous != repaint::hot(window) {
        unsafe {
            SetTimer(Some(window), SPLIT_FADE_TIMER, 16, None);
        }
    }
}

unsafe extern "system" fn splitter_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let is_sidebar = GetDlgCtrlID(window) == SIDEBAR_SPLITTER as i32;
        match message {
            WM_LBUTTONDBLCLK => {
                // The second down replaces a drag. Discard pending movement
                // and keep capture until button-up: the reset can move the
                // splitter away from the pointer and expose the document.
                finish_split_drag(window, false);
                SetCapture(window);
                let _ = SetFocus(Some(window));
                if let Some(host) = App::host() {
                    if is_sidebar {
                        app::resize_sidebar(host, settings::SIDEBAR_DEFAULT);
                    } else {
                        change_ratio(host, settings::SPLIT_RATIO_DEFAULT);
                    }
                }
                repaint::control(window);
            }
            WM_LBUTTONDOWN => {
                SetCapture(window);
                SPLIT_DRAG.set(Some(SplitDrag {
                    sidebar: is_sidebar,
                    grab: i32::from(lparam.0 as i16),
                    pending: None,
                    moves: 0,
                    layouts: 0,
                }));
                let _ = SetFocus(Some(window));
                crate::repaint::control(window);
            }
            WM_LBUTTONUP | WM_CANCELMODE => {
                finish_split_drag(window, message == WM_LBUTTONUP);
                if GetCapture() == window {
                    let _ = ReleaseCapture();
                }
                crate::repaint::control(window);
            }
            WM_TIMER if wparam.0 == SPLIT_FADE_TIMER => {
                let hot = repaint::hot(window);
                let step = (GetWindowLongPtrW(window, GWLP_USERDATA) + if hot { 1 } else { -1 })
                    .clamp(0, FADE_STEPS);
                SetWindowLongPtrW(window, GWLP_USERDATA, step);
                if step == 0 || step == FADE_STEPS {
                    let _ = KillTimer(Some(window), SPLIT_FADE_TIMER);
                }
                repaint::control(window);
            }
            WM_MOUSELEAVE | WM_CAPTURECHANGED => {
                if message == WM_CAPTURECHANGED {
                    finish_split_drag(window, false);
                }
                let mut cursor = POINT::default();
                let inside = GetCursorPos(&mut cursor).is_ok() && WindowFromPoint(cursor) == window;
                fade_splitter(window, inside, true);
                repaint::control(window);
            }
            WM_NCDESTROY => {
                repaint::forget(window);
                return DefWindowProcW(window, message, wparam, lparam);
            }
            WM_TIMER if wparam.0 == SPLIT_DRAG_TIMER => flush_split_drag(window),
            WM_SIZE => {
                crate::repaint::control(window);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEMOVE if GetCapture() == window && wparam.0 & LEFT_BUTTON_HELD != 0 => {
                let Some(host) = App::host() else {
                    return LRESULT(0);
                };
                let mut cursor = POINT {
                    x: i32::from(lparam.0 as i16),
                    y: i32::from((lparam.0 >> 16) as i16),
                };
                if ClientToScreen(window, &mut cursor).as_bool()
                    && ScreenToClient(host, &mut cursor).as_bool()
                    && let Some(geometry) = Geometry::of(host)
                {
                    queue_split_drag(host, window, &geometry, cursor.x, is_sidebar);
                }
            }
            WM_MOUSEMOVE => fade_splitter(window, true, false),
            WM_KEYDOWN if wparam.0 == 0x25 || wparam.0 == 0x27 => {
                let current = APP.with_borrow(|slot| {
                    slot.as_ref().map(|app| {
                        (
                            app.window.host,
                            app.settings.ratio,
                            app.settings.sidebar_width,
                        )
                    })
                });
                if let Some((host, ratio, width)) = current {
                    let increment = if wparam.0 == 0x25 { -25 } else { 25 };
                    if is_sidebar {
                        app::resize_sidebar(
                            host,
                            (width + increment).clamp(settings::SIDEBAR_MIN, settings::SIDEBAR_MAX),
                        );
                    } else {
                        change_ratio(host, ratio.saturating_add_signed(increment).clamp(180, 820));
                    }
                }
            }
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                let mut area = RECT::default();
                if GetClientRect(window, &mut area).is_ok() {
                    let palette = appearance::current();
                    let base = palette.surround();
                    chrome_paint::buffered(dc, &area, base, |dc| {
                        let step = if GetCapture() == window {
                            FADE_STEPS
                        } else {
                            GetWindowLongPtrW(window, GWLP_USERDATA)
                        };
                        if step > 0 {
                            let dpi = GetDpiForWindow(window).max(96) as i32;
                            let width = (3 * dpi / 96).max(2);
                            let left = (area.right - width) / 2;
                            let inset = 10 * dpi / 96;
                            let line = RECT {
                                left,
                                right: left + width,
                                top: inset,
                                bottom: area.bottom - inset,
                            };
                            let ink = base.mix(palette.accent, (step * 100 / FADE_STEPS) as u16);
                            chrome_paint::rounded(dc, &line, 1.5, dpi, ink, None);
                        }
                    });
                }
                let _ = EndPaint(window, &paint);
            }
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

fn change_ratio(host: HWND, ratio: u32) -> bool {
    let changed = APP.with_borrow_mut(|slot| {
        let Some(app) = slot.as_mut() else {
            return false;
        };
        if app.settings.ratio == ratio || !app.show_editor || !app.show_preview {
            return false;
        }
        app.settings.ratio = ratio;
        true
    });
    if changed {
        app::mark_layout_changed();
        layout_window(host, LayoutCause::SplitDrag);
    }
    changed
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
                        app.preview_frame = preview::Frame::default();
                    }
                });
                crate::repaint::control(window);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                let mut viewport_changed = false;
                if let Some(area) = Geometry::of(window) {
                    let size = D2D_SIZE_U {
                        width: area.width.max(0) as u32,
                        height: area.height.max(0) as u32,
                    };
                    let painted = APP.with_borrow_mut(|slot| {
                        let Some(app) = slot.as_mut() else { return false };
                        if !app.show_preview { return false; }
                        let start = Instant::now();
                        if app.renderer.is_none() {
                            let font = &app.appearance.preview;
                            let renderer = Preview::new(font, &app.appearance.code).or_else(|error| {
                                if fonts::bundled(&font.family).is_none() { return Err(error); }
                                app.diagnostics.log.event("appearance_preview_font_failed", json!({"hresult": error.code().0}));
                                Preview::new(&appearance::Font::new("Microsoft YaHei UI", font.points), &app.appearance.code)
                            });
                            match renderer {
                                Ok(renderer) => {
                                    app.diagnostics.log.event("preview_backend_ready", json!({}));
                                    app.renderer = Some(renderer);
                                }
                                Err(error) => {
                                    app.diagnostics.log.event("preview_backend_failed", json!({"hresult": error.code().0}));
                                    return false;
                                }
                            }
                        }
                        app.update_preview_size(size.width, area.dpi, area.height as f32 * 96.0 / area.dpi as f32);
                        let (start_row, offset) = app.paint_origin();
                        let scene = preview::Scene {
                            background: app.background_image.as_ref().filter(|_|!app.appearance.background.global).map(|image| (app.background_revision, image, app.appearance.background.opacity)),
                            layout: &app.layout, revision: app.parsed_revision, visible_rows: &app.visible_rows, start: start_row, offset,
                            folded: &app.folded, details: &app.details, images: &app.assets.ready, image_revision: app.image_revision,
                            code_offsets: &app.code_offsets,
                            code_hover: &app.code_hover, code_copied: &app.code_copied,
                            code_drag_row: app.code_drag.map(|(rail, _)| rail.row),
                            number_style:app.effective_number_style(),matches: if app.find.preview {app.find.matches.clone()}else{Default::default()},selection: app.preview_selection, keyboard_index: app.preview_keyboard,
                        };
                        match app.renderer.as_mut().unwrap().draw(window, size, area.dpi as f32, scene) {
                            Ok(frame) => {
                                if let Some((reason, operation, applied)) = app.appearance_paint.take() {
                                    app.diagnostics.log.event("appearance_preview_drawn", json!({"reason": reason, "operation": operation, "background_drawn": frame.background_drawn,
                                        "layouts_built": frame.layouts_built, "layout_hits": frame.layout_hits,
                                        "since_apply_ms": applied.elapsed().as_secs_f64() * 1000.0,
                                        "draw_ms": start.elapsed().as_secs_f64() * 1000.0}));
                                }
                                if let Some(error) = frame.background_error {
                                    app.diagnostics.log.event("appearance_background_upload_failed", json!({"hresult": error}));
                                }
                                viewport_changed = app.drawn_blocks != frame.count;
                                let mut changed=app.record_preview_geometry(&frame);
 if app.find.reveal && app.find.preview && let Some((row,bounds))=frame.hit_bounds{
 app.find.reveal=false;
 // A single code block can exceed both viewport dimensions.
 let safe_bottom=(app.preview_height-110.0).max(app.preview_height*0.5);
 if bounds.bottom>safe_bottom{
 app.preview_offset+=(bounds.top-40.0).max(0.0);
 changed=true;
 }
 if let Some(offset)=frame.reveal_code(row,bounds,app.code_offsets.get(&row).copied().unwrap_or_default()){
 app.code_offsets.insert(row,offset);
 changed=true;
 }
 }
 if changed {
                                    crate::repaint::control(window);
                                }
                                app.drawn_blocks = frame.count;
                                if app.drawn_pending != frame.assets_pending {
                                    app.drawn_pending = frame.assets_pending;
                                    app.diagnostics.log.event("preview_assets_pending", json!({"count": frame.assets_pending, "row": app.preview_start}));
                                }
                                if app.drawn_graphics != frame.graphics_drawn {
                                    app.drawn_graphics = frame.graphics_drawn;
                                    app.diagnostics.log.event("preview_graphics_drawn", json!({"count": frame.graphics_drawn}));
                                }
                                if app.drawn_revision != app.parsed_revision {
                                    app.drawn_revision = app.parsed_revision;
                                    app.diagnostics.log.event("preview_first_draw", json!({
                                        "revision": app.parsed_revision, "blocks_drawn": app.drawn_blocks, "draw_ms": start.elapsed().as_secs_f64() * 1000.0,
                                        "text_layouts_built": frame.layouts_built, "text_layout_hits": frame.layout_hits,
                                    }));
                                }
                                if frame.layout_hits > 0 && app.layout_reuse_revision != app.parsed_revision {
                                    app.layout_reuse_revision = app.parsed_revision;
                                    app.diagnostics.log.event("preview_text_layout_reused", json!({
                                        "revision": app.parsed_revision, "hits": frame.layout_hits, "built": frame.layouts_built,
                                        "draw_ms": start.elapsed().as_secs_f64() * 1000.0,
                                    }));
                                }
                                app.preview_frame = frame;
                                scrollbar::refresh(app.window.preview_scroll);
                                true
                            }
                            Err(error) => {
                                app.preview_frame = preview::Frame::default();
                                app.diagnostics.log.event("preview_draw_failed", json!({"hresult": error.code().0}));
                                false
                            }
                        }
                    });
                    if !painted {
                        FillRect(dc, &paint.rcPaint, appearance::brush(true));
                    }
                }
                let _ = EndPaint(window, &paint);
                motion::after_preview();
                if viewport_changed {
                    app::queue_images();
                }
            }
            WM_MOUSEWHEEL => {
                app::preview_code_hover(None);
                app::wheel((wparam.0 >> 16) as i16);
            }
            WM_LBUTTONDOWN => {
                let (x, y) = preview_point(window, lparam);
                if GetKeyState(0x12) < 0 && GetKeyState(0x11) >= 0 {
                    APP.with_borrow_mut(|s| {
                        if let Some(a) = s.as_mut() {
                            a.source_click = Some((a.revision, x, y));
                        }
                    });
                    SetCapture(window);
                    return LRESULT(0);
                }
                let _ = SetFocus(Some(window));
                if app::preview_begin_selection(x, y) {
                    SetCapture(window);
                }
            }
            WM_MOUSEMOVE => {
                let (x, y) = preview_point(window, lparam);
                if GetCapture() == window {
                    app::preview_move_selection(x, y);
                }
                app::preview_code_hover(Some((x, y)));
                let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: window,
                    dwHoverTime: 0,
                });
            }
            WM_MOUSELEAVE => app::preview_code_hover(None),
            WM_TIMER if wparam.0 == app::SCROLL_TIMER => {
                // One shot: only a presented intermediate frame schedules another.
                let _ = KillTimer(Some(window), app::SCROLL_TIMER);
                repaint::control(window);
            }
            WM_TIMER if matches!(wparam.0, app::CODE_HOVER_TIMER | app::CODE_COPY_TIMER) => {
                app::preview_code_timer(window, wparam.0);
            }
            WM_CAPTURECHANGED => app::clear_preview_capture(),
            WM_CONTEXTMENU if lparam.0 != -1 => {
                let screen = POINT {
                    x: i32::from(lparam.0 as i16),
                    y: i32::from((lparam.0 >> 16) as i16),
                };
                let mut point = screen;
                if ScreenToClient(window, &mut point).as_bool() {
                    let dpi = GetDpiForWindow(window).max(96) as f32;
                    app::preview_context_menu(
                        point.x as f32 * 96.0 / dpi,
                        point.y as f32 * 96.0 / dpi,
                        screen,
                    );
                }
            }
            WM_KEYDOWN if wparam.0 == 0x09 => app::preview_traverse(GetKeyState(0x10) < 0),
            WM_KEYDOWN if matches!(wparam.0, 0x21..=0x24 | 0x26 | 0x28) => scrollbar::key(wparam.0),
            WM_KEYDOWN if matches!(wparam.0, 0x0d | 0x20) => app::preview_activate(),
            WM_KEYDOWN if wparam.0 == 0x43 && GetKeyState(0x11) < 0 => {
                app::copy_preview_selection()
            }
            WM_SETCURSOR if (lparam.0 as u16) == HTCLIENT as u16 => {
                let mut point = POINT::default();
                let dpi = GetDpiForWindow(window).max(96) as f32;
                if GetCursorPos(&mut point).is_ok()
                    && ScreenToClient(window, &mut point).as_bool()
                    && app::preview_target(point.x as f32 * 96.0 / dpi, point.y as f32 * 96.0 / dpi)
                        .is_some()
                    && let Ok(cursor) = LoadCursorW(None, IDC_HAND)
                {
                    SetCursor(Some(cursor));
                    return LRESULT(1);
                }
                return DefWindowProcW(window, message, wparam, lparam);
            }
            WM_LBUTTONUP => {
                let (x, y) = preview_point(window, lparam);
                if let Some((revision, down_x, down_y)) =
                    APP.with_borrow_mut(|s| s.as_mut()?.source_click.take())
                {
                    if GetCapture() == window {
                        let _ = ReleaseCapture();
                    }
                    if (x - down_x).abs() <= 4.
                        && (y - down_y).abs() <= 4.
                        && let Some((current, span)) = app::jump::hit(down_x, down_y)
                        && current == revision
                    {
                        app::jump::edit_at(revision, span);
                    }
                    return LRESULT(0);
                }
                let selected = app::preview_end_selection(x, y);
                if windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() == window {
                    let _ = ReleaseCapture();
                }
                if !selected {
                    app::preview_click(x, y);
                }
            }
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

fn preview_point(window: HWND, lparam: LPARAM) -> (f32, f32) {
    let dpi = unsafe { GetDpiForWindow(window).max(96) } as f32;
    (
        f32::from(lparam.0 as i16) * 96.0 / dpi,
        f32::from((lparam.0 >> 16) as i16) * 96.0 / dpi,
    )
}
