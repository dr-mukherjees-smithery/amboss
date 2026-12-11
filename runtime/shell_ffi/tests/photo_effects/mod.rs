//! The fixture's photos: a capability whose read hands a photo's bytes –
//! `&mut self`, as a platform's handle needs – which a view that borrows no
//! model takes by its read view (`photo_views::photo`).

/// Where the photos lie.
#[amboss_generator::capability]
pub trait PhotoEffects {
    /// A photo of `size` bytes.
    #[amboss_generator::effect(read)]
    fn photo(&mut self, size: u32) -> Result<Vec<u8>, PhotoError>;
}

/// Why a photo was not read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PhotoError {
    #[error("no photo of that size")]
    NoPhoto,
}
