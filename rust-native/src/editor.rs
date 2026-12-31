use std::ffi::CString;

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Input::Ime::{GCS_COMPSTR, ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext},
        WindowsAndMessaging::{SPI_GETCARETWIDTH, SendMessageW, SystemParametersInfoW},
    },
};

use crate::{
    appearance::{Font, Palette},
    editing::{Edit, Selection},
};

const SCI_SETTEXT: u32 = 2181;
const SCI_GETTEXT: u32 = 2182;
const SCI_GETTEXTLENGTH: u32 = 2183;
const SCI_SETCODEPAGE: u32 = 2037;
const SCI_SETMARGINLEFT: u32 = 2155;
const SCI_SETMARGINTYPEN: u32 = 2240;
const SCI_SETMARGINWIDTHN: u32 = 2242;
const SCI_STYLESETFORE: u32 = 2051;
const SCI_STYLESETBACK: u32 = 2052;
const SCI_STYLESETSIZE: u32 = 2055;
const SCI_STYLESETFONT: u32 = 2056;
const SCI_STYLECLEARALL: u32 = 2050;
const SCI_SETSELFORE: u32 = 2067;
const SCI_SETSELBACK: u32 = 2068;
const SCI_SETCARETFORE: u32 = 2069;
const SCI_SETCARETWIDTH: u32 = 2188;
const SCI_SETCARETLINEHIGHLIGHTSUBLINE: u32 = 2774;
const SCI_SETCARETLINEVISIBLEALWAYS: u32 = 2655;
const SCI_SETELEMENTCOLOUR: u32 = 2753;
const SCI_RESETELEMENTCOLOUR: u32 = 2755;
const SC_ELEMENT_SELECTION_INACTIVE_BACK: usize = 17;
const SC_ELEMENT_CARET_LINE_BACK: usize = 50;
pub const SCI_POINTYFROMPOSITION: u32 = 2165;
pub const SCI_POINTXFROMPOSITION: u32 = 2164;
const SCI_GETLINEENDPOSITION: u32 = 2136;
const SCI_POSITIONBEFORE: u32 = 2417;
pub const SCI_TEXTHEIGHT: u32 = 2279;
const SCI_TEXTWIDTH: u32 = 2276;
const SCI_SETWRAPMODE: u32 = 2268;
const SC_WRAP_WHITESPACE: usize = 3;
const SCI_SETTECHNOLOGY: u32 = 2630;
const SC_TECHNOLOGY_DEFAULT: usize = 0;
const SC_TECHNOLOGY_DIRECTWRITE: usize = 1;
const SCI_SETIMEINTERACTION: u32 = 2678;
const SCI_EMPTYUNDOBUFFER: u32 = 2175;
const SCI_SETMARGINS: u32 = 2252;
const SCI_GETEOLMODE: u32 = 2030;
pub const SCI_LINEFROMPOSITION: u32 = 2166;
pub const SCI_POSITIONFROMLINE: u32 = 2167;
const SCI_LINELENGTH: u32 = 2350;
const SCI_GETLINE: u32 = 2153;
const SCI_GETREADONLY: u32 = 2140;
const SCI_SETEOLMODE: u32 = 2031;
const SCI_SETSAVEPOINT: u32 = 2014;
const SCI_GETMODIFY: u32 = 2159;
pub const SCI_GETFIRSTVISIBLELINE: u32 = 2152;
pub const SCI_DOCLINEFROMVISIBLE: u32 = 2221;
const SCI_VISIBLEFROMDOCLINE: u32 = 2220;
const SCI_SETFIRSTVISIBLELINE: u32 = 2613;
const SCI_SCROLLVERTICAL: u32 = 2817;
pub const SCI_LINESONSCREEN: u32 = 2370;
const SCI_GETLINECOUNT: u32 = 2154;
const SCI_WRAPCOUNT: u32 = 2235;
const SCI_SETVSCROLLBAR: u32 = 2280;
const SCI_SETHSCROLLBAR: u32 = 2130;
const SCI_SETTARGETRANGE: u32 = 2686;
const SCI_REPLACETARGET: u32 = 2194;
const SCI_BEGINUNDOACTION: u32 = 2078;
const SCI_ENDUNDOACTION: u32 = 2079;
const SCI_GETCURRENTPOS: u32 = 2008;
const SCI_GETANCHOR: u32 = 2009;
const SCI_SETSEL: u32 = 2160;
const SCI_GETSELECTIONS: u32 = 2570;
const SCI_SELECTIONISRECTANGLE: u32 = 2372;
const SCI_REPLACETARGETMINIMAL: u32 = 2779;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    // History follows the active caret. Reading positions and reloads keep
    // the top source line and its wrapped row even if the caret is offscreen.
    top: Option<(usize, usize)>,
    caret: usize,
    anchor: usize,
}

