//! The platform's text layout behind the contract: TextKit on Apple
//! platforms ([`crate::apple`]), `StaticLayout` on Android
//! ([`crate::android`]); none elsewhere. The request crosses as JSON
//! ([`WireRequest`]), the line ends come back as a JSON array.

use serde::Serialize;

use crate::{FontSpec, MeasureRequest, TextMeasureEffects, TextMeasureError};

/// A font as Swift and Kotlin read it: a kind, and a name and size where
/// the kind has them.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireFont {
    kind: &'static str,
    name: Option<String>,
    size: f32,
}

impl From<&FontSpec> for WireFont {
    fn from(font: &FontSpec) -> Self {
        match font {
            FontSpec::Named { name, size_pt } => Self {
                kind: "named",
                name: Some(name.clone()),
                size: *size_pt,
            },
            FontSpec::Monospace { size_pt } => Self {
                kind: "monospace",
                name: None,
                size: *size_pt,
            },
            FontSpec::Hidden => Self {
                kind: "hidden",
                name: None,
                size: 0.0,
            },
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireRun {
    start: u32,
    length: u32,
    font: WireFont,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireIndent {
    start: u32,
    length: u32,
    first_line: f32,
    head: f32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireRequest {
    text: String,
    width: f32,
    base: WireFont,
    runs: Vec<WireRun>,
    indents: Vec<WireIndent>,
}

impl From<MeasureRequest> for WireRequest {
    fn from(request: MeasureRequest) -> Self {
        Self {
            base: WireFont::from(&request.base),
            runs: request
                .runs
                .iter()
                .map(|run| WireRun {
                    start: run.start_utf16,
                    length: run.len_utf16,
                    font: WireFont::from(&run.font),
                })
                .collect(),
            indents: request
                .indents
                .iter()
                .map(|indent| WireIndent {
                    start: indent.start_utf16,
                    length: indent.len_utf16,
                    first_line: indent.first_line_pt,
                    head: indent.head_pt,
                })
                .collect(),
            text: request.text,
            width: request.width_pt,
        }
    }
}

fn unavailable(error: impl std::fmt::Display) -> TextMeasureError {
    TextMeasureError::Unavailable(error.to_string())
}

/// The platform's text layout.
#[derive(Debug, Default, Clone, Copy)]
pub struct TextMeasureCapability;

impl TextMeasureEffects for TextMeasureCapability {
    fn line_ends(&self, request: MeasureRequest) -> Result<Vec<u32>, TextMeasureError> {
        request.check()?;
        if request.text.is_empty() {
            return Ok(Vec::new());
        }
        let json = serde_json::to_string(&WireRequest::from(request)).map_err(unavailable)?;
        let answer = platform_line_ends(&json)?;
        serde_json::from_slice(&answer).map_err(unavailable)
    }
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn platform_line_ends(json: &str) -> Result<Vec<u8>, TextMeasureError> {
    crate::apple::line_ends(json)
}

#[cfg(target_os = "android")]
fn platform_line_ends(json: &str) -> Result<Vec<u8>, TextMeasureError> {
    crate::android::line_ends(json)
}

#[cfg(not(any(target_os = "ios", target_os = "macos", target_os = "android")))]
fn platform_line_ends(_json: &str) -> Result<Vec<u8>, TextMeasureError> {
    Err(TextMeasureError::Unavailable(
        "no text layout on this platform".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FontRun, ParagraphIndent};

    fn helvetica(text: &str, width_pt: f32) -> MeasureRequest {
        MeasureRequest {
            text: text.to_string(),
            width_pt,
            base: FontSpec::Named {
                name: "Helvetica".to_string(),
                size_pt: 20.0,
            },
            runs: vec![],
            indents: vec![],
        }
    }

    // Scenario: Swift and Kotlin read the request as one JSON shape: a
    // font's kind, name and size; runs and indents by their UTF-16 range.
    #[test]
    fn the_request_crosses_as_one_json_shape() {
        let mut request = helvetica("**a**", 100.0);
        request.runs = vec![FontRun {
            start_utf16: 0,
            len_utf16: 2,
            font: FontSpec::Hidden,
        }];
        request.indents = vec![ParagraphIndent {
            start_utf16: 0,
            len_utf16: 5,
            first_line_pt: 1.0,
            head_pt: 2.0,
        }];
        assert_eq!(
            serde_json::to_string(&WireRequest::from(request)).ok(),
            Some(
                r#"{"text":"**a**","width":100.0,"base":{"kind":"named","name":"Helvetica","size":20.0},"runs":[{"start":0,"length":2,"font":{"kind":"hidden","name":null,"size":0.0}}],"indents":[{"start":0,"length":5,"firstLine":1.0,"head":2.0}]}"#
                    .to_string()
            )
        );
    }

    // Scenario: an empty text has no line, without asking the platform.
    #[test]
    fn an_empty_text_has_no_line() {
        assert_eq!(
            TextMeasureCapability.line_ends(helvetica("", 100.0)),
            Ok(vec![])
        );
    }

    // Scenario: on a Mac TextKit lays a text out for real: a newline ends
    // its line, a long line wraps at a word, a narrower width takes more
    // lines, hidden marks take no room, an indent narrows the line, an
    // unknown font is refused.
    #[cfg(target_os = "macos")]
    #[test]
    fn textkit_breaks_the_lines() {
        let measure = |request| TextMeasureCapability.line_ends(request);
        assert_eq!(measure(helvetica("ab\ncd", 300.0)), Ok(vec![3, 5]));
        assert_eq!(measure(helvetica("ab\n", 300.0)), Ok(vec![3]));

        let words = "one two three four five six seven eight nine ten";
        let wide = measure(helvetica(words, 300.0)).unwrap_or_default();
        let narrow = measure(helvetica(words, 120.0)).unwrap_or_default();
        assert!(wide.len() >= 2, "{wide:?}");
        assert!(narrow.len() > wide.len(), "{narrow:?} {wide:?}");
        assert_eq!(narrow.last(), Some(&48));
        // Each line breaks after a space: at a word.
        let units: Vec<u16> = words.encode_utf16().collect();
        for end in &narrow[..narrow.len() - 1] {
            assert_eq!(
                units.get(*end as usize - 1),
                Some(&u16::from(b' ')),
                "{narrow:?}"
            );
        }

        let marked = format!("{}{}", "*".repeat(200), words);
        let mut hidden = helvetica(&marked, 300.0);
        hidden.runs = vec![FontRun {
            start_utf16: 0,
            len_utf16: 200,
            font: FontSpec::Hidden,
        }];
        assert_eq!(measure(hidden).map(|ends| ends.len()), Ok(wide.len()));

        let mut indented = helvetica(words, 300.0);
        indented.indents = vec![ParagraphIndent {
            start_utf16: 0,
            len_utf16: 48,
            first_line_pt: 180.0,
            head_pt: 180.0,
        }];
        assert_eq!(measure(indented).map(|ends| ends.len()), Ok(narrow.len()));

        let mut unknown = helvetica("ab", 100.0);
        unknown.base = FontSpec::Named {
            name: "No-Such-Font".to_string(),
            size_pt: 10.0,
        };
        assert_eq!(
            measure(unknown),
            Err(TextMeasureError::UnknownFont("No-Such-Font".to_string()))
        );
    }
}
