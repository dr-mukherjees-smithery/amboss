//! The writer: a [`PdfDocument`] to PDF 1.7 bytes with `pdf-writer`. Each
//! embedded font becomes a Type0 font over a CIDFontType2 (Identity-H:
//! the text is glyph ids), its file subsetted to the glyphs the runs use
//! and given a ToUnicode map so the text copies out as text. A run's
//! slant is the text matrix's skew, its stroke the fill-and-stroke
//! rendering mode. Coordinates come in from the top left and leave from
//! the bottom left.

use std::collections::{BTreeMap, BTreeSet};

use pdf_writer::types::{
    CidFontType, FontFlags, LineCapStyle, LineJoinStyle, PageMode, SystemInfo, TextRenderingMode,
    UnicodeCmap,
};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use subsetter::GlyphRemapper;

#[cfg(test)]
use crate::Bookmark;
use crate::{FontId, PathStep, PdfDocument, PdfEffects, PdfError, PdfPage, Typeface};

/// Writes the document; stateless.
#[derive(Debug, Default, Clone, Copy)]
pub struct PdfRenderer;

impl PdfEffects for PdfRenderer {
    fn render(&self, document: PdfDocument) -> Result<Vec<u8>, PdfError> {
        document.check()?;
        write(&document)
    }
}

/// Hands out indirect object ids, in order.
struct Ids(i32);

impl Ids {
    fn next(&mut self) -> Ref {
        self.0 += 1;
        Ref::new(self.0)
    }
}

/// One embedded font as the pages refer to it: its resource name, its
/// glyphs renumbered for the subset.
struct WrittenFont {
    resource: String,
    typeface: Typeface,
    remapper: GlyphRemapper,
}

impl WrittenFont {
    /// The subset's glyph ids of `text`, big-endian, as Identity-H shows them.
    fn encoded(&self, text: &str) -> Vec<u8> {
        self.typeface
            .glyph_ids(text)
            .into_iter()
            .flat_map(|glyph| self.remapper.get(glyph).unwrap_or(0).to_be_bytes())
            .collect()
    }
}

fn write(document: &PdfDocument) -> Result<Vec<u8>, PdfError> {
    let mut ids = Ids(0);
    let (catalog_id, pages_id, info_id) = (ids.next(), ids.next(), ids.next());
    let mut pdf = Pdf::new();
    let outline_id = (!document.bookmarks.is_empty()).then(|| ids.next());
    {
        let mut catalog = pdf.catalog(catalog_id);
        catalog.pages(pages_id);
        if let Some(outline_id) = outline_id {
            catalog
                .outlines(outline_id)
                .page_mode(PageMode::UseOutlines);
        }
    }
    pdf.document_info(info_id).title(TextStr(&document.title));

    let fonts = write_fonts(&mut pdf, &mut ids, document)?;

    let page_ids: Vec<Ref> = document.pages.iter().map(|_| ids.next()).collect();
    pdf.pages(pages_id)
        .kids(page_ids.iter().copied())
        .count(i32::try_from(page_ids.len()).unwrap_or(i32::MAX));
    for (page, page_id) in document.pages.iter().zip(&page_ids) {
        let content_id = ids.next();
        let content = page_content(page, &fonts)?;
        pdf.stream(content_id, &content);
        let mut written = pdf.page(*page_id);
        written
            .parent(pages_id)
            .media_box(Rect::new(0.0, 0.0, page.size.width_pt, page.size.height_pt))
            .contents(content_id);
        let mut resources = written.resources();
        let mut font_dict = resources.fonts();
        for (font, id) in fonts.values() {
            font_dict.pair(Name(font.resource.as_bytes()), *id);
        }
    }
    if let Some(outline_id) = outline_id {
        write_outline(&mut pdf, &mut ids, outline_id, document, &page_ids);
    }
    Ok(pdf.finish())
}