pub const SCEN_CHANGE: usize = 768;
pub const SCN_UPDATEUI: u32 = 2007;

pub fn configure(editor: HWND) {
    call(editor, SCI_SETTECHNOLOGY, SC_TECHNOLOGY_DIRECTWRITE, 0);
    call(editor, SCI_SETCODEPAGE, 65001, 0);
    call(editor, SCI_SETIMEINTERACTION, 1, 0);
    call(editor, SCI_STYLESETFONT, 32, c"Consolas".as_ptr() as isize);
    call(editor, SCI_STYLESETSIZE, 32, 12);
    call(editor, SCI_STYLECLEARALL, 0, 0);
    call(editor, SCI_SETMARGINS, 1, 0);
    call(editor, SCI_SETMARGINTYPEN, 0, 1);
    update_gutter(editor, true);
    // SC_WRAP_WORD also breaks at style boundaries. Our deferred color pass
    // would change the wrap count without updating Scintilla's display rows,
    // leaving magenta phantom rows or clipping text. Keep the unstyled break
    // rules (whitespace, then character fallback) independent of color runs.
    call(editor, SCI_SETWRAPMODE, SC_WRAP_WHITESPACE, 0);
    call(editor, SCI_SETVSCROLLBAR, 0, 0);
    call(editor, SCI_SETHSCROLLBAR, 0, 0);
    // Let Scintilla paint below selection and search indicators. Highlight
    // just the active display row, even for a paragraph many screens long.
    call(editor, SCI_SETCARETLINEHIGHLIGHTSUBLINE, 1, 0);
    call(editor, SCI_SETCARETLINEVISIBLEALWAYS, 1, 0);
    update_caret_width(editor);
}

fn caret_width(dpi: u32, system: u32) -> usize {
    ((dpi.max(96) * 2 + 48) / 96).max(system).min(20) as usize
}

pub fn update_caret_width(editor: HWND) {
    let mut system = 1_u32;
    let dpi = unsafe {
        // Preserve a wider accessibility preference and the native blink
        // period. Scintilla expects a physical pixel width.
        let _ = SystemParametersInfoW(
            SPI_GETCARETWIDTH,
            0,
            Some((&raw mut system).cast()),
            Default::default(),
        );
        windows::Win32::UI::HiDpi::GetDpiForWindow(editor)
    };
    call(editor, SCI_SETCARETWIDTH, caret_width(dpi, system), 0);
}

pub fn scroll_state(editor: HWND) -> (usize, usize, usize) {
    let start = call(editor, SCI_GETFIRSTVISIBLELINE, 0, 0).max(0) as usize;
    let page = call(editor, SCI_LINESONSCREEN, 0, 0).max(1) as usize;
    let last = call(editor, SCI_GETLINECOUNT, 0, 0)
        .saturating_sub(1)
        .max(0) as usize;
    let display = call(editor, SCI_VISIBLEFROMDOCLINE, last, 0).max(0) as usize;
    let wrapped = call(editor, SCI_WRAPCOUNT, last, 0).max(1) as usize;
    (
        start,
        display.saturating_add(wrapped).saturating_sub(page),
        page,
    )
}

pub fn scroll_display(editor: HWND, line: usize) {
    call(editor, SCI_SETFIRSTVISIBLELINE, line, 0);
}

