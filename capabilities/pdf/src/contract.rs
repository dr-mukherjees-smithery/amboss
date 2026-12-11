//! What a core hands the PDF capability: pages of a size, each holding
//! text runs set in an embedded font at a position, polylines (rules) and
//! filled areas (strokes). Lengths are PDF points (1/72 in); positions count from the
//! page's TOP left, as a layout thinks — the writer flips them. The
//! document is checked before it is written ([`PdfDocument::check`]): a
//! run names a font the document embeds, every length is finite.

use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PdfError {
    /// Not a TrueType font, or one without the tables a PDF needs.
    #[error("not a usable font: {0}")]
    Font(String),
    /// The document names a font it does not embed, a size of zero, …
    #[error("not a document to render: {0}")]
    InvalidDocument(String),
    #[error("the PDF could not be written: {0}")]
    Render(String),
}

/// A page's size in points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PageSize {
    pub width_pt: f32,
    pub height_pt: f32,
}

impl PageSize {
    /// 210 × 297 mm.
    pub const A4_PORTRAIT: Self = Self {
        width_pt: 595.276,
        height_pt: 841.89,
    };
    /// 297 × 210 mm.
    pub const A4_LANDSCAPE: Self = Self {
        width_pt: 841.89,
        height_pt: 595.276,
    };
}

/// The name a document calls one of its embedded fonts by; the runs refer
/// to it. Non-empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FontId(String);

impl FontId {
    pub fn try_new(id: impl Into<String>) -> Result<Self, PdfError> {
        let id = id.into();
        if id.is_empty() {
            return Err(PdfError::InvalidDocument("a font without a name".into()));
        }
        Ok(Self(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A TrueType font file the document embeds, subsetted to the glyphs its
/// runs use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbeddedFont {
    pub id: FontId,
    pub data: Vec<u8>,
}

/// One fragment of a line: a text in one font at one size, its first
/// glyph's origin at (`x_pt`, `baseline_pt`) from the page's top left.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextRun {
    pub x_pt: f32,
    pub baseline_pt: f32,
    pub font: FontId,
    pub size_pt: f32,
    pub text: String,
    /// `0xRRGGBB`.
    pub rgb: u32,
    /// A skew of the glyphs to the right: 0 upright, 0.3 a handwriting's
    /// slant — for a font without an italic.
    pub slant: f32,
    /// A stroke around the filled glyphs, this wide: 0 for none — for a
    /// font without a bold.
    pub stroke_pt: f32,
}

/// A stroked path through points, round-capped and round-joined.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Polyline {
    pub points: Vec<(f32, f32)>,
    pub width_pt: f32,
    /// Red, green, blue, alpha in 0…1.
    pub rgba: [f32; 4],
}

/// A step along an area's outline.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PathStep {
    /// A new outline starts here.
    MoveTo(f32, f32),
    LineTo(f32, f32),
    /// A cubic Bézier curve by its two control points to its end.
    CurveTo {
        first: (f32, f32),
        second: (f32, f32),
        to: (f32, f32),
    },
    /// The outline closes, back to where it started.
    Close,
}

/// A filled area: one or several outlines, filled by the nonzero winding
/// rule – outlines wound the same way fill their union, however they
/// overlap (a stroke of varying width as discs and trapezoids).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fill {
    pub outline: Vec<PathStep>,
    /// Red, green, blue, alpha in 0…1.
    pub rgba: [f32; 4],
}

/// A page: its lines are drawn first, its fills over them, its texts last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfPage {
    pub size: PageSize,
    pub texts: Vec<TextRun>,
    pub lines: Vec<Polyline>,
    pub fills: Vec<Fill>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfDocument {
    /// The document's title, in its metadata.
    pub title: String,
    pub fonts: Vec<EmbeddedFont>,
    pub pages: Vec<PdfPage>,
    /// The document's outline (a reader's bookmarks panel), in order.
    pub bookmarks: Vec<Bookmark>,
}

/// An entry of the document's outline: a title that opens a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub title: String,
    /// The page it opens, counted from 0.
    pub page: usize,
}

