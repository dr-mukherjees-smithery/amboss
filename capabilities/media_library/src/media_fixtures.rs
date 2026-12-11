//! Test fixtures for the media-library capability.
//!
//! Pure data builders (no `MediaLibraryEffects` impl) — meant to feed
//! `MockMediaLibrary::preload_asset`. Kept next to the mock so "how to seed
//! photos into the test gallery" lives in one place.

use std::io::Cursor;

use crate::{MediaAsset, MediaImageType, MediaMimeType, PlatformId};
use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb};

/// Convenience constructor for a JPEG [`MediaAsset`] with a unique platform id
/// and a `mock://` URI scheme. The 100×100 dimensions are placeholders — the
/// import pipeline doesn't read them back from the asset, only from the
/// thumbnail bytes returned by `get_media_thumbnail`.
pub fn make_asset(platform_id: &str, modified_at_ms: i64, size_bytes: u64) -> MediaAsset {
    MediaAsset {
        platform_id: PlatformId::try_new(platform_id.to_string()).expect("platform id"),
        uri: format!("mock://{platform_id}"),
        file_name: format!("{platform_id}.jpg"),
        mime_type: MediaMimeType::Image(MediaImageType::Jpeg),
        // Test assets default to "capture == modified" for simplicity.
        // Override `taken_at_ms` directly on the returned asset when a
        // test needs them to diverge.
        taken_at_ms: Some(modified_at_ms),
        modified_at_ms,
        width: 100,
        height: 100,
        size_bytes,
        // Stills: no playback length.
        duration_ms: None,
    }
}

/// Encodes a 16×16 two-color checkerboard as a PNG. Different `(primary,
/// secondary)` pairs produce different bytes — and therefore different
/// `MediaContentHash`es — so each seeded photo is distinguishable.
///
/// The import pipeline runs `Thumbnail::from_bytes`, which decodes the image
/// and computes a perceptual hash, so seed bytes must be a valid PNG/JPEG.
pub fn patterned_png_bytes(primary: [u8; 3], secondary: [u8; 3]) -> Vec<u8> {
    let image = ImageBuffer::from_fn(16, 16, |x, y| {
        if (x + y) % 2 == 0 {
            Rgb(primary)
        } else {
            Rgb(secondary)
        }
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, ImageFormat::Png)
        .expect("test png encoding should succeed");
    cursor.into_inner()
}

/// Encodes a 16×16 vertically split image (left `primary`, right
/// `secondary`) as a PNG. Structurally unlike [patterned_png_bytes]'s
/// checkerboards — which all land on CLOSE perceptual hashes — so tests
/// that need phash-DISSIMILAR photos (e.g. multi-round review partitions)
/// can mix the two generators. Use colors with distinct luminance.
pub fn split_png_bytes(primary: [u8; 3], secondary: [u8; 3]) -> Vec<u8> {
    let image = ImageBuffer::from_fn(
        16,
        16,
        |x, _| if x < 8 { Rgb(primary) } else { Rgb(secondary) },
    );
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, ImageFormat::Png)
        .expect("test png encoding should succeed");
    cursor.into_inner()
}

/// A PNG of `side`×`side` noise — barely compressible, so it is large
/// (a 128-px one is ~50 KB: an original of several transfer blocks).
pub fn noisy_png_bytes(side: u32) -> Vec<u8> {
    let image = ImageBuffer::from_fn(side, side, |x, y| {
        let seed = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503);
        Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, ImageFormat::Png)
        .expect("test png encoding should succeed");
    cursor.into_inner()
}