pub fn set_font(editor: HWND, font: &Font) {
    let (family, technology) = if let Some(bundled) = crate::fonts::bundled(&font.family) {
        match bundled.register_editor() {
            Ok(()) => (bundled.family, SC_TECHNOLOGY_DEFAULT),
            Err(error) => {
                crate::app::log_event(
                    "appearance_editor_font_failed",
                    serde_json::json!({"font": bundled.id, "hresult": error.code().0}),
                );
                ("Consolas", SC_TECHNOLOGY_DIRECTWRITE)
            }
        }
    } else {
        (font.family.as_str(), SC_TECHNOLOGY_DIRECTWRITE)
    };
    let Ok(family) = CString::new(family) else {
        return;
    };
    let first = first_source_line(editor);
    // Scintilla's DirectWrite backend uses the system font collection. The
    // process-private GDI resource is scoped to bundled-font selections.
    call(editor, SCI_SETTECHNOLOGY, technology, 0);
    // All source styles must keep identical metrics, including bundled GDI fonts.
    for style in [0, 32, 33].into_iter().chain(crate::source_style::ids()) {
        call(editor, SCI_STYLESETFONT, style, family.as_ptr() as isize);
        call(editor, SCI_STYLESETSIZE, style, font.points as isize);
    }
    update_gutter(editor, true);
    scroll_to_source(editor, first);
}

// Default settings can skip set_font. Both startup and later changes must
// leave space after the digits. Only remeasure when the digit count changes.
pub fn update_gutter(editor: HWND, force: bool) {
    thread_local! {
        static DIGITS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    let lines = call(editor, SCI_GETLINECOUNT, 0, 0).max(1);
    let digits = (lines.ilog10() + 1).max(4);
    if DIGITS.replace(digits) == digits && !force {
        return;
    }
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(editor) }.max(96) as isize;
    let sample = CString::new("9".repeat(digits as usize)).unwrap();
    let width = call(editor, SCI_TEXTWIDTH, 33, sample.as_ptr() as isize);
    call(
        editor,
        SCI_SETMARGINWIDTHN,
        0,
        (width + 2).max(40 * dpi / 96),
    );
    call(editor, SCI_SETMARGINLEFT, 0, 1 + 5 * dpi / 96);
}

pub fn set_palette(editor: HWND, palette: Palette) {
    for (style, ink) in crate::source_style::colors(palette) {
        call(editor, SCI_STYLESETFORE, style, ink.rgb().0 as isize);
        call(
            editor,
            SCI_STYLESETBACK,
            style,
            palette.editor.rgb().0 as isize,
        );
    }
    for style in [0, 32, 33] {
        let ink = if style == 33 {
            palette.gutter_ink()
        } else {
            palette.ink
        };
        call(editor, SCI_STYLESETFORE, style, ink.rgb().0 as isize);
        call(
            editor,
            SCI_STYLESETBACK,
            style,
            palette.editor.rgb().0 as isize,
        );
    }
    // A forced selection foreground makes Scintilla split text runs at both
    // selection edges. GDI then rounds glyph origins differently on wrapped
    // rows, shifting even unselected text. Tint only the background in normal
    // themes. Respect a distinct system text colour in high contrast mode.
    let selection = palette.source_selection();
    call(
        editor,
        SCI_SETSELFORE,
        usize::from(palette.high_contrast() && palette.ink != palette.selected_ink),
        palette.selected_ink.rgb().0 as isize,
    );
    call(editor, SCI_SETSELBACK, 1, selection.rgb().0 as isize);
    call(
        editor,
        SCI_SETCARETFORE,
        palette.caret_ink().rgb().0 as usize,
        0,
    );
    if palette.high_contrast() {
        call(
            editor,
            SCI_RESETELEMENTCOLOUR,
            SC_ELEMENT_SELECTION_INACTIVE_BACK,
            0,
        );
        call(
            editor,
            SCI_RESETELEMENTCOLOUR,
            SC_ELEMENT_CARET_LINE_BACK,
            0,
        );
    } else {
        let inactive = selection.mix(palette.editor, 25);
        call(
            editor,
            SCI_SETELEMENTCOLOUR,
            SC_ELEMENT_SELECTION_INACTIVE_BACK,
            (0xff00_0000 | inactive.rgb().0) as isize,
        );
        let color = 0xff00_0000 | palette.caret_line().rgb().0;
        call(
            editor,
            SCI_SETELEMENTCOLOUR,
            SC_ELEMENT_CARET_LINE_BACK,
            color as isize,
        );
    }
}

