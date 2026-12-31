//! User appearance preferences and shared native control colors.

use std::{cell::RefCell, path::Path};

use serde_json::{Value, json};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{Direct2D::Common::D2D1_COLOR_F, Dwm::*, Gdi::*},
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            Controls::{
                DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, ODT_BUTTON,
                WM_MOUSELEAVE,
            },
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::GetCapture,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

use crate::{
    background::{self, Background},
    chrome_paint,
    document::{self, Failure},
    settings,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
    Warm,
    Rose,
    Sage,
    Mist,
    Lilac,
    Midnight,
}

impl Theme {
    pub const ALL: [Self; 9] = [
        Self::System,
        Self::Light,
        Self::Dark,
        Self::Warm,
        Self::Rose,
        Self::Sage,
        Self::Mist,
        Self::Lilac,
        Self::Midnight,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Warm => "warm",
            Self::Rose => "rose",
            Self::Sage => "sage",
            Self::Mist => "mist",
            Self::Lilac => "lilac",
            Self::Midnight => "midnight",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "跟随 Windows",
            Self::Light => "明亮",
            Self::Dark => "深色",
            Self::Warm => "暖色护眼",
            Self::Rose => "樱雾粉",
            Self::Sage => "青苔",
            Self::Mist => "雾屿蓝",
            Self::Lilac => "鸢尾紫",
            Self::Midnight => "墨海",
        }
    }

    pub fn palette(self) -> Palette {
        // Match the WPF catalog's themed backgrounds, surfaces, accents and borders.
        match self {
            Self::System | Self::Light => LIGHT,
            Self::Dark => DARK,
            Self::Warm => palette(
                "warm",
                false,
                [
                    0xf4ebdd, 0xfff9ef, 0x352b23, 0x766858, 0x9a6640, 0xd9c5a8, 0xefe2d0,
                ],
            ),
            Self::Rose => palette(
                "rose",
                false,
                [
                    0xfbf4f6, 0xfffafb, 0x40323a, 0x77616d, 0x9b526f, 0xdcc5d0, 0xf4e9ee,
                ],
            ),
            Self::Sage => palette(
                "sage",
                false,
                [
                    0xf1f5f1, 0xfafcf9, 0x2d3d34, 0x5e7165, 0x476e5b, 0xc6d5c8, 0xe5ede4,
                ],
            ),
            Self::Mist => palette(
                "mist",
                false,
                [
                    0xf1f5f9, 0xfafcfe, 0x2d3a49, 0x5f7085, 0x496e91, 0xc5d3e2, 0xe5ecf4,
                ],
            ),
            Self::Lilac => palette(
                "lilac",
                false,
                [
                    0xf5f2f9, 0xfcfaff, 0x3c3249, 0x72627f, 0x795a98, 0xd4c8e0, 0xece5f4,
                ],
            ),
            Self::Midnight => palette(
                "midnight",
                true,
                [
                    0x111e28, 0x1b2c38, 0xe4edf3, 0xa7bac7, 0x95ccd3, 0x506d80, 0x243947,
                ],
            ),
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
    pub code: Font,
    pub background: Background,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            editor: Font::new("Consolas", 12),
            preview: Font::new("Microsoft YaHei UI", 12),
            code: Font::new("Consolas", 11),
            background: Background::default(),
        }
    }
}

