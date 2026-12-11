use std::collections::HashMap;

use amboss_capabilities::persistence::FileBytes;

use crate::{DomainModel, EventOutcome};

/// The files' fixture model: an album of photos by id, each one's
/// thumbnail kept in a file beside the store – the photo here, its
/// thumbnail asked for, or gone with its last thumbnail kept.
#[derive(
    Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model,
)]
pub struct AlbumModel {
    #[persist]
    pub photos: HashMap<u64, Photo>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Photo {
    Here(Kept),
    Gone { at_ms: i64, last: FileBytes },
    Asked,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Kept {
    pub name: String,
    pub thumbnail: FileBytes,
}

/// How a photo's thumbnail stands, as the tests read it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Thumbnail {
    Here(Vec<u8>),
    Loading,
    Absent,
    NoPhoto,
}

#[derive(thiserror::Error, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AlbumModelProcessingError {
    #[error("no photo {0}")]
    NoPhoto(u64),
}

#[amboss_generator::model]
impl AlbumModel {
    /// The photo `id` arrives with its thumbnail.
    pub fn receive(
        &mut self,
        id: u64,
        thumbnail: Vec<u8>,
    ) -> Result<EventOutcome, AlbumModelProcessingError> {
        self.photos.insert(
            id,
            Photo::Here(Kept {
                name: format!("photo {id}"),
                thumbnail: FileBytes::Loaded(thumbnail),
            }),
        );
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// The photo `id` is renamed: its thumbnail stays as it is.
    pub fn rename(
        &mut self,
        id: u64,
        name: String,
    ) -> Result<EventOutcome, AlbumModelProcessingError> {
        match self.photos.get_mut(&id) {
            Some(Photo::Here(kept)) => {
                kept.name = name;
                Ok(EventOutcome::no_further_follow_ups())
            }
            _ => Err(AlbumModelProcessingError::NoPhoto(id)),
        }
    }

    /// The photo `id` is gone; its last thumbnail is kept – moved, not
    /// copied.
    pub fn lose(&mut self, id: u64, at_ms: i64) -> Result<EventOutcome, AlbumModelProcessingError> {
        let Some(Photo::Here(kept)) = self.photos.remove(&id) else {
            return Err(AlbumModelProcessingError::NoPhoto(id));
        };
        self.photos.insert(
            id,
            Photo::Gone {
                at_ms,
                last: kept.thumbnail,
            },
        );
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// The photo `id` is forgotten, its thumbnail with it.
    pub fn forget(&mut self, id: u64) -> Result<EventOutcome, AlbumModelProcessingError> {
        self.photos.remove(&id);
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// A step that panics holding the album: the runtime reloads it.
    pub fn crash(&mut self) -> Result<EventOutcome, AlbumModelProcessingError> {
        panic!("the album's step panics");
    }

    /// The thumbnail of the photo `id`, as it stands.
    pub fn thumbnail(&self, id: u64) -> Result<Thumbnail, AlbumModelProcessingError> {
        let value = match self.photos.get(&id) {
            Some(Photo::Here(kept)) => &kept.thumbnail,
            Some(Photo::Gone { last, .. }) => last,
            Some(Photo::Asked) | None => return Ok(Thumbnail::NoPhoto),
        };
        Ok(match value {
            FileBytes::Loaded(bytes) => Thumbnail::Here(bytes.clone()),
            FileBytes::Loading(_) => Thumbnail::Loading,
            FileBytes::Absent => Thumbnail::Absent,
        })
    }

    /// The photos whose thumbnail is to be asked for: absent ones – a
    /// waiting one is not.
    pub fn missing(&self) -> Result<Vec<u64>, AlbumModelProcessingError> {
        let mut missing: Vec<u64> = self
            .photos
            .iter()
            .filter(|(_, photo)| match photo {
                Photo::Here(kept) => kept.thumbnail.is_absent(),
                Photo::Gone { last, .. } => last.is_absent(),
                Photo::Asked => false,
            })
            .map(|(id, _)| *id)
            .collect();
        missing.sort_unstable();
        Ok(missing)
    }
}