pub fn set_text(editor: HWND, text: &str) {
    let newline = text
        .bytes()
        .position(|value| value == b'\r' || value == b'\n')
        .map(|index| &text.as_bytes()[index..]);
    let mode = match newline {
        Some(value) if value.starts_with(b"\r\n") => 0,
        Some(value) if value.starts_with(b"\r") => 1,
        _ => 2,
    };
    let text = CString::new(text).expect("the loader rejects NUL and the new document is trusted");
    call(editor, SCI_SETEOLMODE, mode, 0);
    call(editor, SCI_SETTEXT, 0, text.as_ptr() as isize);
    call(editor, SCI_EMPTYUNDOBUFFER, 0, 0);
    mark_saved(editor);
}

pub fn length(editor: HWND) -> usize {
    call(editor, SCI_GETTEXTLENGTH, 0, 0).max(0) as usize
}
pub fn snapshot(editor: HWND) -> String {
    let length = length(editor);
    let mut buffer = vec![0_u8; length + 1];
    call(
        editor,
        SCI_GETTEXT,
        buffer.len(),
        buffer.as_mut_ptr() as isize,
    );
    buffer.truncate(length);
    String::from_utf8_lossy(&buffer).into_owned()
}

pub fn mark_saved(editor: HWND) {
    call(editor, SCI_SETSAVEPOINT, 0, 0);
}

pub fn is_dirty(editor: HWND) -> bool {
    call(editor, SCI_GETMODIFY, 0, 0) != 0
}

pub fn composing(window: HWND) -> bool {
    unsafe {
        let context = ImmGetContext(window);
        if context.is_invalid() {
            return false;
        }
        let active = ImmGetCompositionStringW(context, GCS_COMPSTR, None, 0) > 0;
        let _ = ImmReleaseContext(window, context);
        active
    }
}

pub fn selection(editor: HWND) -> Selection {
    Selection {
        anchor: call(editor, SCI_GETANCHOR, 0, 0).max(0) as usize,
        caret: call(editor, SCI_GETCURRENTPOS, 0, 0).max(0) as usize,
    }
}

pub fn selected_text(editor: HWND) -> Option<String> {
    const SCI_GETSELTEXT: u32 = 2161;
    if !single_selection(editor) {
        return None;
    }
    // Scintilla 5.6.9 reports the payload length without the terminator.
    // Reserve one extra byte and retain the final UTF-8 code point.
    let size = usize::try_from(call(editor, SCI_GETSELTEXT, 0, 0)).ok()?;
    if size == 0 {
        return None;
    }
    let mut bytes = vec![0u8; size.checked_add(1)?];
    call(editor, SCI_GETSELTEXT, 0, bytes.as_mut_ptr() as isize);
    bytes.pop();
    String::from_utf8(bytes).ok()
}

pub fn single_selection(editor: HWND) -> bool {
    call(editor, SCI_GETSELECTIONS, 0, 0) == 1 && call(editor, SCI_SELECTIONISRECTANGLE, 0, 0) == 0
}

pub fn select(editor: HWND, selection: Selection) {
    call(
        editor,
        SCI_SETSEL,
        selection.anchor,
        selection.caret as isize,
    );
}