impl PdfDocument {
    /// Every run's font embedded (once), every size and width positive,
    /// every coordinate finite, at least one page.
    pub fn check(&self) -> Result<(), PdfError> {
        let invalid = |what: String| Err(PdfError::InvalidDocument(what));
        if self.pages.is_empty() {
            return invalid("no page".into());
        }
        let mut ids: Vec<&FontId> = self.fonts.iter().map(|font| &font.id).collect();
        ids.sort();
        if ids.windows(2).any(|pair| pair.first() == pair.last()) {
            return invalid("a font embedded twice".into());
        }
        for (number, page) in self.pages.iter().enumerate() {
            let number = number + 1;
            if !(positive(page.size.width_pt) && positive(page.size.height_pt)) {
                return invalid(format!("page {number} has no size"));
            }
            for run in &page.texts {
                if !ids.contains(&&run.font) {
                    return invalid(format!(
                        "page {number} uses the font {} the document does not embed",
                        run.font.as_str()
                    ));
                }
                if !positive(run.size_pt) {
                    return invalid(format!("page {number} sets text at {} pt", run.size_pt));
                }
                if ![run.x_pt, run.baseline_pt, run.slant, run.stroke_pt]
                    .iter()
                    .all(|value| value.is_finite())
                    || run.stroke_pt < 0.0
                {
                    return invalid(format!("page {number} places text off the page"));
                }
            }
            for line in &page.lines {
                if !positive(line.width_pt)
                    || line
                        .points
                        .iter()
                        .any(|(x, y)| !(x.is_finite() && y.is_finite()))
                    || line.rgba.iter().any(|value| !(0.0..=1.0).contains(value))
                {
                    return invalid(format!("page {number} draws a line it cannot"));
                }
            }
            for fill in &page.fills {
                let finite = |(x, y): (f32, f32)| x.is_finite() && y.is_finite();
                let starts = matches!(fill.outline.first(), Some(PathStep::MoveTo(..)));
                let drawable = fill.outline.iter().all(|step| match *step {
                    PathStep::MoveTo(x, y) | PathStep::LineTo(x, y) => finite((x, y)),
                    PathStep::CurveTo { first, second, to } => {
                        finite(first) && finite(second) && finite(to)
                    }
                    PathStep::Close => true,
                });
                if !(starts && drawable)
                    || fill.rgba.iter().any(|value| !(0.0..=1.0).contains(value))
                {
                    return invalid(format!("page {number} fills an area it cannot"));
                }
            }
        }
        for bookmark in &self.bookmarks {
            if bookmark.page >= self.pages.len() {
                return invalid(format!(
                    "the bookmark “{}” opens page {}, which the document has not",
                    bookmark.title,
                    bookmark.page + 1
                ));
            }
        }
        Ok(())
    }
}

fn positive(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

/// Writing a document takes tens of milliseconds for a hundred pages with
/// their fonts subsetted: a follow-up effect, settled by a command that
/// takes the bytes.
pub trait PdfEffects {
    #[effect(read)]
    fn render(&self, document: PdfDocument) -> Result<Vec<u8>, PdfError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font(id: &str) -> FontId {
        FontId::try_new(id).unwrap()
    }

    fn run(font_id: &str) -> TextRun {
        TextRun {
            x_pt: 10.0,
            baseline_pt: 20.0,
            font: font(font_id),
            size_pt: 12.0,
            text: "hi".into(),
            rgb: 0,
            slant: 0.0,
            stroke_pt: 0.0,
        }
    }

    fn document(fonts: &[&str], texts: Vec<TextRun>) -> PdfDocument {
        PdfDocument {
            title: "t".into(),
            fonts: fonts
                .iter()
                .map(|id| EmbeddedFont {
                    id: font(id),
                    data: vec![0],
                })
                .collect(),
            pages: vec![PdfPage {
                size: PageSize::A4_LANDSCAPE,
                texts,
                lines: Vec::new(),
                fills: Vec::new(),
            }],
            bookmarks: Vec::new(),
        }
    }

    // Scenario: a run names a font the document does not embed — refused
    // before anything is written; with the font embedded it passes.
    #[test]
    fn a_run_without_its_font_is_refused() {
        assert!(matches!(
            document(&["regular"], vec![run("bold")]).check(),
            Err(PdfError::InvalidDocument(_))
        ));
        assert_eq!(document(&["regular"], vec![run("regular")]).check(), Ok(()));
    }

    // Scenario: no page, a font twice, a size of zero — each refused.
    // Scenario: a bookmark onto page 2 of a one-page document is refused.
    #[test]
    fn a_bookmark_past_the_last_page_is_refused() {
        let mut document = document(&["a"], vec![run("a")]);
        document.bookmarks.push(Bookmark {
            title: "Rome".into(),
            page: 1,
        });
        assert!(matches!(
            document.check(),
            Err(PdfError::InvalidDocument(_))
        ));
        document.bookmarks[0].page = 0;
        assert_eq!(document.check(), Ok(()));
    }

    // Scenario: a filled area passes when its outline starts with a move
    // and every coordinate is a number; one that starts mid-air, holds a
    // NaN, or has an alpha above 1 is refused.
    #[test]
    fn a_fill_needs_an_outline_it_can_draw() {
        let with = |outline: Vec<PathStep>, alpha: f32| {
            let mut document = document(&["r"], Vec::new());
            document.pages[0].fills.push(Fill {
                outline,
                rgba: [0.0, 0.0, 0.0, alpha],
            });
            document.check()
        };
        let triangle = vec![
            PathStep::MoveTo(0.0, 0.0),
            PathStep::LineTo(10.0, 0.0),
            PathStep::CurveTo {
                first: (10.0, 5.0),
                second: (5.0, 10.0),
                to: (0.0, 10.0),
            },
            PathStep::Close,
        ];
        assert_eq!(with(triangle.clone(), 1.0), Ok(()));
        assert!(with(triangle.clone(), 1.5).is_err());
        assert!(with(vec![PathStep::LineTo(1.0, 1.0)], 1.0).is_err());
        assert!(with(Vec::new(), 1.0).is_err());
        assert!(
            with(
                vec![PathStep::MoveTo(0.0, 0.0), PathStep::LineTo(f32::NAN, 1.0)],
                1.0
            )
            .is_err()
        );
    }

    #[test]
    fn an_empty_or_inconsistent_document_is_refused() {
        let mut none = document(&["r"], Vec::new());
        none.pages.clear();
        assert!(none.check().is_err());
        assert!(document(&["r", "r"], Vec::new()).check().is_err());
        let mut zero = run("r");
        zero.size_pt = 0.0;
        assert!(document(&["r"], vec![zero]).check().is_err());
        assert!(FontId::try_new("").is_err());
    }
}