/// The bookmarks as a flat outline, each opening its page at the top.
fn write_outline(
    pdf: &mut Pdf,
    ids: &mut Ids,
    outline_id: Ref,
    document: &PdfDocument,
    page_ids: &[Ref],
) {
    let item_ids: Vec<Ref> = document.bookmarks.iter().map(|_| ids.next()).collect();
    let (Some(first), Some(last)) = (item_ids.first(), item_ids.last()) else {
        return;
    };
    pdf.outline(outline_id)
        .first(*first)
        .last(*last)
        .count(i32::try_from(item_ids.len()).unwrap_or(i32::MAX));
    for (index, (bookmark, item_id)) in document.bookmarks.iter().zip(&item_ids).enumerate() {
        let Some(page_id) = page_ids.get(bookmark.page) else {
            continue;
        };
        let mut item = pdf.outline_item(*item_id);
        item.title(TextStr(&bookmark.title)).parent(outline_id);
        if let Some(previous) = index.checked_sub(1).and_then(|i| item_ids.get(i)) {
            item.prev(*previous);
        }
        if let Some(next) = item_ids.get(index + 1) {
            item.next(*next);
        }
        item.dest().page(*page_id).fit();
    }
}

/// Every embedded font written, subsetted to the glyphs the document's
/// runs use, keyed by its id with the Type0 font's reference.
fn write_fonts(
    pdf: &mut Pdf,
    ids: &mut Ids,
    document: &PdfDocument,
) -> Result<BTreeMap<FontId, (WrittenFont, Ref)>, PdfError> {
    let mut fonts = BTreeMap::new();
    for (index, embedded) in document.fonts.iter().enumerate() {
        let typeface = Typeface::try_new(embedded.data.clone())?;
        let used: BTreeSet<char> = document
            .pages
            .iter()
            .flat_map(|page| &page.texts)
            .filter(|run| run.font == embedded.id)
            .flat_map(|run| run.text.chars())
            .collect();
        // .notdef first, then the glyphs used in order: the subset's glyph
        // ids are the positions in this list.
        let glyphs: Vec<u16> = std::iter::once(0)
            .chain(
                used.iter()
                    .flat_map(|ch| typeface.glyph_ids(&ch.to_string()))
                    .collect::<BTreeSet<u16>>(),
            )
            .collect::<BTreeSet<u16>>()
            .into_iter()
            .collect();
        let remapper = GlyphRemapper::new_from_glyphs(&glyphs);
        let subset = subsetter::subset(typeface.data(), 0, &remapper)
            .map_err(|error| PdfError::Font(format!("{}: {error}", embedded.id.as_str())))?;

        let (type0_id, cid_id, descriptor_id, file_id, cmap_id) =
            (ids.next(), ids.next(), ids.next(), ids.next(), ids.next());
        let base_font = typeface.post_script_name().to_string();
        let system_info = SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"Identity"),
            supplement: 0,
        };

        pdf.type0_font(type0_id)
            .base_font(Name(base_font.as_bytes()))
            .encoding_predefined(Name(b"Identity-H"))
            .descendant_font(cid_id)
            .to_unicode(cmap_id);

        let to_thousandth = |units: f32| units * 1000.0 / typeface.units_per_em();
        let mut cid = pdf.cid_font(cid_id);
        cid.subtype(CidFontType::Type2)
            .base_font(Name(base_font.as_bytes()))
            .system_info(system_info)
            .font_descriptor(descriptor_id)
            .default_width(to_thousandth(f32::from(typeface.advance_units(0))))
            .cid_to_gid_map_predefined(Name(b"Identity"));
        let widths: Vec<f32> = glyphs
            .iter()
            .map(|old| to_thousandth(f32::from(typeface.advance_units(*old))))
            .collect();
        cid.widths().consecutive(0, widths).finish();
        cid.finish();

        let [x_min, y_min, x_max, y_max] = typeface
            .bbox_units()
            .map(|units| to_thousandth(f32::from(units)));
        let flags = if typeface.italic_angle() != 0.0 {
            FontFlags::NON_SYMBOLIC | FontFlags::ITALIC
        } else {
            FontFlags::NON_SYMBOLIC
        };
        pdf.font_descriptor(descriptor_id)
            .name(Name(base_font.as_bytes()))
            .flags(flags)
            .bbox(Rect::new(x_min, y_min, x_max, y_max))
            .italic_angle(typeface.italic_angle())
            .ascent(to_thousandth(typeface.ascent_pt(typeface.units_per_em())))
            .descent(to_thousandth(typeface.descent_pt(typeface.units_per_em())))
            .cap_height(to_thousandth(
                typeface.cap_height_pt(typeface.units_per_em()),
            ))
            .stem_v(80.0)
            .font_file2(file_id);

        let length = i32::try_from(subset.len()).unwrap_or(i32::MAX);
        pdf.stream(file_id, &subset).pair(Name(b"Length1"), length);

        let mut cmap = UnicodeCmap::new(Name(b"Custom"), system_info);
        for ch in &used {
            if let Some(new) = typeface
                .glyph_ids(&ch.to_string())
                .first()
                .and_then(|old| remapper.get(*old))
            {
                cmap.pair(new, *ch);
            }
        }
        let cmap_bytes = cmap.finish();
        pdf.cmap(cmap_id, &cmap_bytes);

        fonts.insert(
            embedded.id.clone(),
            (
                WrittenFont {
                    resource: format!("F{index}"),
                    typeface,
                    remapper,
                },
                type0_id,
            ),
        );
    }
    Ok(fonts)
}