pub fn enter_list(editor: HWND) -> bool {
    let sel = selection(editor);
    if sel.anchor != sel.caret
        || !single_selection(editor)
        || call(editor, SCI_GETREADONLY, 0, 0) != 0
    {
        return false;
    }
    let line = call(editor, SCI_LINEFROMPOSITION, sel.caret, 0) as usize;
    let start = call(editor, SCI_POSITIONFROMLINE, line, 0) as usize;
    let len = call(editor, SCI_LINELENGTH, line, 0).max(0) as usize;
    if len < 2 || start > sel.caret {
        return false;
    }
    let mut bytes = vec![0u8; len + 1];
    call(editor, SCI_GETLINE, line, bytes.as_mut_ptr() as isize);
    let Ok(value) = std::str::from_utf8(&bytes[..len]) else {
        return false;
    };
    let value = value.trim_end_matches(['\r', '\n']);
    let eol = match call(editor, SCI_GETEOLMODE, 0, 0) {
        0 => "\r\n",
        1 => "\r",
        _ => "\n",
    };
    let Some(mut edit) = crate::editing::list_enter(value, sel.caret - start, eol, |indent| {
        // Only trust the index for the exact snapshot. Typing can outrun parsing.
        if let Some(found) = crate::app::APP.with_borrow(|slot| {
            let app = slot.as_ref()?;
            (app.parsed_revision == Some(app.revision)).then(|| app.layout.is_list_line(line))
        }) {
            return found;
        }
        // Ordinary Enter never copies the document. Only a candidate marker
        // needs preceding block context; later lines cannot close an open fence here.
        let end = start + value.len();
        let mut prefix = vec![0u8; end + 1];
        call(
            editor,
            SCI_GETTEXT,
            prefix.len(),
            prefix.as_mut_ptr() as isize,
        );
        std::str::from_utf8(&prefix[..end])
            .is_ok_and(|s| wimd_markdown::starts_list_item(s, start + indent))
    }) else {
        return false;
    };
    edit.range.start += start;
    edit.range.end += start;
    edit.selection.anchor += start;
    edit.selection.caret += start;
    apply_edit(editor, &edit, false);
    true
}

pub fn apply_edit(editor: HWND, edit: &Edit, preserve_scroll: bool) {
    let first = call(editor, SCI_GETFIRSTVISIBLELINE, 0, 0);
    call(editor, SCI_BEGINUNDOACTION, 0, 0);
    call(
        editor,
        SCI_SETTARGETRANGE,
        edit.range.start,
        edit.range.end as isize,
    );
    call(
        editor,
        SCI_REPLACETARGETMINIMAL,
        edit.text.len(),
        edit.text.as_ptr() as isize,
    );
    select(editor, edit.selection);
    call(editor, SCI_ENDUNDOACTION, 0, 0);
    if preserve_scroll && first >= 0 {
        call(editor, SCI_SETFIRSTVISIBLELINE, first as usize, 0);
    }
}

pub fn first_source_line(editor: HWND) -> usize {
    let display = call(editor, SCI_GETFIRSTVISIBLELINE, 0, 0).max(0) as usize;
    call(editor, SCI_DOCLINEFROMVISIBLE, display, 0).max(0) as usize
}

pub fn view(editor: HWND) -> View {
    let first_line = first_source_line(editor);
    let top = call(editor, SCI_GETFIRSTVISIBLELINE, 0, 0);
    let wrapped = (top - call(editor, SCI_VISIBLEFROMDOCLINE, first_line, 0)).max(0) as usize;
    View {
        top: Some((first_line, wrapped)),
        caret: call(editor, SCI_GETCURRENTPOS, 0, 0).max(0) as usize,
        anchor: call(editor, SCI_GETANCHOR, 0, 0).max(0) as usize,
    }
}

impl View {
    pub fn centered(Selection { caret, anchor }: Selection) -> Self {
        Self {
            top: None,
            caret,
            anchor,
        }
    }

    pub fn reading(first_line: usize, caret: usize) -> Self {
        Self {
            top: Some((first_line, 0)),
            caret,
            anchor: caret,
        }
    }
}

pub fn restore_view(editor: HWND, text: &str, view: View, new_document: bool) {
    let anchor = text.floor_char_boundary(view.anchor.min(text.len()));
    let caret = text.floor_char_boundary(view.caret.min(text.len()));
    call(editor, SCI_SETSEL, anchor, caret as isize);
    let Some((first_line, wrapped)) = view.top else {
        center_rows(editor, caret, None, new_document);
        return;
    };
    let lines = call(editor, SCI_GETLINECOUNT, 0, 0).max(1) as usize;
    let line = first_line.min(lines - 1);
    let start = call(editor, SCI_VISIBLEFROMDOCLINE, line, 0).max(0) as usize;
    let offset = if wrapped > 0 {
        let count = call(editor, SCI_WRAPCOUNT, line, 0).max(1) as usize;
        wrapped.min(count - 1)
    } else {
        0
    };
    scroll_display(editor, start + offset);
}

