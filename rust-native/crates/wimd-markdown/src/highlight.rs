use std::{ops::Range, sync::OnceLock};

use syntect::{
    easy::HighlightLines,
    highlighting::{Theme, ThemeSet},
    parsing::SyntaxSet,
    util::LinesWithEndings,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Highlight {
    pub display: Range<usize>,
    pub rgb: [u8; 3],
}

pub(crate) fn highlight(code: &str, language: Option<&str>) -> Vec<Highlight> {
    let Some(language) =
        language.filter(|_| code.len() <= 64 * 1024 && code.lines().all(|line| line.len() <= 4096))
    else {
        return Vec::new();
    };
    static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
    static THEME: OnceLock<Theme> = OnceLock::new();
    let syntaxes = SYNTAXES.get_or_init(SyntaxSet::load_defaults_newlines);
    let Some(syntax) = syntaxes.find_syntax_by_token(language) else {
        return Vec::new();
    };
    let theme = THEME.get_or_init(|| {
        ThemeSet::load_defaults()
            .themes
            .remove("InspiredGitHub")
            .unwrap_or_default()
    });
    let mut engine = HighlightLines::new(syntax, theme);
    let mut highlights: Vec<Highlight> = Vec::new();
    let mut offset = 0;
    for line in LinesWithEndings::from(code) {
        let Ok(parts) = engine.highlight_line(line, syntaxes) else {
            return Vec::new();
        };
        for (style, text) in parts {
            let end = offset + text.len();
            let rgb = [style.foreground.r, style.foreground.g, style.foreground.b];
            if let Some(previous) = highlights.last_mut().filter(|part| part.rgb == rgb) {
                previous.display.end = end;
            } else {
                highlights.push(Highlight {
                    display: offset..end,
                    rgb,
                });
            }
            offset = end;
        }
    }
    highlights
}
