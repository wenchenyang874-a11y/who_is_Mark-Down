//! Compatibility for matrix row lengths that MiTeX otherwise emits as glyphs.

use std::{borrow::Cow, ops::Range};

struct Environment<'a> {
    name: &'a str,
    opening: usize,
    depth: usize,
    is_matrix: bool,
    row_gap: Option<Length>,
    uniform: bool,
    breaks: usize,
}

#[derive(Clone, Copy, PartialEq)]
struct Length {
    value: f64,
    unit: &'static str,
}

impl Length {
    fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        let index = input.find(|c: char| c.is_ascii_alphabetic())?;
        let number = input[..index].trim_end();
        if !number
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'+' | b'-'))
        {
            return None;
        }
        let value = number.parse::<f64>().ok()?;
        let unit = match &input[index..] {
            "pt" => "pt",
            "em" => "em",
            "mm" => "mm",
            "cm" => "cm",
            "in" => "in",
            _ => return None,
        };
        (value.is_finite() && value.abs() <= 500.0).then_some(Self { value, unit })
    }
}

pub fn normalize(source: &str) -> Cow<'_, str> {
    if !source.contains(r"\\") || !source.contains('[') {
        return Cow::Borrowed(source);
    }
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut environments: Vec<Environment<'_>> = Vec::new();
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut depth = 0_usize;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                index += bytes[index..]
                    .iter()
                    .position(|&c| c == b'\n')
                    .unwrap_or(bytes.len() - index);
            }
            b'{' => {
                depth += 1;
                index += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                index += 1;
            }
            b'\\' if bytes.get(index + 1) == Some(&b'\\') => {
                index += 2;
                if let Some(current) = environments.last_mut()
                    && current.is_matrix
                    && current.depth == depth
                {
                    let rest =
                        source[index..].trim_start_matches(|c: char| c.is_ascii_whitespace());
                    let gap = rest
                        .strip_prefix('[')
                        .and_then(|rest| rest.split_once(']'))
                        .and_then(|(value, _)| Some((Length::parse(value)?, value.len() + 2)));
                    if let Some((_, length)) = gap {
                        let start = source.len() - rest.len();
                        edits.push((start..start + length, String::new()));
                        index = start + length;
                    }
                    let value = gap.map(|(gap, _)| gap).filter(|gap| gap.value != 0.0);
                    if current.breaks == 0 {
                        current.row_gap = value;
                    } else {
                        current.uniform &= current.row_gap == value;
                    }
                    current.breaks += 1;
                }
            }
            b'\\' => {
                let tail = &source[index + 1..];
                let command_len = tail.bytes().take_while(u8::is_ascii_alphabetic).count();
                let command = &tail[..command_len];
                index += 1 + command_len;
                if command_len == 0 {
                    index += tail.chars().next().map_or(0, char::len_utf8);
                } else if matches!(command, "begin" | "end") {
                    let rest =
                        source[index..].trim_start_matches(|c: char| c.is_ascii_whitespace());
                    if let Some((name, body)) =
                        rest.strip_prefix('{').and_then(|rest| rest.split_once('}'))
                    {
                        index = source.len() - body.len();
                        if command == "begin" {
                            environments.push(Environment {
                                name,
                                opening: index,
                                depth,
                                is_matrix: matches!(
                                    name,
                                    "matrix"
                                        | "pmatrix"
                                        | "bmatrix"
                                        | "Bmatrix"
                                        | "vmatrix"
                                        | "Vmatrix"
                                ),
                                row_gap: None,
                                uniform: true,
                                breaks: 0,
                            });
                        } else if environments
                            .last()
                            .is_some_and(|current| current.name == name)
                            && let Some(current) = environments.pop()
                            && current.uniform
                            && let Some(gap) = current.row_gap
                        {
                            // MiTeX forwards named arguments to Typst's matrix constructor.
                            // Only pass a parsed length, never original LaTeX as Typst code.
                            edits.push((
                                current.opening..current.opening,
                                format!(
                                    r"\iftypst row-gap: #(0.2em + ({}{})), \fi ",
                                    gap.value, gap.unit
                                ),
                            ));
                        }
                    }
                }
            }
            _ => index += 1,
        }
    }
    if edits.is_empty() {
        return Cow::Borrowed(source);
    }
    edits.sort_unstable_by_key(|(range, _)| range.start);
    let mut result = String::with_capacity(source.len());
    let mut index = 0;
    for (range, text) in edits {
        result.push_str(&source[index..range.start]);
        result.push_str(&text);
        index = range.end;
    }
    result.push_str(&source[index..]);
    Cow::Owned(result)
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn spacing_applies_to_its_matrix_and_preserves_literal_brackets() {
        let source =
            r"\begin{bmatrix}a\\[6pt]b\end{bmatrix}+\begin{pmatrix}a\\[2pt]b\end{pmatrix}+[6pt]";
        assert_eq!(
            normalize(source),
            r"\begin{bmatrix}\iftypst row-gap: #(0.2em + (6pt)), \fi a\\b\end{bmatrix}+\begin{pmatrix}\iftypst row-gap: #(0.2em + (2pt)), \fi a\\b\end{pmatrix}+[6pt]"
        );
        let literal = r"\begin{bmatrix}a\\[x]b\end{bmatrix}+\text{a\\[6pt]b}";
        assert_eq!(normalize(literal), literal);
    }

    #[test]
    fn mixed_spacing_parameters_stay_invisible_and_use_default_gap() {
        let source = r"\begin{bmatrix}a\\[6pt]b\\c\end{bmatrix}";
        assert_eq!(normalize(source), r"\begin{bmatrix}a\\b\\c\end{bmatrix}");
    }
}