pub fn line_end(editor: HWND, line: usize) -> usize {
    call(editor, SCI_GETLINEENDPOSITION, line, 0).max(0) as usize
}

pub fn reveal_source(editor: HWND, span: &std::ops::Range<usize>) {
    // The exclusive end can coincide with the next wrap. The last character
    // may be multibyte, so ask Scintilla for its start rather than subtracting 1.
    let last = if span.is_empty() {
        span.start
    } else {
        call(editor, SCI_POSITIONBEFORE, span.end, 0) as usize
    };
    center_rows(editor, span.start, Some(last), false);
}

fn center_rows(editor: HWND, caret: usize, last: Option<usize>, new_document: bool) {
    // SCI_VERTICALCENTRECARET centers the first row of a logical line.
    // Measure the actual wrapped caret row after restoring the selection.
    // Scintilla clamps the new top at EOF without adding trailing space.
    let height = call(editor, SCI_TEXTHEIGHT, 0, 0).max(1);
    let row = |pos: usize| call(editor, SCI_POINTYFROMPOSITION, 0, pos as isize).div_euclid(height);
    let first = row(caret);
    let page = call(editor, SCI_LINESONSCREEN, 0, 0).max(1);
    let rows = if let Some(last) = last {
        let end = row(last);
        if first >= 0 && end < page {
            return; // All highlighted rows are visible. Keep the reading position.
        }
        (end - first + 1).max(1)
    } else {
        1
    };
    let top = call(editor, SCI_GETFIRSTVISIBLELINE, 0, 0);
    // Keep the clicked position visible even when the range exceeds a page.
    let target = top + first - (page - rows + 1).max(0) / 2;
    if new_document {
        // SCI_SETTEXT leaves the display map temporarily one row per line.
        // Keep the provisional top at or before the caret's logical line.
        // A real scroll clears Scintilla's pending wrap anchor, so first
        // position the viewport, then attach the exact signed row offset.
        // The normal visible/idle wrap passes refine it without a full reflow.
        let line = call(editor, SCI_LINEFROMPOSITION, caret, 0) as usize;
        let start = call(editor, SCI_VISIBLEFROMDOCLINE, line, 0);
        scroll_display(editor, target.min(start).max(0) as usize);
        call(editor, SCI_SCROLLVERTICAL, line, target - start);
    } else if target.max(0) != top {
        scroll_display(editor, target.max(0) as usize);
    }
}

pub fn middle_source_line(editor: HWND) -> usize {
    let display = call(editor, SCI_GETFIRSTVISIBLELINE, 0, 0).max(0) as usize;
    let count = call(editor, SCI_LINESONSCREEN, 0, 0).max(0) as usize;
    call(
        editor,
        SCI_DOCLINEFROMVISIBLE,
        display.saturating_add(count / 2),
        0,
    )
    .max(0) as usize
}

pub fn scroll_to_source(editor: HWND, line: usize) {
    let display = call(editor, SCI_VISIBLEFROMDOCLINE, line, 0).max(0) as usize;
    call(editor, SCI_SETFIRSTVISIBLELINE, display, 0);
}

pub fn replace_marker(editor: HWND, offset: usize, value: u8) -> bool {
    if call(editor, SCI_GETREADONLY, 0, 0) != 0 {
        return false;
    }
    // Using the target range leaves the user selection and caret in place.
    call(editor, SCI_BEGINUNDOACTION, 0, 0);
    call(editor, SCI_SETTARGETRANGE, offset, (offset + 1) as isize);
    let replaced = call(
        editor,
        SCI_REPLACETARGET,
        1,
        std::ptr::from_ref(&value) as isize,
    );
    call(editor, SCI_ENDUNDOACTION, 0, 0);
    replaced == 1
}

pub(crate) fn call(window: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

#[test]
fn caret_scales_and_respects_a_wider_system_setting() {
    assert_eq!(caret_width(96, 1), 2);
    assert_eq!(caret_width(120, 1), 3);
    assert_eq!(caret_width(144, 1), 3);
    assert_eq!(caret_width(192, 1), 4);
    assert_eq!(caret_width(96, 6), 6);
}
