//! User appearance preferences and shared native control colors.

use std::{cell::RefCell, path::Path};

use serde_json::{Value, json};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT},
        Graphics::{Direct2D::Common::D2D1_COLOR_F, Dwm::*, Gdi::*},
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            Controls::{
                DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, ODT_BUTTON,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

use crate::{
    document::{self, Failure},
    settings,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Font {
    pub family: String,
    pub points: u16,
}

impl Font {
    pub fn new(family: &str, points: u16) -> Self {
        Self {
            family: family.into(),
            points,
        }
    }

    pub fn dips(&self) -> f32 {
        f32::from(self.points) * 96.0 / 72.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appearance {
    pub theme: Theme,
    pub editor: Font,
    pub preview: Font,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            editor: Font::new("Consolas", 12),
            preview: Font::new("Microsoft YaHei UI", 12),
        }
    }
}

fn decode(bytes: &[u8]) -> Option<Appearance> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    value.as_object()?;
    let mut appearance = Appearance {
        theme: match value["theme"].as_str() {
            Some("light") => Theme::Light,
            Some("dark") => Theme::Dark,
            _ => Theme::System,
        },
        ..Default::default()
    };
    for (name, font) in [
        ("editor", &mut appearance.editor),
        ("preview", &mut appearance.preview),
    ] {
        let data = &value[name];
        if let Some(family) = data["family"].as_str().filter(|name| {
            !name.trim().is_empty()
                && name.encode_utf16().count() <= 31
                && !name.chars().any(char::is_control)
        }) {
            font.family = family.into();
        }
        if let Some(points) = data["points"]
            .as_u64()
            .filter(|points| (8..=48).contains(points))
        {
            font.points = points as u16;
        }
    }
    Some(appearance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_settings_edit_merges_fields_in_the_native_profile() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("native");
        let old = Appearance::default();
        let dark = Appearance {
            theme: Theme::Dark,
            ..old.clone()
        };
        let mut large = old.clone();
        large.preview.points = 18;
        assert_eq!(load(&profile).unwrap(), (old.clone(), false));
        assert_eq!(
            save(&profile, old.clone(), dark, |_| {}).unwrap().theme,
            Theme::Dark
        );
        let merged = save(&profile, old.clone(), large, |_| {}).unwrap();
        assert_eq!(merged.theme, Theme::Dark);
        assert_eq!(merged.preview.points, 18);
        assert_eq!(merged.editor, old.editor);
        assert_eq!(load(&profile).unwrap(), (merged, false));
        assert!(!profile.join("window.json").exists());
    }
}

pub fn load(root: &Path) -> Result<(Appearance, bool), Failure> {
    let root = settings::guard(root).map_err(|error| Failure::at("appearance_root", error))?;
    let file = root.join("appearance.json");
    settings::safe_entry(&file).map_err(|error| Failure::at("appearance_path", error))?;
    Ok(match document::read_existing(&file)? {
        Some(bytes) => match decode(&bytes) {
            Some(value) => (value, false),
            None => (Appearance::default(), true),
        },
        None => (Appearance::default(), false),
    })
}

pub fn save(
    root: &Path,
    previous: Appearance,
    draft: Appearance,
    mark: impl Fn(&'static str),
) -> Result<Appearance, Failure> {
    mark("lock");
    let root = settings::guard(root).map_err(|error| Failure::at("appearance_root", error))?;
    let _lock = settings::lock_entry(&root.join("appearance.lock"))?;
    let file = root.join("appearance.json");
    settings::safe_entry(&file).map_err(|error| Failure::at("appearance_path", error))?;
    let bytes = document::read_existing(&file)?;
    let mut result = bytes.as_deref().and_then(decode).unwrap_or_default();
    if draft.theme != previous.theme {
        result.theme = draft.theme;
    }
    for (stored, old, next) in [
        (&mut result.editor, previous.editor, draft.editor),
        (&mut result.preview, previous.preview, draft.preview),
    ] {
        if next.family != old.family {
            stored.family = next.family;
        }
        if next.points != old.points {
            stored.points = next.points;
        }
    }
    let encoded = json!({"theme": result.theme.key(),
        "editor": {"family": result.editor.family, "points": result.editor.points},
        "preview": {"family": result.preview.family, "points": result.preview.points}})
    .to_string();
    if bytes.as_deref() != Some(encoded.as_bytes()) {
        document::replace(&file, encoded.as_bytes(), bytes.as_deref(), mark)?;
    }
    Ok(result)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub [u8; 3]);

impl Color {
    pub const fn rgb(self) -> COLORREF {
        let [r, g, b] = self.0;
        COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
    }

    pub fn d2d(self, alpha: f32) -> D2D1_COLOR_F {
        let [r, g, b] = self.0.map(|channel| f32::from(channel) / 255.0);
        D2D1_COLOR_F { r, g, b, a: alpha }
    }

    fn system(index: SYS_COLOR_INDEX) -> Self {
        let rgb = unsafe { GetSysColor(index) }.to_le_bytes();
        Self([rgb[0], rgb[1], rgb[2]])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub chrome: Color,
    pub editor: Color,
    pub preview: Color,
    pub ink: Color,
    pub muted: Color,
    pub border: Color,
    pub link: Color,
    pub code: Color,
    pub selection: Color,
    pub selected_ink: Color,
    pub canvas: Color,
    pub matte: Color,
    pub dark: bool,
    high_contrast: bool,
}

pub const LIGHT: Palette = Palette {
    chrome: Color([245, 247, 250]),
    editor: Color([255, 255, 255]),
    preview: Color([250, 251, 253]),
    ink: Color([23, 33, 51]),
    muted: Color([101, 117, 129]),
    border: Color([199, 207, 217]),
    link: Color([26, 82, 166]),
    code: Color([233, 238, 246]),
    selection: Color([164, 201, 251]),
    selected_ink: Color([20, 30, 48]),
    canvas: Color([33, 41, 54]),
    matte: Color([222, 227, 235]),
    dark: false,
    high_contrast: false,
};

pub const DARK: Palette = Palette {
    chrome: Color([21, 25, 34]),
    editor: Color([27, 33, 46]),
    preview: Color([27, 33, 46]),
    ink: Color([232, 237, 246]),
    muted: Color([168, 180, 202]),
    border: Color([83, 96, 122]),
    link: Color([152, 189, 255]),
    code: Color([43, 52, 72]),
    selection: Color([61, 96, 151]),
    selected_ink: Color([243, 247, 255]),
    canvas: Color([17, 21, 30]),
    matte: Color([56, 64, 81]),
    dark: true,
    high_contrast: false,
};

impl Palette {
    pub fn syntax(self, rgb: [u8; 3]) -> Color {
        if self.high_contrast {
            return self.ink;
        }
        if self.dark {
            return Color(rgb.map(|channel| 132 + (u16::from(channel) * 123 / 255) as u8));
        }
        Color(rgb)
    }

    pub fn key(self) -> &'static str {
        if self.high_contrast {
            "contrast"
        } else if self.dark {
            "dark"
        } else {
            "light"
        }
    }
}

pub fn resolve(theme: Theme) -> Palette {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let high_contrast = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&raw mut contrast).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    } && contrast.dwFlags.0 & HCF_HIGHCONTRASTON.0 != 0;
    if high_contrast {
        return Palette {
            chrome: Color::system(COLOR_BTNFACE),
            editor: Color::system(COLOR_WINDOW),
            preview: Color::system(COLOR_WINDOW),
            ink: Color::system(COLOR_WINDOWTEXT),
            muted: Color::system(COLOR_WINDOWTEXT),
            border: Color::system(COLOR_WINDOWTEXT),
            link: Color::system(COLOR_HOTLIGHT),
            code: Color::system(COLOR_BTNFACE),
            selection: Color::system(COLOR_HIGHLIGHT),
            selected_ink: Color::system(COLOR_HIGHLIGHTTEXT),
            canvas: Color::system(COLOR_WINDOW),
            matte: Color::system(COLOR_BTNFACE),
            high_contrast: true,
            ..LIGHT
        };
    }
    let dark = match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => {
            let mut light = 1_u32;
            let mut length = size_of::<u32>() as u32;
            // Match the existing WIMD Windows personalization preference.
            let result = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                    w!("AppsUseLightTheme"),
                    RRF_RT_REG_DWORD,
                    None,
                    Some((&raw mut light).cast()),
                    Some(&mut length),
                )
            };
            result.0 == 0 && light == 0
        }
    };
    if dark { DARK } else { LIGHT }
}

