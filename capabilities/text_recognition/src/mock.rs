use std::sync::Mutex;

use crate::{HandwrittenStroke, RecognizedLine, TextRecognitionEffects, TextRecognitionError};

/// Text recognition for unattended scenarios: reads whatever a test told it
/// to read next ([`Self::will_recognize`]), nothing by default, and records
/// every call's strokes.
#[derive(Debug, Default)]
pub struct MockTextRecognition {
    next_lines: Mutex<Vec<Vec<RecognizedLine>>>,
    recognized_strokes: Mutex<Vec<Vec<HandwrittenStroke>>>,
}

impl MockTextRecognition {
    /// The lines the next call reads (queued: each call takes one entry).
    pub fn will_recognize(&self, lines: Vec<RecognizedLine>) {
        if let Ok(mut next) = self.next_lines.lock() {
            next.push(lines);
        }
    }

    /// The strokes handed to each call so far.
    pub fn recognized_strokes(&self) -> Vec<Vec<HandwrittenStroke>> {
        self.recognized_strokes
            .lock()
            .map(|strokes| strokes.clone())
            .unwrap_or_default()
    }
}

impl TextRecognitionEffects for MockTextRecognition {
    fn recognize(
        &self,
        strokes: Vec<HandwrittenStroke>,
        _languages: Vec<String>,
    ) -> Result<Vec<RecognizedLine>, TextRecognitionError> {
        if let Ok(mut recorded) = self.recognized_strokes.lock() {
            recorded.push(strokes);
        }
        let mut next = self
            .next_lines
            .lock()
            .map_err(|_| TextRecognitionError::Failed("mock lock poisoned".into()))?;
        Ok(if next.is_empty() {
            Vec::new()
        } else {
            next.remove(0)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HandwrittenPoint, RecognizedBox};

    // Scenario: a test queues two readings, the second with a box; the mock
    // hands them out in order, then reads nothing, and remembers each call's
    // strokes.
    #[test]
    fn reads_what_it_was_told_in_order_then_nothing() {
        let mock = MockTextRecognition::default();
        let placed = RecognizedLine {
            text: "Milk".into(),
            confidence: 0.9,
            box_: RecognizedBox {
                x: 10.0,
                y: 20.0,
                width: 300.0,
                height: 40.0,
            },
        };
        let stroke = HandwrittenStroke {
            points: vec![HandwrittenPoint {
                x: 1.0,
                y: 2.0,
                t_ms: 3,
                width: 2.4,
            }],
        };
        mock.will_recognize(vec![]);
        mock.will_recognize(vec![placed.clone()]);
        assert_eq!(mock.recognize(vec![], vec![]), Ok(vec![]));
        assert_eq!(
            mock.recognize(vec![stroke.clone()], vec![]),
            Ok(vec![placed])
        );
        assert_eq!(mock.recognize(vec![], vec![]), Ok(vec![]));
        assert_eq!(
            mock.recognized_strokes(),
            vec![vec![], vec![stroke], vec![]]
        );
    }
}
