use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A font a run of text is set in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FontSpec {
    /// A font by its name: the PostScript name on Apple platforms
    /// (`Caveat-SemiBold`), the name it was registered under on Android
    /// (`TextMeasure.register`).
    Named { name: String, size_pt: f32 },
    /// The system's monospaced font.
    Monospace { size_pt: f32 },
    /// Takes no room: a mark kept in the text but not shown.
    Hidden,
}

/// `font` for the UTF-16 range `start_utf16 .. start_utf16 + len_utf16`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FontRun {
    pub start_utf16: u32,
    pub len_utf16: u32,
    pub font: FontSpec,
}

/// The paragraphs in the UTF-16 range start indented: their first line by
/// `first_line_pt`, every further line by `head_pt` (a hanging indent when
/// they differ).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParagraphIndent {
    pub start_utf16: u32,
    pub len_utf16: u32,
    pub first_line_pt: f32,
    pub head_pt: f32,
}

/// A text to lay out at `width_pt`: in `base`, but where a run gives
/// another font; indented where an indent says so. Runs do not overlap, nor
/// do indents, and each lies inside the text ([`MeasureRequest::check`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeasureRequest {
    pub text: String,
    pub width_pt: f32,
    pub base: FontSpec,
    pub runs: Vec<FontRun>,
    pub indents: Vec<ParagraphIndent>,
}

impl MeasureRequest {
    /// Whether the request is one to measure: a width above zero, the runs
    /// and the indents inside the text, in order, not overlapping.
    pub fn check(&self) -> Result<(), TextMeasureError> {
        if self.width_pt.is_nan() || self.width_pt <= 0.0 {
            return Err(TextMeasureError::InvalidRequest(format!(
                "a width of {} pt",
                self.width_pt
            )));
        }
        let length = u32::try_from(self.text.encode_utf16().count()).unwrap_or(u32::MAX);
        in_order(
            self.runs.iter().map(|run| (run.start_utf16, run.len_utf16)),
            length,
            "run",
        )?;
        in_order(
            self.indents
                .iter()
                .map(|indent| (indent.start_utf16, indent.len_utf16)),
            length,
            "indent",
        )?;
        Ok(())
    }
}

/// Whether the UTF-16 ranges (start, length) lie in a text of `length`, in
/// order, without overlapping.
fn in_order(
    ranges: impl Iterator<Item = (u32, u32)>,
    length: u32,
    what: &str,
) -> Result<(), TextMeasureError> {
    let mut earliest = 0_u32;
    for (start, len) in ranges {
        match start.checked_add(len).filter(|end| *end <= length) {
            Some(end) if start >= earliest => earliest = end,
            _ => {
                return Err(TextMeasureError::InvalidRequest(format!(
                    "the {what} at {start}+{len} overlaps another or leaves the text of {length}"
                )));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextMeasureError {
    /// No text layout on this platform, or it is not ready.
    #[error("text measure unavailable: {0}")]
    Unavailable(String),
    /// The platform has no font of that name (on Android: none registered).
    #[error("no font named {0}")]
    UnknownFont(String),
    #[error("not a request to measure: {0}")]
    InvalidRequest(String),
}

/// Laying a text out is fast and needs no IO: `inline`, so a command
/// takes this effect as an argument and calls it under its lock.
pub trait TextMeasureEffects {
    /// The UTF-16 end of every laid-out line, in order, a line's newline
    /// counted to it: `"ab\ncd"` laid out as two lines ends at 3 and 5. The
    /// last end is the text's length; an empty text has no line, and a
    /// trailing newline starts none.
    #[effect(inline)]
    fn line_ends(&self, request: MeasureRequest) -> Result<Vec<u32>, TextMeasureError>;
}