fn page_content(
    page: &PdfPage,
    fonts: &BTreeMap<FontId, (WrittenFont, Ref)>,
) -> Result<Vec<u8>, PdfError> {
    let height = page.size.height_pt;
    let mut content = Content::new();
    for line in &page.lines {
        let [red, green, blue, alpha] = line.rgba;
        // Alpha blends towards white: a graphics state per alpha would be
        // the exact way; rules and strokes are opaque or near it.
        let toward_white = |channel: f32| channel * alpha + (1.0 - alpha);
        content
            .save_state()
            .set_stroke_rgb(toward_white(red), toward_white(green), toward_white(blue))
            .set_line_width(line.width_pt)
            .set_line_cap(LineCapStyle::RoundCap)
            .set_line_join(LineJoinStyle::RoundJoin);
        let mut points = line.points.iter();
        if let Some((x, y)) = points.next() {
            content.move_to(*x, height - y);
            if line.points.len() == 1 {
                content.line_to(*x, height - y);
            }
        }
        for (x, y) in points {
            content.line_to(*x, height - y);
        }
        content.stroke().restore_state();
    }
    for fill in &page.fills {
        let [red, green, blue, alpha] = fill.rgba;
        let toward_white = |channel: f32| channel * alpha + (1.0 - alpha);
        content.save_state().set_fill_rgb(
            toward_white(red),
            toward_white(green),
            toward_white(blue),
        );
        for step in &fill.outline {
            match *step {
                PathStep::MoveTo(x, y) => content.move_to(x, height - y),
                PathStep::LineTo(x, y) => content.line_to(x, height - y),
                PathStep::CurveTo { first, second, to } => content.cubic_to(
                    first.0,
                    height - first.1,
                    second.0,
                    height - second.1,
                    to.0,
                    height - to.1,
                ),
                PathStep::Close => content.close_path(),
            };
        }
        content.fill_nonzero().restore_state();
    }
    for run in &page.texts {
        let (font, _) = fonts.get(&run.font).ok_or_else(|| {
            PdfError::InvalidDocument(format!("the font {} is not embedded", run.font.as_str()))
        })?;
        let (red, green, blue) = rgb(run.rgb);
        content
            .begin_text()
            .set_font(Name(font.resource.as_bytes()), run.size_pt)
            .set_fill_rgb(red, green, blue)
            .set_text_matrix([1.0, 0.0, run.slant, 1.0, run.x_pt, height - run.baseline_pt]);
        if run.stroke_pt > 0.0 {
            content
                .set_stroke_rgb(red, green, blue)
                .set_line_width(run.stroke_pt)
                .set_text_rendering_mode(TextRenderingMode::FillStroke);
        } else {
            content.set_text_rendering_mode(TextRenderingMode::Fill);
        }
        content.show(Str(&font.encoded(&run.text))).end_text();
    }
    Ok(content.finish().to_vec())
}

