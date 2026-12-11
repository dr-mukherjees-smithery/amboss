//! The covers' store: a capability of the fixture's own, whose read a view
//! that borrows no model takes by its read view (`views::cover_image`).

use crate::domain::shelf_model::BookId;

/// Where the books' covers lie: whether one is held is answered at once
/// (inline), a cover's bytes are read from the store (a read; `&mut self`,
/// as a platform's handle needs), a cover is put by a job (a write) – which
/// no view reaches.
#[amboss::capability]
pub trait CoverStoreEffects {
    /// Whether the store holds a cover of `book`.
    #[amboss::effect(inline)]
    fn holds(&mut self, book: BookId) -> bool;
    /// The cover's bytes.
    #[amboss::effect(read)]
    fn cover(&mut self, book: BookId) -> Result<Vec<u8>, CoverStoreError>;
    /// Puts a cover.
    #[amboss::effect(write)]
    fn put(&mut self, book: BookId, bytes: Vec<u8>) -> Result<(), CoverStoreError>;
}

/// Why a cover was not read or put.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoverStoreError {
    #[error("the store holds no cover of the book")]
    NoCover,
}
