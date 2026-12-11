//! A text measure for command-line tools and tests: every UTF-16 unit
//! advances [`MOCK_ADVANCE_PT`], whatever its font, a hidden one nothing;
//! a line breaks before the unit that would not fit, whole words or not.
//! At 280 pt a line holds 40 units.

use crate::{FontSpec, MeasureRequest, TextMeasureEffects, TextMeasureError};

/// The advance of every shown UTF-16 unit.
pub const MOCK_ADVANCE_PT: f32 = 7.0;

#[derive(Debug, Default, Clone, Copy)]
pub struct MockTextMeasure;

impl TextMeasureEffects for MockTextMeasure {
    fn line_ends(&self, request: MeasureRequest) -> Result<Vec<u32>, TextMeasureError> {
        request.check()?;
        let units: Vec<u16> = request.text.encode_utf16().collect();
        let font_at = |at: u32| {
            request
                .runs
                .iter()
                .find(|run| run.start_utf16 <= at && at < run.start_utf16 + run.len_utf16)
                .map_or(&request.base, |run| &run.font)
        };
        let indent_at = |at: u32, first: bool| {
            request
                .indents
                .iter()
                .find(|indent| {
                    indent.start_utf16 <= at && at < indent.start_utf16 + indent.len_utf16
                })
                .map_or(0.0, |indent| {
                    if first {
                        indent.first_line_pt
                    } else {
                        indent.head_pt
                    }
                })
        };
        let mut ends = Vec::new();
        let mut used = 0.0_f32;
        let mut line_start = 0_u32;
        let mut first_of_paragraph = true;
        for (index, unit) in (0_u32..).zip(units.iter()) {
            if index == line_start {
                used = indent_at(index, first_of_paragraph);
            }
            if *unit == u16::from(b'\n') {
                ends.push(index + 1);
                line_start = index + 1;
                first_of_paragraph = true;
                continue;
            }
            let advance = match font_at(index) {
                FontSpec::Hidden => 0.0,
                _ => MOCK_ADVANCE_PT,
            };
            // A line takes at least one unit, however narrow it is.
            if used + advance > request.width_pt && index > line_start {
                ends.push(index);
                line_start = index;
                first_of_paragraph = false;
                used = indent_at(index, false);
            }
            used += advance;
        }
        let length = u32::try_from(units.len()).unwrap_or(u32::MAX);
        if line_start < length {
            ends.push(length);
        }
        Ok(ends)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FontRun, ParagraphIndent};

    fn request(text: &str, width_pt: f32) -> MeasureRequest {
        MeasureRequest {
            text: text.to_string(),
            width_pt,
            base: FontSpec::Named {
                name: "Caveat-Regular".to_string(),
                size_pt: 22.0,
            },
            runs: vec![],
            indents: vec![],
        }
    }

    // Scenario: at 280 pt a line holds 40 units; a longer one wraps, a
    // newline ends its line and is counted to it, a trailing newline starts
    // no line, an empty text has none.
    #[test]
    fn forty_units_fill_a_line_at_280_pt() {
        let long = "x".repeat(43);
        assert_eq!(
            MockTextMeasure.line_ends(request(&long, 280.0)),
            Ok(vec![40, 43])
        );
        assert_eq!(
            MockTextMeasure.line_ends(request("ab\ncd", 280.0)),
            Ok(vec![3, 5])
        );
        assert_eq!(
            MockTextMeasure.line_ends(request("ab\n\n", 280.0)),
            Ok(vec![3, 4])
        );
        assert_eq!(MockTextMeasure.line_ends(request("", 280.0)), Ok(vec![]));
    }

    // Scenario: hidden marks take no room, so a line holds them besides its
    // 40 shown units; an indented paragraph's lines hold fewer.
    #[test]
    fn hidden_runs_take_no_room_and_indents_narrow_the_line() {
        let text = format!("**{}**", "x".repeat(40));
        let mut bold = request(&text, 280.0);
        bold.runs = vec![
            FontRun {
                start_utf16: 0,
                len_utf16: 2,
                font: FontSpec::Hidden,
            },
            FontRun {
                start_utf16: 42,
                len_utf16: 2,
                font: FontSpec::Hidden,
            },
        ];
        assert_eq!(MockTextMeasure.line_ends(bold), Ok(vec![44]));

        let mut quote = request(&"y".repeat(80), 280.0);
        quote.indents = vec![ParagraphIndent {
            start_utf16: 0,
            len_utf16: 80,
            first_line_pt: 14.0,
            head_pt: 28.0,
        }];
        assert_eq!(MockTextMeasure.line_ends(quote), Ok(vec![38, 74, 80]));
    }

    // Scenario: runs that overlap, leave the text, or a width of nothing are
    // no request to measure.
    #[test]
    fn an_ill_formed_request_is_refused() {
        let mut overlapping = request("abcdef", 280.0);
        overlapping.runs = vec![
            FontRun {
                start_utf16: 0,
                len_utf16: 3,
                font: FontSpec::Hidden,
            },
            FontRun {
                start_utf16: 2,
                len_utf16: 2,
                font: FontSpec::Hidden,
            },
        ];
        assert!(matches!(
            MockTextMeasure.line_ends(overlapping),
            Err(TextMeasureError::InvalidRequest(_))
        ));
        let mut outside = request("ab", 280.0);
        outside.runs = vec![FontRun {
            start_utf16: 1,
            len_utf16: 2,
            font: FontSpec::Hidden,
        }];
        assert!(matches!(
            MockTextMeasure.line_ends(outside),
            Err(TextMeasureError::InvalidRequest(_))
        ));
        assert!(matches!(
            MockTextMeasure.line_ends(request("ab", 0.0)),
            Err(TextMeasureError::InvalidRequest(_))
        ));
    }
}