struct Brushes {
    palette: Palette,
    chrome: HBRUSH,
    paper: HBRUSH,
    border: HBRUSH,
    selection: HBRUSH,
}

impl Drop for Brushes {
    fn drop(&mut self) {
        unsafe {
            for brush in [self.chrome, self.paper, self.border, self.selection] {
                let _ = DeleteObject(brush.into());
            }
        }
    }
}

thread_local! { static BRUSHES: RefCell<Option<Brushes>> = const { RefCell::new(None) }; }

pub fn activate(palette: Palette) {
    BRUSHES.with_borrow_mut(|slot| {
        if slot
            .as_ref()
            .is_none_or(|brushes| brushes.palette != palette)
        {
            *slot = Some(unsafe {
                Brushes {
                    palette,
                    chrome: CreateSolidBrush(palette.chrome.rgb()),
                    paper: CreateSolidBrush(palette.editor.rgb()),
                    border: CreateSolidBrush(palette.border.rgb()),
                    selection: CreateSolidBrush(palette.selection.rgb()),
                }
            });
        }
    });
}

pub fn current() -> Palette {
    BRUSHES.with_borrow(|slot| slot.as_ref().map_or(LIGHT, |brushes| brushes.palette))
}

pub fn brush(paper: bool) -> HBRUSH {
    BRUSHES.with_borrow(|slot| match slot.as_ref() {
        Some(brushes) => {
            if paper {
                brushes.paper
            } else {
                brushes.chrome
            }
        }
        None => unsafe { GetSysColorBrush(COLOR_WINDOW) },
    })
}

