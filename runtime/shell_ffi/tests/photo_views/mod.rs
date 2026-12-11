//! A view that borrows no model: a photo's bytes, read from the photos by
//! their read view under no model lock.

use crate::photo_effects::read_photo_effects::ReadPhotoEffects;

/// The photo of `size` bytes; none read: no bytes.
#[amboss_generator::view]
pub fn photo(photos: &mut impl ReadPhotoEffects, size: u32) -> Vec<u8> {
    photos.photo(size).unwrap_or_default()
}
