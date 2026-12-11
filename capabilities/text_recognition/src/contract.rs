use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextRecognitionError {
    /// The platform has no text recognition (the host, an old OS), or its
    /// recognizer is not ready (Digital Ink's model is not downloaded).
    #[error("text recognition unavailable: {0}")]
    Unavailable(String),
    /// The recognizer failed.
    #[error("text recognition failed: {0}")]
    Failed(String),
}

/// One point of a stroke: where it lies (in the caller's coordinates), when
/// it was drawn and how wide the line is there.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HandwrittenPoint {
    pub x: f32,
    pub y: f32,
    /// Milliseconds since 1970.
    pub t_ms: i64,
    /// The line's width at the point, in the same unit as `x` and `y`.
    pub width: f32,
}

/// A stroke, its points in the order they were drawn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandwrittenStroke {
    pub points: Vec<HandwrittenPoint>,
}

/// Where a recognized line lies, in the strokes' coordinates: origin and
/// size of the box around what was read.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecognizedBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One line of handwriting read as text, top to bottom as written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecognizedLine {
    pub text: String,
    /// The recognizer's confidence in the line, 0 to 1.
    pub confidence: f32,
    /// The box the line lies in, so the caller can tell the strokes read
    /// from those that stay.
    #[serde(rename = "box")]
    pub box_: RecognizedBox,
}

/// Handwriting read as text. Reading takes a while (and may wait for a
/// recognizer): a command triggers it as a follow-up effect and a settle
/// command takes the lines.
pub trait TextRecognitionEffects {
    /// The lines read in `strokes`, in reading order. `languages` are BCP
    /// 47 tags in order of preference; one the recognizer does not know is
    /// skipped, none known means the recognizer's default. No strokes read
    /// as no lines.
    #[effect(read)]
    fn recognize(
        &self,
        strokes: Vec<HandwrittenStroke>,
        languages: Vec<String>,
    ) -> Result<Vec<RecognizedLine>, TextRecognitionError>;
}