pub fn splitter() -> HBRUSH {
    BRUSHES.with_borrow(|slot| {
        slot.as_ref().map_or_else(
            || unsafe { GetSysColorBrush(COLOR_3DFACE) },
            |brushes| brushes.border,
        )
    })
}

pub fn control_color(dc: HDC, paper: bool) -> LRESULT {
    let palette = current();
    unsafe {
        SetTextColor(dc, palette.ink.rgb());
        SetBkColor(
            dc,
            if paper {
                palette.editor.rgb()
            } else {
                palette.chrome.rgb()
            },
        );
    }
    LRESULT(brush(paper).0 as isize)
}

pub const BUTTON: WINDOW_STYLE = WINDOW_STYLE(BS_OWNERDRAW as u32 | WS_TABSTOP.0);

pub fn paint_button(parameter: LPARAM) -> LRESULT {
    if parameter.0 == 0 {
        return LRESULT(0);
    }
    let item = unsafe { &*(parameter.0 as *const DRAWITEMSTRUCT) };
    if item.CtlType != ODT_BUTTON {
        return LRESULT(0);
    }
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
    let focused = item.itemState.0 & (ODS_FOCUS.0 | ODS_NOFOCUSRECT.0) == ODS_FOCUS.0;
    let palette = current();
    let mut label = [0_u16; 160];
    let count = unsafe { GetWindowTextW(item.hwndItem, &mut label) }.max(0) as usize;
    let font = unsafe { SendMessageW(item.hwndItem, WM_GETFONT, None, None) };
    let fill = if pressed {
        BRUSHES.with_borrow(|slot| {
            slot.as_ref().map_or_else(
                || unsafe { GetSysColorBrush(COLOR_HIGHLIGHT) },
                |brushes| brushes.selection,
            )
        })
    } else {
        brush(true)
    };
    unsafe {
        let saved = SaveDC(item.hDC);
        FillRect(item.hDC, &item.rcItem, fill);
        FrameRect(item.hDC, &item.rcItem, splitter());
        let color = if disabled {
            palette.muted
        } else if pressed {
            palette.selected_ink
        } else {
            palette.ink
        };
        SetTextColor(item.hDC, color.rgb());
        SetBkMode(item.hDC, TRANSPARENT);
        if font.0 != 0 {
            SelectObject(item.hDC, HGDIOBJ(font.0 as *mut _));
        }
        let mut bounds = item.rcItem;
        bounds.left += 4;
        bounds.right -= 4;
        DrawTextW(
            item.hDC,
            &mut label[..count],
            &mut bounds,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        if focused {
            bounds.top += 3;
            bounds.bottom -= 3;
            let _ = DrawFocusRect(item.hDC, &bounds);
        }
        let _ = RestoreDC(item.hDC, saved);
    }
    LRESULT(1)
}

pub fn window_frame(window: HWND) {
    let palette = current();
    let caption = if palette.dark {
        palette.chrome.rgb().0
    } else {
        DWMWA_COLOR_DEFAULT
    };
    let ink = if palette.dark {
        palette.ink.rgb().0
    } else {
        DWMWA_COLOR_DEFAULT
    };
    for (attribute, color) in [(DWMWA_CAPTION_COLOR, caption), (DWMWA_TEXT_COLOR, ink)] {
        let _ = unsafe {
            DwmSetWindowAttribute(
                window,
                attribute,
                (&raw const color).cast(),
                size_of_val(&color) as u32,
            )
        };
    }
}
