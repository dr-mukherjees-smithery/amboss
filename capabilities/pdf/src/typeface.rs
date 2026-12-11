//! A TrueType font as a layout and the writer read it: which glyph a
//! character has, how far a text advances at a size, where the ascender
//! lies. The same reading on both sides, so a line measured here breaks
//! where the embedded font draws it. Kerning is left out: an advance is
//! the glyphs' `hmtx` widths summed.

use ttf_parser::{Face, GlyphId, name_id};

use crate::PdfError;

#[derive(Debug, Clone, PartialEq)]
pub struct Typeface {
    data: Vec<u8>,
    units_per_em: f32,
    ascender: i16,
    descender: i16,
    cap_height: i16,
    italic_angle: f32,
    bbox: [i16; 4],
    post_script_name: String,
}

impl Typeface {
    /// The first face of a TrueType file with a character map and
    /// horizontal metrics.
    pub fn try_new(data: Vec<u8>) -> Result<Self, PdfError> {
        let face = Face::parse(&data, 0).map_err(|error| PdfError::Font(error.to_string()))?;
        if face.glyph_hor_advance(GlyphId(0)).is_none() {
            return Err(PdfError::Font("no horizontal metrics".into()));
        }
        if face.glyph_index('a').is_none() && face.glyph_index('A').is_none() {
            return Err(PdfError::Font("no character map".into()));
        }
        let bbox = face.global_bounding_box();
        let post_script_name = face
            .names()
            .into_iter()
            .filter(|name| name.name_id == name_id::POST_SCRIPT_NAME)
            .find_map(|name| name.to_string())
            .unwrap_or_else(|| "Font".into());
        let parsed = Self {
            units_per_em: f32::from(face.units_per_em()),
            ascender: face.ascender(),
            descender: face.descender(),
            cap_height: face.capital_height().unwrap_or_else(|| face.ascender()),
            italic_angle: face.italic_angle(),
            bbox: [bbox.x_min, bbox.y_min, bbox.x_max, bbox.y_max],
            post_script_name,
            data,
        };
        Ok(parsed)
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The font's PostScript name, the PDF's `BaseFont`.
    pub fn post_script_name(&self) -> &str {
        &self.post_script_name
    }

    pub fn units_per_em(&self) -> f32 {
        self.units_per_em
    }

    pub fn has_glyph(&self, ch: char) -> bool {
        self.face()
            .is_some_and(|face| face.glyph_index(ch).is_some())
    }

    /// The glyph of each character, `.notdef` (0) for one the font lacks.
    pub fn glyph_ids(&self, text: &str) -> Vec<u16> {
        let Some(face) = self.face() else {
            return text.chars().map(|_| 0).collect();
        };
        text.chars()
            .map(|ch| face.glyph_index(ch).map_or(0, |glyph| glyph.0))
            .collect()
    }

    /// A glyph's advance in font units; 0 for an unknown glyph.
    pub fn advance_units(&self, glyph: u16) -> u16 {
        self.face()
            .and_then(|face| face.glyph_hor_advance(GlyphId(glyph)))
            .unwrap_or(0)
    }

    /// How far `text` advances at `size_pt`, the glyphs' widths summed.
    pub fn advance_pt(&self, text: &str, size_pt: f32) -> f32 {
        let units: u32 = self
            .glyph_ids(text)
            .into_iter()
            .map(|glyph| u32::from(self.advance_units(glyph)))
            .sum();
        self.scaled(units as f32, size_pt)
    }

    pub fn ascent_pt(&self, size_pt: f32) -> f32 {
        self.scaled(f32::from(self.ascender), size_pt)
    }

    /// Negative: below the baseline.
    pub fn descent_pt(&self, size_pt: f32) -> f32 {
        self.scaled(f32::from(self.descender), size_pt)
    }

    pub fn cap_height_pt(&self, size_pt: f32) -> f32 {
        self.scaled(f32::from(self.cap_height), size_pt)
    }

    /// The `post` table's italic angle, degrees counter-clockwise from the
    /// vertical; 0 for an upright face.
    pub fn italic_angle(&self) -> f32 {
        self.italic_angle
    }

    /// The glyphs' bounding box in font units: x min, y min, x max, y max.
    pub fn bbox_units(&self) -> [i16; 4] {
        self.bbox
    }

    fn face(&self) -> Option<Face<'_>> {
        Face::parse(&self.data, 0).ok()
    }

    fn scaled(&self, units: f32, size_pt: f32) -> f32 {
        units * size_pt / self.units_per_em
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn fixture() -> Vec<u8> {
        include_bytes!("../fixtures/Fraunces-400.ttf").to_vec()
    }

    // Scenario: the advance of a text is its characters' advances summed;
    // a character the font lacks counts .notdef's, and is reported missing.
    #[test]
    fn advances_add_up() {
        let face = Typeface::try_new(fixture()).unwrap();
        let a = face.advance_pt("a", 10.0);
        let b = face.advance_pt("b", 10.0);
        assert!(a > 0.0 && b > 0.0);
        assert!((face.advance_pt("ab", 10.0) - (a + b)).abs() < 1e-4);
        assert!(face.has_glyph('ü'));
        assert!(!face.has_glyph('\u{1F600}'));
        assert_eq!(face.glyph_ids("\u{1F600}"), vec![0]);
        assert!(face.ascent_pt(10.0) > 0.0 && face.descent_pt(10.0) < 0.0);
        assert_eq!(face.post_script_name(), "Fraunces-Regular");
    }

    // Scenario: bytes that are no font are refused.
    #[test]
    fn not_a_font_is_refused() {
        assert!(matches!(
            Typeface::try_new(b"hello".to_vec()),
            Err(PdfError::Font(_))
        ));
    }
}
