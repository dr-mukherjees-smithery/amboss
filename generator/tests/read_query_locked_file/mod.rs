use serde::{Deserialize, Serialize};

use crate::EventOutcome;
use crate::effect_gallery_file::read_gallery_effects::ReadGalleryEffects;

// A model whose query borrows the model (`&self`) and takes the gallery by
// its read view: under the model's lock only quick capabilities can be
// called – refused.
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

    pub fn titled_photo(
        &self,
        gallery: &impl ReadGalleryEffects,
        id: String,
    ) -> Result<usize, AlbumModelProcessingError> {
        let _ = gallery;
        Ok(self.titles.len() + id.len())
    }
}
