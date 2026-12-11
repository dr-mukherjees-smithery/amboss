use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{PdfDocument, PdfEffects, PdfError};

/// What the mock answers for every document.
pub const MOCK_PDF: &[u8] = b"%PDF-mock";

/// Records every document rendered; a test reads them back. `failing`
/// makes every render fail, for the tests of the on-failure path.
#[derive(Debug, Default)]
pub struct MockPdf {
    documents: Mutex<Vec<PdfDocument>>,
    failing: AtomicBool,
}

impl MockPdf {
    pub fn failing() -> Self {
        let mock = Self::default();
        mock.fail();
        mock
    }

    /// From now on every render fails.
    pub fn fail(&self) {
        self.failing.store(true, Ordering::SeqCst);
    }

    pub fn documents(&self) -> Vec<PdfDocument> {
        self.documents
            .lock()
            .map(|documents| documents.clone())
            .unwrap_or_default()
    }
}

impl PdfEffects for MockPdf {
    fn render(&self, document: PdfDocument) -> Result<Vec<u8>, PdfError> {
        document.check()?;
        if let Ok(mut documents) = self.documents.lock() {
            documents.push(document);
        }
        if self.failing.load(Ordering::SeqCst) {
            return Err(PdfError::Render("the mock fails as the test asked".into()));
        }
        Ok(MOCK_PDF.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PageSize, PdfPage};

    fn document() -> PdfDocument {
        PdfDocument {
            title: "t".into(),
            fonts: Vec::new(),
            pages: vec![PdfPage {
                size: PageSize::A4_PORTRAIT,
                texts: Vec::new(),
                lines: Vec::new(),
                fills: Vec::new(),
            }],
            bookmarks: Vec::new(),
        }
    }

    // Scenario: a test reads back what was rendered; the failing mock keeps
    // the document and fails.
    #[test]
    fn documents_are_recorded() {
        let mock = MockPdf::default();
        assert_eq!(mock.render(document()).unwrap(), MOCK_PDF);
        assert_eq!(mock.documents().len(), 1);
        let failing = MockPdf::failing();
        assert!(failing.render(document()).is_err());
        assert_eq!(failing.documents().len(), 1);
    }
}
