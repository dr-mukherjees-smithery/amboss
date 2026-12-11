//! The PDF capability: a document of sized pages holding positioned text
//! runs and polylines, written to PDF bytes with its TrueType fonts
//! embedded — what an app's core hands over when it prints. The contract
//! ([`PdfEffects`], [`PdfDocument`], [`PdfPage`], [`TextRun`],
//! [`Polyline`], [`Typeface`] — the font's glyphs and advances, so a
//! layout measures with the very font the writer embeds) and, with
//! feature `impl`, `PdfRenderer` (pure Rust, the fonts subsetted) and
//! `MockPdf` (records the documents, answers fixed bytes).

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        unsafe_code
    )
)]

mod contract;
mod typeface;
pub use contract::*;
pub use typeface::Typeface;

#[cfg(feature = "impl")]
mod mock;
#[cfg(feature = "impl")]
mod renderer;
#[cfg(feature = "impl")]
pub use mock::{MOCK_PDF, MockPdf};
#[cfg(feature = "impl")]
pub use renderer::PdfRenderer;
