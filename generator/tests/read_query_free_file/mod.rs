use serde::{Deserialize, Serialize};

use crate::EventOutcome;
use crate::effect_gallery_file::read_gallery_effects::ReadGalleryEffects;

// A model whose query borrows nothing of it – no `self`, no model, no
// field – and reads a photo through the gallery's read view, `&mut`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct AlbumModel {
    #[persist]
    pub titles: std::collections::HashMap<i32, AlbumTitle>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AlbumTitle {
    pub title: String,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AlbumModelProcessingError {
    #[error("the photo is gone")]
    Gone,
}

impl AlbumModel {
    #[amboss_generator::internal]
    pub fn started(&mut self) -> Result<EventOutcome, AlbumModelProcessingError> {
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn photo_bytes(
        gallery: &mut impl ReadGalleryEffects,
        id: String,
    ) -> Result<Vec<u8>, AlbumModelProcessingError> {
        gallery
            .photo(id)
            .map_err(|_| AlbumModelProcessingError::Gone)
    }
}