fn rgb(rgb: u32) -> (f32, f32, f32) {
    let channel = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
    (channel(16), channel(8), channel(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EmbeddedFont, Fill, PageSize, PathStep, Polyline, TextRun};

    fn fixture() -> Vec<u8> {
        include_bytes!("../fixtures/Fraunces-400.ttf").to_vec()
    }

    fn run(text: &str, baseline: f32) -> TextRun {
        TextRun {
            x_pt: 40.0,
            baseline_pt: baseline,
            font: FontId::try_new("regular").unwrap(),
            size_pt: 14.0,
            text: text.into(),
            rgb: 0x1a_3b_7c,
            slant: 0.0,
            stroke_pt: 0.0,
        }
    }

    fn count(haystack: &[u8], needle: &[u8]) -> usize {
        haystack
            .windows(needle.len())
            .filter(|w| *w == needle)
            .count()
    }

    // Scenario: two pages, a run each, a polyline and a filled area (a line,
    // a curve, closed; half transparent, so blended towards white) on the
    // first — the bytes
    // are a PDF holding two page objects and the font's file, smaller than
    // the whole font (subsetted to the glyphs used).
    #[test]
    fn a_document_renders_to_a_pdf() {
        let document = PdfDocument {
            title: "Trip to Rome".into(),
            fonts: vec![EmbeddedFont {
                id: FontId::try_new("regular").unwrap(),
                data: fixture(),
            }],
            pages: vec![
                PdfPage {
                    size: PageSize::A4_LANDSCAPE,
                    texts: vec![run("Grüezi", 60.0)],
                    lines: vec![Polyline {
                        points: vec![(40.0, 80.0), (400.0, 80.0)],
                        width_pt: 0.5,
                        rgba: [0.8, 0.8, 0.8, 1.0],
                    }],
                    fills: vec![Fill {
                        outline: vec![
                            PathStep::MoveTo(40.0, 100.0),
                            PathStep::LineTo(60.0, 100.0),
                            PathStep::CurveTo {
                                first: (70.0, 100.0),
                                second: (70.0, 120.0),
                                to: (60.0, 120.0),
                            },
                            PathStep::Close,
                        ],
                        rgba: [0.0, 0.0, 1.0, 0.5],
                    }],
                },
                PdfPage {
                    size: PageSize::A4_LANDSCAPE,
                    texts: vec![TextRun {
                        slant: 0.3,
                        stroke_pt: 0.4,
                        ..run("Rome", 60.0)
                    }],
                    lines: Vec::new(),
                    fills: Vec::new(),
                },
            ],
            bookmarks: vec![Bookmark {
                title: "Rome".into(),
                page: 1,
            }],
        };
        let bytes = PdfRenderer.render(document).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.7"));
        assert_eq!(count(&bytes, b"/Type /Page\n"), 2);
        // The outline: one item, opening the second page.
        assert_eq!(count(&bytes, b"/Type /Outlines"), 1);
        assert_eq!(count(&bytes, b"/PageMode /UseOutlines"), 1);
        assert_eq!(count(&bytes, b"/Title (Rome)"), 1);
        assert_eq!(count(&bytes, b"/FontFile2"), 1);
        assert_eq!(count(&bytes, b"/Encoding /Identity-H"), 1);
        assert!(
            bytes.len() < fixture().len(),
            "{} bytes, the font {}",
            bytes.len(),
            fixture().len()
        );
        assert!(count(&bytes, b"/BaseFont /Fraunces-Regular") >= 1);
    }

    // Scenario: a filled area – a line, a curve, closed – on a page 200 pt
    // high: its outline is written from the page's bottom (the writer
    // flips it), filled by the nonzero rule, its half-transparent blue
    // blended towards white.
    #[test]
    fn a_fill_is_written_as_its_outline() {
        let page = PdfPage {
            size: PageSize {
                width_pt: 100.0,
                height_pt: 200.0,
            },
            texts: Vec::new(),
            lines: Vec::new(),
            fills: vec![Fill {
                outline: vec![
                    PathStep::MoveTo(40.0, 100.0),
                    PathStep::LineTo(60.0, 100.0),
                    PathStep::CurveTo {
                        first: (70.0, 100.0),
                        second: (70.0, 120.0),
                        to: (60.0, 120.0),
                    },
                    PathStep::Close,
                ],
                rgba: [0.0, 0.0, 1.0, 0.5],
            }],
        };
        let content = String::from_utf8(page_content(&page, &BTreeMap::new()).unwrap()).unwrap();
        assert_eq!(
            content,
            "q\n0.5 0.5 1 rg\n40 100 m\n60 100 l\n70 100 70 80 60 80 c\nh\nf\nQ"
        );
    }

    // Scenario: a document that does not check is refused, nothing written.
    #[test]
    fn an_invalid_document_is_refused() {
        let document = PdfDocument {
            title: "x".into(),
            fonts: Vec::new(),
            pages: vec![PdfPage {
                size: PageSize::A4_PORTRAIT,
                texts: vec![run("a", 10.0)],
                lines: Vec::new(),
                fills: Vec::new(),
            }],
            bookmarks: Vec::new(),
        };
        assert!(matches!(
            PdfRenderer.render(document),
            Err(PdfError::InvalidDocument(_))
        ));
    }
}