fn decode(bytes: &[u8]) -> Option<Appearance> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    value.as_object()?;
    let mut appearance = Appearance {
        theme: Theme::ALL
            .into_iter()
            .find(|theme| Some(theme.key()) == value["theme"].as_str())
            .unwrap_or_default(),
        ..Default::default()
    };
    let backdrop = &value["background"];
    appearance.background.global = backdrop["global"].as_bool().unwrap_or(false);
    appearance.background.asset = backdrop["asset"]
        .as_str()
        .filter(|name| background::valid_asset(name))
        .map(str::to_owned);
    if let Some(opacity) = backdrop["opacity"]
        .as_u64()
        .filter(|opacity| *opacity <= 100)
    {
        appearance.background.opacity = opacity as u8;
    }
    for (name, font) in [
        ("editor", &mut appearance.editor),
        ("preview", &mut appearance.preview),
        ("code", &mut appearance.code),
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
    fn secondary_text_stays_readable_and_system_contrast_wins() {
        for theme in Theme::ALL {
            let p = theme.palette();
            assert!(p.secondary().contrast(p.chrome) >= 4.5, "{theme:?}");
            assert!(p.gutter_ink().contrast(p.editor) >= 4.5, "{theme:?}");
            assert!(p.surround().luminance() < p.chrome.luminance());
            assert!(p.chrome.luminance() < p.editor.luminance());
            assert!(p.quiet_border().contrast(p.chrome) < p.border.contrast(p.chrome));
            let system = Palette {
                high_contrast: true,
                ..p
            };
            assert_eq!(system.quiet_border(), system.border);
            assert_eq!(system.surround(), system.chrome);
            assert_eq!(system.gutter_ink(), system.ink);
            assert_eq!(system.secondary(), system.ink);
            assert!(crate::source_style::colors(system).all(|(_, ink)| ink == system.ink));
        }
    }

    #[test]
    fn caret_stands_out_on_paper_highlight_and_selection() {
        for theme in Theme::ALL {
            let p = theme.palette();
            let row = p.caret_line();
            let caret = p.caret_ink();
            assert!(row.contrast(p.editor) > 1.06, "{theme:?}");
            assert!(row.contrast(p.editor) < p.selection.contrast(p.editor));
            assert!(caret.contrast(row) > p.ink.contrast(row), "{theme:?}");
            assert!(caret.contrast(p.selection) >= 4.5, "{theme:?}");
            assert!(
                caret.mix(p.accent, 24).contrast(row.mix(p.accent, 24)) >= 4.5,
                "{theme:?}"
            );
            assert!(
                crate::source_style::colors(p).all(|(_, c)| c.contrast(row) >= 4.5),
                "{theme:?}"
            );
            let system = Palette {
                high_contrast: true,
                ..p
            };
            assert_eq!(system.caret_line(), system.editor);
            assert_eq!(system.caret_ink(), system.ink);
        }
    }

    #[test]
    fn syntax_stays_readable_on_selection_without_changing_glyph_runs() {
        for theme in Theme::ALL {
            let p = theme.palette();
            let selected = p.source_selection();
            assert!(selected.contrast(p.caret_line()) > 1.1, "{theme:?}");
            assert!(p.ink.contrast(selected) >= 4.5, "{theme:?}");
            for (_, ink) in crate::source_style::colors(p) {
                assert!(ink.contrast(selected) >= 4.5, "{theme:?} {ink:?}");
            }
            let system = Palette {
                high_contrast: true,
                ..p
            };
            assert_eq!(system.source_selection(), system.selection);
        }
    }

    #[test]
    fn release_colors_survive_selection_changes() {
        for theme in Theme::ALL {
            let p = theme.palette();
            for (id, base) in [
                (crate::SPLIT, p.chrome),
                (crate::sidebar::RECENT_TAB, p.navigation()),
                (crate::find_bar::TOGGLE, p.chrome),
            ] {
                let colors = |style, hover| button_colors(p, base, id, style, false, hover, false);
                // Both orders occur: a new tab becomes selected, while a
                // toggle such as regex may become unselected on the same click.
                assert_eq!(colors(1, true), colors(2, true));
                assert_eq!(colors(ButtonRole::Quiet as isize, true), colors(1, true));
                assert_ne!(colors(1, false), colors(2, false));
                assert_ne!(colors(1, true), colors(1, false));
            }
        }
    }

    #[test]
    fn legacy_profile_gets_independent_code_defaults() {
        let old = decode(br#"{"preview":{"points":20}}"#).unwrap();
        assert_eq!(old.preview.points, 20);
        assert_eq!(old.code, Font::new("Consolas", 11));
    }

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
        large.code = Font::new("wimd:jetbrains-mono", 14);
        assert_eq!(load(&profile).unwrap(), (old.clone(), false));
        assert_eq!(
            save(
                &profile,
                old.clone(),
                dark,
                background::Edit::Keep,
                |_| {},
                |_| {}
            )
            .unwrap()
            .value
            .theme,
            Theme::Dark
        );
        let merged = save(
            &profile,
            old.clone(),
            large,
            background::Edit::Keep,
            |_| {},
            |_| {},
        )
        .unwrap()
        .value;
        assert_eq!(merged.theme, Theme::Dark);
        assert_eq!(merged.preview.points, 18);
        assert_eq!(merged.code, Font::new("wimd:jetbrains-mono", 14));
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

pub struct Active {
    pub value: Appearance,
    pub background: background::Update,
    pub fallback: bool,
}

pub fn load_active(root: &Path, fault: impl Fn(&Failure)) -> Result<Active, Failure> {
    let (value, fallback) = load(root)?;
    let active = Active {
        value,
        background: background::Update::Keep,
        fallback,
    };
    if active.value.background.asset.is_none() {
        return Ok(active);
    }
    // Hold the same lock as the writer while choosing and decoding the current asset.
    let result = (|| {
        let root = settings::guard(root).map_err(|err| Failure::at("appearance_root", err))?;
        let _lock = settings::lock_entry(&root.join("appearance.lock"))?;
        let (value, fallback) = load(&root)?;
        let pixels = value.background.asset.as_deref().and_then(|asset| {
            background::read(&root, asset)
                .map_err(|err| fault(&err))
                .ok()
        });
        Ok(Active {
            value,
            background: background::Update::Replace(pixels),
            fallback,
        })
    })();
    Ok(result.unwrap_or_else(|error| {
        fault(&error);
        active
    }))
}

pub fn save(
    root: &Path,
    previous: Appearance,
    draft: Appearance,
    background_edit: background::Edit,
    mark: impl Fn(&'static str),
    fault: impl Fn(&Failure),
) -> Result<Active, Failure> {
    mark("lock");
    let root = settings::guard(root).map_err(|error| Failure::at("appearance_root", error))?;
    let _lock = settings::lock_entry(&root.join("appearance.lock"))?;
    let file = root.join("appearance.json");
    settings::safe_entry(&file).map_err(|error| Failure::at("appearance_path", error))?;
    let bytes = document::read_existing(&file)?;
    let mut result = bytes.as_deref().and_then(decode).unwrap_or_default();
    let old_asset = result.background.asset.clone();
    if draft.theme != previous.theme {
        result.theme = draft.theme;
    }
    for (stored, old, next) in [
        (&mut result.editor, previous.editor, draft.editor),
        (&mut result.preview, previous.preview, draft.preview),
        (&mut result.code, previous.code, draft.code),
    ] {
        if next.family != old.family {
            stored.family = next.family;
        }
        if next.points != old.points {
            stored.points = next.points;
        }
    }
    if draft.background.global != previous.background.global {
        result.background.global = draft.background.global;
    }
    if draft.background.opacity != previous.background.opacity {
        result.background.opacity = draft.background.opacity;
    }
    let prepared = match background_edit {
        background::Edit::Import(source) => {
            let (stage, pixels) = background::stage(&root, &source, &mark)?;
            result.background.asset = Some(stage.name().into());
            Some((stage, pixels))
        }
        background::Edit::Clear => {
            result.background.asset = None;
            None
        }
        background::Edit::Keep => None,
    };
    let encoded = json!({"theme": result.theme.key(),
        "editor": {"family": result.editor.family, "points": result.editor.points},
        "preview": {"family": result.preview.family, "points": result.preview.points},
        "code": {"family": result.code.family, "points": result.code.points},
        "background": {"asset": result.background.asset, "opacity": result.background.opacity,"global":result.background.global}})
    .to_string();
    if bytes.as_deref() != Some(encoded.as_bytes()) {
        document::replace(&file, encoded.as_bytes(), bytes.as_deref(), &mark)?;
    }
    let background = if let Some((stage, pixels)) = prepared {
        stage.commit();
        background::Update::Replace(Some(pixels))
    } else if result.background.asset != previous.background.asset {
        let pixels = result.background.asset.as_deref().and_then(|asset| {
            background::read(&root, asset)
                .map_err(|err| fault(&err))
                .ok()
        });
        background::Update::Replace(pixels)
    } else {
        background::Update::Keep
    };
    if old_asset != result.background.asset
        && let Some(asset) = old_asset
        && let Err(error) = background::remove(&root, &asset)
    {
        fault(&error);
    }
    Ok(Active {
        value: result,
        background,
        fallback: false,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub [u8; 3]);

impl Color {
    pub const fn hex(hex: u32) -> Self {
        Self([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8])
    }

    pub fn mix(self, other: Self, percent: u16) -> Self {
        Self(std::array::from_fn(|i| {
            ((u16::from(self.0[i]) * (100 - percent) + u16::from(other.0[i]) * percent) / 100) as u8
        }))
    }

    pub const fn rgb(self) -> COLORREF {
        let [r, g, b] = self.0;
        COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
    }

    pub fn d2d(self, alpha: f32) -> D2D1_COLOR_F {
        let [r, g, b] = self.0.map(|channel| f32::from(channel) / 255.0);
        D2D1_COLOR_F { r, g, b, a: alpha }
    }

    fn luminance(self) -> f32 {
        let [r, g, b] = self.0.map(|component| {
            let value = f32::from(component) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    pub fn contrast(self, other: Self) -> f32 {
        let a = self.luminance() + 0.05;
        let b = other.luminance() + 0.05;
        a.max(b) / a.min(b)
    }

    fn system(index: SYS_COLOR_INDEX) -> Self {
        let rgb = unsafe { GetSysColor(index) }.to_le_bytes();
        Self([rgb[0], rgb[1], rgb[2]])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    name: &'static str,
    pub chrome: Color,
    pub editor: Color,
    pub preview: Color,
    pub ink: Color,
    pub muted: Color,
    pub border: Color,
    pub link: Color,
    pub accent: Color,
    pub code: Color,
    pub selection: Color,
    pub selected_ink: Color,
    pub canvas: Color,
    pub matte: Color,
    pub dark: bool,
    high_contrast: bool,
}

pub const LIGHT: Palette = Palette {
    name: "light",
    chrome: Color([245, 247, 250]),
    editor: Color([255, 255, 255]),
    preview: Color([250, 251, 253]),
    ink: Color([23, 33, 51]),
    muted: Color([101, 117, 129]),
    border: Color([199, 207, 217]),
    link: Color([26, 82, 166]),
    accent: Color::hex(0x5356bd),
    code: Color([233, 238, 246]),
    selection: Color([164, 201, 251]),
    selected_ink: Color([20, 30, 48]),
    canvas: Color([33, 41, 54]),
    matte: Color([222, 227, 235]),
    dark: false,
    high_contrast: false,
};

pub const DARK: Palette = Palette {
    name: "dark",
    chrome: Color([21, 25, 34]),
    editor: Color([27, 33, 46]),
    preview: Color([27, 33, 46]),
    ink: Color([232, 237, 246]),
    muted: Color([168, 180, 202]),
    border: Color([83, 96, 122]),
    link: Color([152, 189, 255]),
    accent: Color::hex(0xaeb8ff),
    code: Color([43, 52, 72]),
    selection: Color([61, 96, 151]),
    selected_ink: Color([243, 247, 255]),
    canvas: Color([17, 21, 30]),
    matte: Color([56, 64, 81]),
    dark: true,
    high_contrast: false,
};

fn palette(name: &'static str, dark: bool, colors: [u32; 7]) -> Palette {
    let [chrome, surface, ink, muted, accent, border, code] = colors.map(Color::hex);
    Palette {
        name,
        chrome,
        editor: surface,
        preview: surface,
        ink,
        muted,
        border,
        accent,
        link: if dark { accent } else { accent.mix(ink, 22) },
        code,
        selection: surface.mix(accent, 30),
        selected_ink: ink,
        canvas: if dark {
            chrome.mix(Color::hex(0), 25)
        } else {
            chrome.mix(ink, 72)
        },
        matte: code,
        dark,
        high_contrast: false,
    }
}

impl Palette {
    pub fn surround(self) -> Color {
        if self.high_contrast {
            self.chrome
        } else if self.dark {
            self.chrome.mix(Color::hex(0), 15)
        } else {
            self.chrome.mix(self.border, 13)
        }
    }

    pub fn gutter_ink(self) -> Color {
        // Line numbers share the paper. Use the least contrast needed for
        // legibility, particularly in dark themes with a bright secondary ink.
        self.readable_ink(
            self.muted.mix(self.editor, if self.dark { 27 } else { 2 }),
            self.editor,
        )
    }

    pub fn caret_line(self) -> Color {
        if self.high_contrast {
            self.editor
        } else {
            self.editor.mix(self.accent, if self.dark { 11 } else { 8 })
        }
    }

    pub fn caret_ink(self) -> Color {
        if self.high_contrast {
            self.ink
        } else {
            let extreme = Color::hex(if self.dark { 0xffffff } else { 0 });
            self.ink.mix(extreme, 60)
        }
    }

    // Auxiliary chrome uses the same one-pixel masks and hit rectangles as
    // the pane outlines. Only their contrast changes, never the geometry.
    pub fn quiet_border(self) -> Color {
        if self.high_contrast {
            self.border
        } else {
            self.border.mix(self.chrome, 43)
        }
    }

    pub fn secondary(self) -> Color {
        if self.high_contrast {
            self.ink
        } else {
            self.muted.mix(self.ink, 22)
        }
    }

    pub fn source_selection(self) -> Color {
        if self.high_contrast {
            self.selection
        } else {
            self.selection.mix(self.editor, 24)
        }
    }

    pub fn source_ink(self, base: Color) -> Color {
        // Selection has the strongest background tint. Resolve contrast
        // once for every token, including the paper and the caret row.
        self.readable_ink(base, self.source_selection())
    }

    fn readable_ink(self, base: Color, paper: Color) -> Color {
        if !self.high_contrast {
            for amount in [0, 12, 24, 36, 48, 64, 80] {
                let ink = base.mix(self.ink, amount);
                if ink.contrast(paper) >= 4.5 {
                    return ink;
                }
            }
        }
        self.ink
    }

    pub fn navigation(self) -> Color {
        if self.high_contrast {
            self.editor
        } else {
            self.chrome.mix(self.editor, 46)
        }
    }

    pub fn syntax(self, rgb: [u8; 3]) -> Color {
        if self.high_contrast || rgb == [0, 0, 0] {
            return self.ink;
        }
        let base = if self.dark {
            Color(rgb).mix(Color::hex(0xffffff), 52)
        } else {
            Color(rgb)
        };
        let background = self.code.luminance() + 0.05;
        for amount in [0, 12, 24, 36, 48, 64, 80, 100] {
            let color = base.mix(self.ink, amount);
            let foreground = color.luminance() + 0.05;
            if foreground.max(background) / foreground.min(background) >= 4.5 {
                return color;
            }
        }
        self.ink
    }

    pub fn key(self) -> &'static str {
        self.name
    }

    pub fn high_contrast(self) -> bool {
        self.high_contrast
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
            name: "contrast",
            chrome: Color::system(COLOR_BTNFACE),
            editor: Color::system(COLOR_WINDOW),
            preview: Color::system(COLOR_WINDOW),
            ink: Color::system(COLOR_WINDOWTEXT),
            muted: Color::system(COLOR_WINDOWTEXT),
            border: Color::system(COLOR_WINDOWTEXT),
            link: Color::system(COLOR_HOTLIGHT),
            accent: Color::system(COLOR_HIGHLIGHT),
            code: Color::system(COLOR_BTNFACE),
            selection: Color::system(COLOR_HIGHLIGHT),
            selected_ink: Color::system(COLOR_HIGHLIGHTTEXT),
            canvas: Color::system(COLOR_WINDOW),
            matte: Color::system(COLOR_BTNFACE),
            high_contrast: true,
            ..LIGHT
        };
    }
    if theme == Theme::System {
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
        if result.0 == 0 && light == 0 {
            DARK
        } else {
            LIGHT
        }
    } else {
        theme.palette()
    }
}

struct Brushes {
    palette: Palette,
    chrome: HBRUSH,
    paper: HBRUSH,
    surround: HBRUSH,
}

impl Drop for Brushes {
    fn drop(&mut self) {
        unsafe {
            for brush in [self.chrome, self.paper, self.surround] {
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
                    surround: CreateSolidBrush(palette.surround().rgb()),
                }
            });
        }
    });
}

pub fn current() -> Palette {
    BRUSHES.with_borrow(|slot| slot.as_ref().map_or(LIGHT, |brushes| brushes.palette))
}

pub fn surround_brush() -> HBRUSH {
    BRUSHES.with_borrow(|slot| {
        slot.as_ref().map_or_else(
            || unsafe { GetSysColorBrush(COLOR_BTNFACE) },
            |b| b.surround,
        )
    })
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

pub fn control_color(dc: HDC, paper: bool) -> LRESULT {
    control_ink(dc, paper, current().ink)
}

pub fn control_ink(dc: HDC, paper: bool, ink: Color) -> LRESULT {
    let palette = current();
    unsafe {
        SetTextColor(dc, ink.rgb());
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

pub fn button_background() -> LRESULT {
    // The native button asks for a brush before WM_DRAWITEM, independently of
    // WM_ERASEBKGND. Let the buffered owner draw supply the entire background.
    LRESULT(unsafe { GetStockObject(NULL_BRUSH) }.0 as isize)
}

/// Corner radius for toolbar buttons, tabs and field frames, in DIP.
pub const BUTTON_RADIUS: f32 = 6.0;

/// Corner radius for the appearance page's self-drawn cards, in DIP.
pub const CARD_RADIUS: f32 = 8.0;

// All shell child factories call this before exposing an owner-drawn button.
pub fn initialize_child(window: HWND, style: WINDOW_STYLE) {
    if style.0 & BS_TYPEMASK as u32 != BS_OWNERDRAW as u32 {
        return;
    }
    unsafe {
        // Style bits overlap across Win32 classes. Check the real class and
        // tolerate additional layout flags on future owner-drawn buttons.
        let mut name = [0u16; 16];
        let count = GetClassNameW(window, &mut name).max(0) as usize;
        if String::from_utf16_lossy(&name[..count]).eq_ignore_ascii_case("button") {
            let _ = SetWindowSubclass(window, Some(button_mouse), 1, 0);
        }
    }
}

unsafe extern "system" fn button_mouse(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match message {
            // An owner-draw button paints its whole client area in
            // WM_DRAWITEM. The automatic erase only ever showed as a flash of
            // the parent's brush between erase and draw, most visibly on a
            // click, so claim the message and draw nothing.
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                // Native release can synchronously draw the button before a
                // fresh move arrives. Reconcile the pointer before forwarding
                // so an in-place release goes straight from pressed to hover.
                let was = crate::repaint::hot(window);
                crate::repaint::hover(window, hovered(window), message != WM_MOUSEMOVE);
                let hot = crate::repaint::hot(window);
                if matches!(message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK)
                    && GetDlgCtrlID(window) as usize != crate::find_bar::TOGGLE
                {
                    // Let press/release colors win over a pending mouse enter.
                    crate::button_motion::cancel(window);
                } else if hot != was {
                    crate::button_motion::hover(window, hot);
                }
            }
            WM_TIMER if wparam.0 == crate::button_motion::TIMER => {
                crate::button_motion::tick(window);
                return LRESULT(0);
            }
            WM_SHOWWINDOW if wparam.0 == 0 => crate::button_motion::cancel(window),
            BM_GETCHECK if GetWindowLongPtrW(window, GWLP_USERDATA) != 0 => {
                return LRESULT(isize::from(GetWindowLongPtrW(window, GWLP_USERDATA) == 2));
            }
            WM_NCDESTROY => {
                crate::button_motion::cancel(window);
                crate::repaint::forget(window);
                let _ = RemoveWindowSubclass(window, Some(button_mouse), 1);
            }
            _ => (),
        }
        // Owner-drawn command buttons have no separate double-click action.
        // Let the second press follow the same capture/release path as the
        // first, so a fast second click cannot execute on mouse-down.
        let message = if message == WM_LBUTTONDBLCLK {
            WM_LBUTTONDOWN
        } else {
            message
        };
        DefSubclassProc(window, message, wparam, lparam)
    }
}

pub fn set_tab(window: HWND, active: bool) {
    unsafe {
        let previous = SetWindowLongPtrW(window, GWLP_USERDATA, if active { 2 } else { 1 });
        if (previous == 2) != active {
            if previous != 0 && GetDlgCtrlID(window) as usize == crate::find_bar::TOGGLE {
                crate::button_motion::turn(window, active);
            }
            crate::repaint::control(window);
        }
    }
}

pub fn interface_font(dpi: i32, height: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -height * dpi / 96,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Microsoft YaHei UI"),
        )
    }
}

pub fn fill(dc: HDC, rect: &RECT, color: Color) {
    unsafe {
        let brush = CreateSolidBrush(color.rgb());
        FillRect(dc, rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

fn frame(dc: HDC, rect: &RECT, color: Color) {
    unsafe {
        let brush = CreateSolidBrush(color.rgb());
        FrameRect(dc, rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

fn hovered(window: HWND) -> bool {
    let mut point = POINT::default();
    unsafe {
        if GetCursorPos(&mut point).is_err() {
            return false;
        }
        let hit = WindowFromPoint(point);
        if hit == window {
            return true;
        }
        // The parent may temporarily own hit testing while the button loses
        // capture or its page's child windows are exchanged. Keep a known
        // hover only while the physical pointer is still in this button.
        if GetCapture() != window
            && !(GetParent(window).ok() == Some(hit) && crate::repaint::hot(window))
        {
            return false;
        }
        let mut bounds = RECT::default();
        ScreenToClient(window, &mut point).as_bool()
            && GetClientRect(window, &mut bounds).is_ok()
            && PtInRect(&bounds, point).as_bool()
    }
}

#[repr(isize)]
pub enum ButtonRole {
    Quiet = 3,
    Primary = 4,
}

pub fn set_button_role(window: HWND, role: ButtonRole) {
    unsafe {
        SetWindowLongPtrW(window, GWLP_USERDATA, role as isize);
    }
}

/// GDI fallback outline. The shell paints through `chrome_paint::rounded`,
/// which rasterizes an anti-aliased outline; this path only runs for a frame
/// in which the coverage mask or its scratch bitmap could not be created, so
/// the control still draws completely instead of losing its shape.
pub fn round(dc: HDC, bounds: &RECT, diameter: i32, fill: Color, outline: Option<Color>) {
    unsafe {
        let saved = SaveDC(dc);
        let brush = CreateSolidBrush(fill.rgb());
        let pen = outline.map(|color| CreatePen(PS_SOLID, 1, color.rgb()));
        SelectObject(dc, brush.into());
        SelectObject(dc, pen.map_or_else(|| GetStockObject(NULL_PEN), Into::into));
        let _ = RoundRect(
            dc,
            bounds.left,
            bounds.top,
            bounds.right,
            bounds.bottom,
            diameter,
            diameter,
        );
        let _ = RestoreDC(dc, saved);
        let _ = DeleteObject(brush.into());
        if let Some(pen) = pen {
            let _ = DeleteObject(pen.into());
        }
    }
}

/// Maps a toolbar command to its pinned Fluent asset. The old hand-drawn
/// polylines could not follow the product icon language and had no
/// anti-aliasing at all.
pub(crate) fn toolbar_icon(id: usize) -> Option<chrome_paint::Icon> {
    use crate::{APPEARANCE, COMMAND_MENU, FIND, OPEN, SAVE, WORKSPACE, sidebar::SIDEBAR_TOGGLE};
    Some(match id {
        COMMAND_MENU => chrome_paint::Icon::Navigation,
        OPEN => chrome_paint::Icon::FolderOpen,
        WORKSPACE => chrome_paint::Icon::Folder,
        SAVE => chrome_paint::Icon::Save,
        FIND => chrome_paint::Icon::Search,
        APPEARANCE => chrome_paint::Icon::Shirt,
        SIDEBAR_TOGGLE => chrome_paint::Icon::PanelLeft,
        _ => return None,
    })
}

fn button_colors(
    palette: Palette,
    base: Color,
    id: usize,
    style: isize,
    pressed: bool,
    hover: bool,
    disabled: bool,
) -> (Color, Color) {
    let selected = style == 2;
    let primary = style == ButtonRole::Primary as isize && !disabled;

    // Native buttons repaint on release before BN_CLICKED commits the new
    // selection. Keep both the foreground and background independent of that
    // pending change while the pointer is over any command or toggle.
    let tinted = pressed || selected || primary || hover;
    let fill_color = if !primary && !palette.high_contrast() && (pressed || hover) {
        if pressed {
            palette.selection
        } else {
            palette.editor.mix(palette.accent, 26)
        }
    } else if primary && !palette.high_contrast() {
        if pressed || hover {
            palette.accent.mix(palette.chrome, 12)
        } else {
            palette.accent
        }
    } else if selected && !palette.high_contrast() {
        palette.editor.mix(palette.accent, 18)
    } else if tinted {
        palette.selection
    } else if id == crate::WORKSPACE && !palette.high_contrast() {
        base.mix(palette.code, 48)
    } else if style == 0 {
        palette.editor
    } else {
        base
    };
    let color = if disabled {
        palette.muted
    } else if primary && !palette.high_contrast() {
        if palette.dark {
            palette.chrome
        } else {
            Color::hex(0xffffff)
        }
    } else if tinted {
        palette.selected_ink
    } else {
        palette.ink
    };
    (fill_color, color)
}

pub fn paint_button(parameter: LPARAM) -> LRESULT {
    paint_command(parameter, false)
}

pub fn paint_viewer_button(parameter: LPARAM) -> LRESULT {
    paint_command(parameter, true)
}

fn paint_command(parameter: LPARAM, viewer: bool) -> LRESULT {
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
    let id = item.CtlID as usize;
    let bounds = item.rcItem;
    let dpi = unsafe { GetDpiForWindow(item.hwndItem) }.max(96) as i32;
    // Keep the accessible name on the HWND even in the collapsed layout.
    // Command IDs are local to each parent. The viewer's Save PNG button
    // shares ID 306 with Bold, but must retain its own label.
    let find_icon = match id {
        _ if viewer => None,
        crate::SAVE if crate::motion::is_saved(item.hwndItem) => Some(chrome_paint::Icon::Check),
        crate::sidebar::SIDEBAR_TOGGLE
            if bounds.right - bounds.left > crate::sidebar::CLOSE_WIDTH * dpi / 96 =>
        {
            Some(chrome_paint::Icon::ChevronRight)
        }
        306 => Some(chrome_paint::Icon::Bold),
        307 => Some(chrome_paint::Icon::Italic),
        308 => Some(chrome_paint::Icon::Strike),
        309 => Some(chrome_paint::Icon::Quote),
        316 => Some(chrome_paint::Icon::ChevronDown),
        crate::find_bar::REPLACE => Some(chrome_paint::Icon::Replace),
        crate::find_bar::REPLACE_ALL => Some(chrome_paint::Icon::ReplaceAll),
        crate::find_bar::PREVIOUS => Some(chrome_paint::Icon::ChevronUp),
        crate::find_bar::NEXT => Some(chrome_paint::Icon::ChevronDown),
        crate::find_bar::CLOSE => Some(chrome_paint::Icon::Dismiss),
        crate::find_bar::TOGGLE => Some(crate::button_motion::chevron(
            item.hwndItem,
            unsafe { GetWindowLongPtrW(item.hwndItem, GWLP_USERDATA) } == 2,
        )),
        _ => None,
    };
    let icon_only =
        id == crate::sidebar::SIDEBAR_TOGGLE || (find_icon.is_some() && id != crate::SAVE);
    let sidebar_control = matches!(
        id,
        crate::WORKSPACE
            | crate::sidebar::WORKSPACE_TAB
            | crate::sidebar::RECENT_TAB
            | crate::sidebar::OUTLINE_TAB
    ) || (id == crate::sidebar::SIDEBAR_TOGGLE
        && bounds.right - bounds.left <= crate::sidebar::CLOSE_WIDTH * dpi / 96);
    let style = unsafe { GetWindowLongPtrW(item.hwndItem, GWLP_USERDATA) };
    let base = if sidebar_control {
        palette.navigation()
    } else if id == crate::sidebar::SIDEBAR_TOGGLE {
        palette.surround()
    } else {
        palette.chrome
    };
    let hover = !disabled && hovered(item.hwndItem);
    let (mut fill_color, color) = button_colors(palette, base, id, style, pressed, hover, disabled);
    if !pressed
        && !disabled
        && !palette.high_contrast()
        && id != crate::find_bar::TOGGLE
        && let Some(t) = crate::button_motion::strength(item.hwndItem, hover)
    {
        let fill = |hot| button_colors(palette, base, id, style, false, hot, false).0;
        fill_color = fill(false).mix(fill(true), t);
    }
    let primary = style == ButtonRole::Primary as isize && !disabled;
    let selected = style == 2;
    let outline = if focused && primary && !palette.high_contrast() {
        Some(palette.ink)
    } else if focused || palette.high_contrast() && selected {
        Some(palette.accent)
    } else if style == 0 || id == crate::WORKSPACE {
        Some(palette.border)
    } else {
        None
    };
    let mut label = [0_u16; 160];
    let count = unsafe { GetWindowTextW(item.hwndItem, &mut label) }.max(0) as usize;
    let font = unsafe { SendMessageW(item.hwndItem, WM_GETFONT, None, None) };
    let icon = find_icon.is_some()
        || matches!(
            id,
            crate::COMMAND_MENU
                | crate::OPEN
                | crate::SAVE
                | crate::FIND
                | crate::APPEARANCE
                | crate::WORKSPACE
                | crate::sidebar::SIDEBAR_TOGGLE
        ) && style >= 3;
    // One buffered copy: filling, blending the shape and drawing the label on
    // the window DC in three steps is what made a pressed button flash.
    chrome_paint::buffered(item.hDC, &bounds, base, |dc| {
        chrome_paint::rounded(dc, &bounds, BUTTON_RADIUS, dpi, fill_color, outline);
        unsafe {
            let saved = SaveDC(dc);
            SetTextColor(dc, color.rgb());
            SetBkMode(dc, TRANSPARENT);
            if font.0 != 0 {
                SelectObject(dc, HGDIOBJ(font.0 as *mut _));
            }
            let mut text_bounds = bounds;
            text_bounds.left += 5 * dpi / 96;
            text_bounds.right -= 5 * dpi / 96;
            let mut align = DT_CENTER;
            if icon {
                let slot = if matches!(id, crate::find_bar::REPLACE | crate::find_bar::REPLACE_ALL)
                {
                    19
                } else {
                    16
                } * dpi
                    / 96;
                let origin = POINT {
                    x: if icon_only {
                        (bounds.left + bounds.right) / 2 - slot / 2
                    } else {
                        bounds.left + 12 * dpi / 96
                    },
                    y: (bounds.top + bounds.bottom) / 2 - slot / 2,
                };
                let slot = RECT {
                    left: origin.x,
                    top: origin.y,
                    right: origin.x + slot,
                    bottom: origin.y + slot,
                };
                if let Some(icon) = find_icon.or_else(|| toolbar_icon(id)) {
                    chrome_paint::icon(dc, &slot, icon, color);
                }
                text_bounds.left = bounds.left + 34 * dpi / 96;
                align = DT_LEFT;
            }
            if !icon_only {
                DrawTextW(
                    dc,
                    &mut label[..count],
                    &mut text_bounds,
                    align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
            }
            let _ = RestoreDC(dc, saved);
        }
    });
    LRESULT(1)
}

pub fn paint_theme_card(parameter: LPARAM, theme: Theme, selected: bool) -> LRESULT {
    let item = unsafe { &*(parameter.0 as *const DRAWITEMSTRUCT) };
    let palette = current();
    let dpi = unsafe { GetDpiForWindow(item.hwndItem) }.max(96) as i32;
    let px = |n| n * dpi / 96;
    let focused = item.itemState.0 & (ODS_FOCUS.0 | ODS_NOFOCUSRECT.0) == ODS_FOCUS.0;
    let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
    let outline = if focused {
        palette.ink
    } else if selected || !disabled && hovered(item.hwndItem) {
        palette.accent
    } else {
        palette.border
    };
    let swatch = if palette.high_contrast() {
        palette
    } else if theme == Theme::System {
        resolve(Theme::System)
    } else {
        theme.palette()
    };
    let rc = item.rcItem;
    let chip = RECT {
        left: rc.left + px(12),
        top: rc.top + px(11),
        right: rc.left + px(52),
        bottom: rc.bottom - px(11),
    };
    // Buffered like the buttons: a card that erases and redraws on every mouse
    // move across it is the flicker the user reported.
    chrome_paint::buffered(item.hDC, &rc, palette.chrome, |dc| {
        chrome_paint::rounded(
            dc,
            &rc,
            CARD_RADIUS,
            dpi,
            if selected {
                palette.code
            } else {
                palette.editor
            },
            // Keyboard focus uses the existing rounded outline; the native
            // XOR focus rectangle produced a dotted frame on selection.
            Some(outline),
        );
        if selected {
            let dot = RECT {
                left: rc.right - px(18),
                right: rc.right - px(10),
                top: rc.top + px(10),
                bottom: rc.top + px(18),
            };
            chrome_paint::rounded(dc, &dot, 4.0, dpi, palette.accent, None);
        }
        fill(dc, &chip, swatch.preview);
        frame(dc, &chip, swatch.border);
        fill(
            dc,
            &RECT {
                top: chip.top + px(1),
                bottom: chip.top + px(7),
                left: chip.left + px(1),
                right: chip.right - px(1),
            },
            swatch.accent,
        );
        fill(
            dc,
            &RECT {
                left: chip.left + px(7),
                top: chip.top + px(13),
                right: chip.right - px(7),
                bottom: chip.top + px(15),
            },
            swatch.ink,
        );
        fill(
            dc,
            &RECT {
                left: chip.left + px(7),
                top: chip.top + px(20),
                right: chip.right - px(13),
                bottom: chip.top + px(22),
            },
            swatch.muted,
        );
        unsafe {
            let saved = SaveDC(dc);
            let font = SendMessageW(item.hwndItem, WM_GETFONT, None, None);
            if font.0 != 0 {
                SelectObject(dc, HGDIOBJ(font.0 as *mut _));
            }
            SetTextColor(dc, if disabled { palette.muted } else { palette.ink }.rgb());
            SetBkMode(dc, TRANSPARENT);
            let mut title = theme.label().encode_utf16().collect::<Vec<_>>();
            let mut bounds = RECT {
                left: rc.left + px(62),
                right: rc.right - px(10),
                ..rc
            };
            DrawTextW(
                dc,
                &mut title,
                &mut bounds,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            let _ = RestoreDC(dc, saved);
        }
    });
    LRESULT(1)
}

pub fn window_frame(window: HWND) {
    let palette = current();
    let caption = if !palette.high_contrast {
        palette.chrome.rgb().0
    } else {
        DWMWA_COLOR_DEFAULT
    };
    let ink = if !palette.high_contrast {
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
