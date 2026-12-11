use amboss_capabilities::media_library::PlatformId;
use serde::{Deserialize, Serialize};

use crate::{DomainModel, EventOutcome};

// What an app keeps of the gallery's photos: under the platform's id, how
// often each was shown and the copy it was shown from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, amboss_generator::Model)]
pub struct AlbumModel {
    #[persist]
    pub photos: std::collections::HashMap<PlatformId, Photo>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Photo {
    pub times_shown: i32,
    pub copy: Option<PlatformId>,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AlbumModelProcessingError {
    #[error("no photo {0}")]
    NoPhoto(String),
}

impl AlbumModel {
    pub fn take_photo(
        &mut self,
        id: PlatformId,
        photo: Photo,
    ) -> Result<EventOutcome, AlbumModelProcessingError> {
        self.photos.insert(id, photo);
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn times_shown(&self, photo: PlatformId) -> Result<i32, AlbumModelProcessingError> {
        self.photos
            .get(&photo)
            .map(|found| found.times_shown)
            .ok_or_else(|| AlbumModelProcessingError::NoPhoto(photo.into_inner()))
    }
}
