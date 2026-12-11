//! The platform's recognizer behind the contract, chosen by the target:
//! Vision on Apple platforms ([`crate::apple`]), ML Kit Digital Ink on
//! Android ([`crate::android`]); elsewhere none. The strokes and the lines
//! cross as UTF-8 JSON.

use crate::{HandwrittenStroke, RecognizedLine, TextRecognitionEffects, TextRecognitionError};

/// A platform failure the contract names: the recognizer is not there or
/// not ready. Swift's `ambossFailWith(0, …)`, Kotlin's `AmbossFailure(0, …)`.
#[cfg(any(target_os = "ios", target_os = "macos", target_os = "android"))]
const UNAVAILABLE: u32 = 0;

/// Handwriting read by the platform's recognizer: on Apple platforms
/// Vision's `VNRecognizeTextRequest` (accurate, language-corrected) over the
/// strokes drawn dark on white; on Android ML Kit Digital Ink over the
/// strokes, its model for the languages asked for downloaded first
/// (`HandwritingModel` in Kotlin).
#[derive(Debug, Default, Clone, Copy)]
pub struct TextRecognitionCapability;

impl TextRecognitionEffects for TextRecognitionCapability {
    fn recognize(
        &self,
        strokes: Vec<HandwrittenStroke>,
        languages: Vec<String>,
    ) -> Result<Vec<RecognizedLine>, TextRecognitionError> {
        if strokes.iter().all(|stroke| stroke.points.is_empty()) {
            return Ok(Vec::new());
        }
        let strokes_json = serde_json::to_string(&strokes)
            .map_err(|error| TextRecognitionError::Failed(error.to_string()))?;
        let languages_json = serde_json::to_string(&languages)
            .map_err(|error| TextRecognitionError::Failed(error.to_string()))?;
        let lines = platform_recognize(&strokes_json, &languages_json)?;
        serde_json::from_slice(&lines)
            .map_err(|error| TextRecognitionError::Failed(error.to_string()))
    }
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn platform_recognize(strokes: &str, languages: &str) -> Result<Vec<u8>, TextRecognitionError> {
    use amboss_ffi_apple::SwiftFailure;
    crate::apple::recognize(strokes, languages).map_err(|failure| match failure {
        SwiftFailure::Typed {
            code: UNAVAILABLE,
            message,
        } => TextRecognitionError::Unavailable(message),
        other => TextRecognitionError::Failed(other.to_string()),
    })
}

#[cfg(target_os = "android")]
fn platform_recognize(strokes: &str, languages: &str) -> Result<Vec<u8>, TextRecognitionError> {
    use amboss_ffi_android::jni::JniError;
    crate::android::recognize(strokes, languages)
        .map(String::into_bytes)
        .map_err(|error| match error {
            JniError::Failure { code, msg } if code.unsigned_abs() == UNAVAILABLE => {
                TextRecognitionError::Unavailable(msg)
            }
            other => TextRecognitionError::Failed(other.to_string()),
        })
}

#[cfg(not(any(target_os = "ios", target_os = "macos", target_os = "android")))]
fn platform_recognize(_strokes: &str, _languages: &str) -> Result<Vec<u8>, TextRecognitionError> {
    Err(TextRecognitionError::Unavailable(
        "no text recognition on this platform".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HandwrittenPoint;

    fn point(x: f32, y: f32, t_ms: i64) -> HandwrittenPoint {
        HandwrittenPoint {
            x,
            y,
            t_ms,
            width: 4.0,
        }
    }

    // Scenario: a page without strokes is read as nothing, without asking the
    // platform (which may have no recognizer at all).
    #[test]
    fn no_strokes_read_as_no_lines() {
        let recognition = TextRecognitionCapability;
        assert_eq!(recognition.recognize(vec![], vec!["en".into()]), Ok(vec![]));
        assert_eq!(
            recognition.recognize(vec![HandwrittenStroke { points: vec![] }], vec![]),
            Ok(vec![])
        );
    }

    // Scenario: the strokes cross as the JSON the Swift and Kotlin sides
    // decode — `points` of `x`, `y`, `t_ms`, `width` — and the lines come
    // back with their `box`.
    #[test]
    fn the_strokes_and_lines_cross_as_json() {
        let strokes = vec![HandwrittenStroke {
            points: vec![point(1.0, 2.0, 3)],
        }];
        assert_eq!(
            serde_json::to_string(&strokes).ok(),
            Some(r#"[{"points":[{"x":1.0,"y":2.0,"t_ms":3,"width":4.0}]}]"#.to_string())
        );
        let lines: Vec<RecognizedLine> = serde_json::from_str(
            r#"[{"text":"Milk","confidence":0.5,"box":{"x":12.0,"y":30.0,"width":240.0,"height":48.0}}]"#,
        )
        .unwrap_or_default();
        assert_eq!(lines.first().map(|line| line.box_.height), Some(48.0));
    }

    // Scenario: on a Mac Vision reads for real: a word written in block
    // strokes is read as one line, and the line lies where the strokes are
    // – the box is in the strokes' coordinates, not the picture's pixels.
    // (What Vision reads in such geometric letters is its business:
    // "HELLO" comes back garbled at the accurate level.)
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_reads_through_vision_in_the_strokes_coordinates() {
        let stroke = |points: &[(f32, f32)]| HandwrittenStroke {
            points: points
                .iter()
                .enumerate()
                .map(|(index, (x, y))| point(*x, *y, index as i64 * 10))
                .collect(),
        };
        // "HELLO" in block letters, from (100, 100) to (340, 160).
        let (top, bottom) = (100.0, 160.0);
        let strokes = vec![
            stroke(&[(100.0, top), (100.0, bottom)]),
            stroke(&[(140.0, top), (140.0, bottom)]),
            stroke(&[(100.0, 130.0), (140.0, 130.0)]),
            stroke(&[(190.0, top), (160.0, top), (160.0, bottom), (190.0, bottom)]),
            stroke(&[(160.0, 130.0), (185.0, 130.0)]),
            stroke(&[(210.0, top), (210.0, bottom), (240.0, bottom)]),
            stroke(&[(260.0, top), (260.0, bottom), (290.0, bottom)]),
            stroke(&[
                (310.0, top),
                (340.0, top),
                (340.0, bottom),
                (310.0, bottom),
                (310.0, top),
            ]),
        ];
        let lines = TextRecognitionCapability
            .recognize(strokes, vec!["en-US".into()])
            .unwrap_or_else(|error| panic!("Vision failed: {error}"));
        assert_eq!(lines.len(), 1, "{lines:?}");
        let found = lines
            .first()
            .map(|line| line.box_.clone())
            .unwrap_or_default();
        let near = |value: f64, expected: f64| (value - expected).abs() < 10.0;
        assert!(near(found.x, 100.0) && near(found.y, 100.0), "{found:?}");
        assert!(
            near(found.width, 240.0) && near(found.height, 60.0),
            "{found:?}"
        );
    }
}
