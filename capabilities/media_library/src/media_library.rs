//! The media-library contract on the device the app runs on: Photos on iOS
//! (`apple.rs`), MediaStore on Android (`android.rs`); elsewhere every call
//! is [`MediaLibraryError::NotSupported`]. The platforms answer in a small
//! binary wire, decoded here.

use amboss_device_info::AppId;
use bytes::{Buf, BufMut, TryGetError};

use crate::{
    DecodeCapabilities, DeleteOutcome, DeleteRefusal, DeleteRefusalKind, MediaAsset, MediaChanges,
    MediaFileInfo, MediaImageType, MediaLibraryEffects, MediaLibraryError,
    MediaLibraryPermissionState, MediaMimeType, MediaRendition, MediaResource, MediaVideoType,
    PlatformId, PlatformIdError, RenditionRequest, SavedMedia, TrashRestoreFailure,
    TrashRestoreFailureKind, TrashRestoreOutcome,
};

/// [`MediaLibraryEffects`] of the device the app runs on. Its stored data
/// is named after the app id ([`crate::stored_names`]).
pub struct MediaLibraryCapability {
    /// The UserDefaults keys of the incremental listing's anchor.
    #[cfg(target_os = "ios")]
    listing_keys: crate::apple::ListingKeys,
    /// The SharedPreferences file of the permission mark and the listing's
    /// anchor.
    #[cfg(target_os = "android")]
    preferences: String,
}

impl MediaLibraryCapability {
    #[cfg_attr(
        not(any(target_os = "ios", target_os = "android")),
        allow(unused_variables)
    )]
    /// The gallery of the device, its stored data named after `app_id`.
    pub fn new(app_id: AppId) -> Self {
        Self {
            #[cfg(target_os = "ios")]
            listing_keys: crate::apple::ListingKeys::new(app_id),
            #[cfg(target_os = "android")]
            preferences: crate::stored_names::preferences(app_id),
        }
    }

    /// What the platform calls that read or write stored data are given.
    #[cfg(target_os = "ios")]
    fn stored(&self) -> &platform::Stored {
        &self.listing_keys
    }

    #[cfg(target_os = "android")]
    fn stored(&self) -> &platform::Stored {
        &self.preferences
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn stored(&self) -> &platform::Stored {
        &()
    }
}

impl MediaLibraryEffects for MediaLibraryCapability {
    fn permission_status(&mut self) -> Result<MediaLibraryPermissionState, MediaLibraryError> {
        let code = platform::permission_status(self.stored())?;
        decode_permission_state(code)
    }

    fn request_permission(&mut self) -> Result<MediaLibraryPermissionState, MediaLibraryError> {
        let code = platform::request_permission(self.stored())?;
        decode_permission_state(code)
    }

    fn request_additional_access(&mut self) -> Result<(), MediaLibraryError> {
        platform::request_additional_access(self.stored())
    }

    fn open_settings(&mut self) -> Result<(), MediaLibraryError> {
        platform::open_settings()
    }

    fn list_media_since(
        &mut self,
        since_epoch_ms: i64,
    ) -> Result<Vec<MediaAsset>, MediaLibraryError> {
        let started = std::time::Instant::now();
        let bytes = platform::list_media_since(self.stored(), since_epoch_ms)?;
        let platform_elapsed = started.elapsed();
        let assets = decode_media_assets(bytes.as_slice());
        log::info!(
            "[startup] list_media_since: platform {platform_elapsed:?}, decode {:?}, assets {}",
            started.elapsed() - platform_elapsed,
            assets.as_ref().map_or(0, Vec::len)
        );
        assets
    }

    fn list_media_changes_since(
        &mut self,
        since_epoch_ms: i64,
        known: Vec<PlatformId>,
    ) -> Result<MediaChanges, MediaLibraryError> {
        let bytes = platform::list_media_changes_since(
            self.stored(),
            since_epoch_ms,
            encode_platform_id_list(&known).as_slice(),
        )?;
        decode_media_changes(bytes.as_slice(), &known)
    }

    fn get_media_data(&mut self, id: PlatformId) -> Result<Vec<u8>, MediaLibraryError> {
        platform::get_media_data(id.as_str())
    }

    fn download_original(&mut self, id: PlatformId) -> Result<Vec<u8>, MediaLibraryError> {
        platform::download_original(id.as_str())
    }

    fn decode_capabilities(&mut self) -> Result<DecodeCapabilities, MediaLibraryError> {
        platform::decode_capabilities().map(decode_capability_flags)
    }

    fn get_media_rendition(
        &mut self,
        id: PlatformId,
        request: RenditionRequest,
    ) -> Result<MediaRendition, MediaLibraryError> {
        let bytes =
            platform::get_media_rendition(id.as_str(), encode_capability_flags(request.receiver))?;
        decode_rendition(bytes.as_slice())
    }

    fn save_media_rendition(
        &mut self,
        file_name: String,
        rendition: MediaRendition,
        album: Option<String>,
    ) -> Result<SavedMedia, MediaLibraryError> {
        let payload = encode_rendition(&rendition);
        platform::save_media_rendition(
            self.stored(),
            file_name.as_str(),
            payload.as_slice(),
            album.as_deref(),
        )
        .map(decode_saved)
    }

    fn get_media_file_info(&mut self, id: PlatformId) -> Result<MediaFileInfo, MediaLibraryError> {
        let bytes = platform::get_media_file_info(id.as_str())?;
        decode_media_file_info(bytes.as_slice())
    }

    fn get_media_thumbnail(
        &mut self,
        id: PlatformId,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, MediaLibraryError> {
        platform::get_media_thumbnail(id.as_str(), width, height)
    }

    fn get_playable_uri(&mut self, id: PlatformId) -> Result<String, MediaLibraryError> {
        let bytes = platform::get_playable_uri(id.as_str())?;
        String::from_utf8(bytes)
            .map_err(|err| MediaLibraryError::DecodeFailed(err.to_string()))
            .and_then(|uri| {
                if uri.is_empty() {
                    Err(MediaLibraryError::NotSupported)
                } else {
                    Ok(uri)
                }
            })
    }

    fn delete_media(&mut self, ids: Vec<PlatformId>) -> Result<DeleteOutcome, MediaLibraryError> {
        let payload = encode_platform_id_list(&ids);
        let bytes = platform::delete_media(self.stored(), payload.as_slice())?;
        decode_delete_outcome(bytes.as_slice(), &ids)
    }

    fn save_media(
        &mut self,
        file_name: String,
        data: Vec<u8>,
        album: Option<String>,
    ) -> Result<SavedMedia, MediaLibraryError> {
        platform::save_media(
            self.stored(),
            file_name.as_str(),
            data.as_slice(),
            album.as_deref(),
        )
        .map(decode_saved)
    }

    fn has_os_trash(&mut self) -> Result<bool, MediaLibraryError> {
        platform::has_os_trash()
    }

    fn supports_in_app_trash_restore(&mut self) -> Result<bool, MediaLibraryError> {
        platform::supports_in_app_trash_restore()
    }

    fn restore_from_trash(
        &mut self,
        ids: Vec<PlatformId>,
    ) -> Result<TrashRestoreOutcome, MediaLibraryError> {
        let payload = encode_platform_id_list(&ids);
        let bytes = platform::restore_from_trash(payload.as_slice())?;
        decode_trash_restore_outcome(bytes.as_slice(), &ids)
    }
}

// Wire: same shape as the delete outcome — [restored ids][failures as
// (id, kind u8, detail)] — encoder is `restoreMedia` in MediaLibrary.kt
// (it reuses `encodeDeleteOutcome`).
fn decode_trash_restore_outcome(
    mut buf: &[u8],
    asked: &[PlatformId],
) -> Result<TrashRestoreOutcome, MediaLibraryError> {
    let restored = read_answered_ids(&mut buf, asked)?;
    let failed_count = buf.try_get_u32().map_err(truncated)? as usize;
    let mut failed = Vec::with_capacity(failed_count);
    for _ in 0..failed_count {
        let platform_id = answered_id(read_string(&mut buf)?, asked);
        let kind_byte = buf.try_get_u8().map_err(truncated)?;
        let detail = read_string(&mut buf)?;
        let kind = match kind_byte {
            0 => TrashRestoreFailureKind::Gone,
            1 => TrashRestoreFailureKind::Retryable,
            other => {
                return Err(MediaLibraryError::DecodeFailed(format!(
                    "Unknown trash restore failure kind: {other}"
                )));
            }
        };
        failed.extend(platform_id.map(|platform_id| TrashRestoreFailure {
            platform_id,
            kind,
            detail,
        }));
    }
    Ok(TrashRestoreOutcome { restored, failed })
}

/// The id an answer of the platform is about: one of those `asked` about
/// as it is – the app's database may hold one that [`PlatformId::try_new`]
/// refuses, and waits for its answer –, any other checked. An id no gallery
/// gives is told in the log and left out; the rest of the answer stands.
fn answered_id(answered: String, asked: &[PlatformId]) -> Option<PlatformId> {
    let named = asked.iter().find(|id| id.as_str() == answered).cloned();
    named.or_else(|| {
        PlatformId::try_new(answered)
            .inspect_err(|refused| {
                log::error!("[media library] an id is left out of an answer: {refused}");
            })
            .ok()
    })
}

/// `[count u32][id strings]`, of those `asked` about ([`answered_id`]).
fn read_answered_ids(
    buf: &mut &[u8],
    asked: &[PlatformId],
) -> Result<Vec<PlatformId>, MediaLibraryError> {
    let count = buf.try_get_u32().map_err(truncated)? as usize;
    let ids = (0..count)
        .map(|_| read_string(buf))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ids
        .into_iter()
        .filter_map(|id| answered_id(id, asked))
        .collect())
}

fn decode_delete_outcome(
    mut buf: &[u8],
    asked: &[PlatformId],
) -> Result<DeleteOutcome, MediaLibraryError> {
    let deleted = read_answered_ids(&mut buf, asked)?;
    let refused_count = buf.try_get_u32().map_err(truncated)? as usize;
    let mut refused = Vec::with_capacity(refused_count);
    for _ in 0..refused_count {
        let platform_id = answered_id(read_string(&mut buf)?, asked);
        let kind_byte = buf.try_get_u8().map_err(truncated)?;
        let detail = read_string(&mut buf)?;
        let kind = match kind_byte {
            0 => DeleteRefusalKind::ReadOnly,
            1 => DeleteRefusalKind::Retryable,
            other => {
                return Err(MediaLibraryError::DecodeFailed(format!(
                    "Unknown delete refusal kind: {other}"
                )));
            }
        };
        refused.extend(platform_id.map(|platform_id| DeleteRefusal {
            platform_id,
            kind,
            detail,
        }));
    }
    Ok(DeleteOutcome { deleted, refused })
}

fn encode_platform_id_list(values: &[PlatformId]) -> Vec<u8> {
    let mut out = Vec::new();
    out.put_u32(values.len() as u32);
    for value in values {
        let bytes = value.as_str().as_bytes();
        out.put_u32(bytes.len() as u32);
        out.put_slice(bytes);
    }
    out
}

const DECODES_HEIC: u8 = 0b001;
const DECODES_HEVC: u8 = 0b010;
const DECODES_LIVE_PHOTO: u8 = 0b100;

// Wire to the native side: one byte, bit 0 HEIC, bit 1 HEVC, bit 2 Live
// Photo — `decodeCapabilities` / the rendition request in
// MediaLibrary.kt / MediaLibrary.swift.
fn encode_capability_flags(capabilities: DecodeCapabilities) -> u8 {
    [
        (capabilities.heic, DECODES_HEIC),
        (capabilities.hevc, DECODES_HEVC),
        (capabilities.live_photo, DECODES_LIVE_PHOTO),
    ]
    .into_iter()
    .filter(|(set, _)| *set)
    .fold(0, |flags, (_, bit)| flags | bit)
}

fn decode_capability_flags(flags: u8) -> DecodeCapabilities {
    DecodeCapabilities {
        heic: flags & DECODES_HEIC != 0,
        hevc: flags & DECODES_HEVC != 0,
        live_photo: flags & DECODES_LIVE_PHOTO != 0,
    }
}

// Wire: [has_paired_video u8] then the primary resource and, when set,
// the paired video, each [mime_kind u8][mime_subtype u8][len u32][bytes]
// — the same mime codes as the asset records.
fn encode_rendition(rendition: &MediaRendition) -> Vec<u8> {
    let resources: Vec<&MediaResource> = std::iter::once(&rendition.primary)
        .chain(rendition.paired_video.as_ref())
        .collect();
    let mut out = Vec::with_capacity(
        1 + resources
            .iter()
            .map(|resource| 6 + resource.bytes.len())
            .sum::<usize>(),
    );
    out.put_u8(u8::from(rendition.paired_video.is_some()));
    for resource in resources {
        let (kind, subtype) = encode_mime_type(resource.mime_type);
        out.put_u8(kind);
        out.put_u8(subtype);
        out.put_u32(resource.bytes.len() as u32);
        out.put_slice(&resource.bytes);
    }
    out
}

fn decode_rendition(mut buf: &[u8]) -> Result<MediaRendition, MediaLibraryError> {
    let has_paired_video = buf.try_get_u8().map_err(truncated)? != 0;
    let primary = decode_resource(&mut buf)?;
    let paired_video = has_paired_video
        .then(|| decode_resource(&mut buf))
        .transpose()?;
    Ok(MediaRendition {
        primary,
        paired_video,
    })
}

fn decode_resource(buf: &mut &[u8]) -> Result<MediaResource, MediaLibraryError> {
    let kind = buf.try_get_u8().map_err(truncated)?;
    let subtype = buf.try_get_u8().map_err(truncated)?;
    let len = buf.try_get_u32().map_err(truncated)? as usize;
    let mut bytes = vec![0u8; len];
    buf.try_copy_to_slice(&mut bytes).map_err(truncated)?;
    Ok(MediaResource {
        mime_type: decode_mime_type(kind, subtype),
        bytes,
    })
}

fn encode_mime_type(mime_type: MediaMimeType) -> (u8, u8) {
    match mime_type {
        MediaMimeType::Image(image) => (
            1,
            match image {
                MediaImageType::Jpeg => 1,
                MediaImageType::Png => 2,
                MediaImageType::Heic => 3,
                MediaImageType::Heif => 4,
                MediaImageType::Gif => 5,
                MediaImageType::Webp => 6,
                MediaImageType::Bmp => 7,
                MediaImageType::Tiff => 8,
                MediaImageType::Unknown => 0,
            },
        ),
        MediaMimeType::Video(video) => (
            2,
            match video {
                MediaVideoType::Mp4 => 1,
                MediaVideoType::Quicktime => 2,
                MediaVideoType::Mkv => 3,
                MediaVideoType::Webm => 4,
                MediaVideoType::Avi => 5,
                MediaVideoType::M4v => 6,
                MediaVideoType::Unknown => 0,
            },
        ),
        MediaMimeType::Unknown => (0, 0),
    }
}

fn decode_media_assets(mut buf: &[u8]) -> Result<Vec<MediaAsset>, MediaLibraryError> {
    read_media_assets(&mut buf)
}

/// The assets listed. One whose id no gallery gives is told in the log and
/// left out; it does not cost the others.
fn read_media_assets(buf: &mut &[u8]) -> Result<Vec<MediaAsset>, MediaLibraryError> {
    let records = read_asset_records(buf)?;
    Ok(records
        .into_iter()
        .filter_map(|record| {
            record
                .inspect_err(|refused| {
                    log::error!("[media library] an asset is left out of the listing: {refused}");
                })
                .ok()
        })
        .collect())
}

/// What the platform answered of a save that happened: its bytes, or why
/// they did not reach this side.
pub(crate) type SavedAnswer = Result<Vec<u8>, String>;

/// What a save that happened left: the asset its answer holds, or
/// [`SavedMedia::Unread`] with why there is none – never a failure, which
/// would have the save made again.
///
/// Wire: the assets as a listing's, one; or `[0 u32][id string][reason
/// string]`, the id empty where the system gave none – `encodeUnread` in
/// SavedAnswer.swift and SavedAnswer.kt.
fn decode_saved(answer: SavedAnswer) -> SavedMedia {
    let unread = |platform_id, reason| {
        log::warn!("[media library] saved, but not read back: {reason}");
        SavedMedia::Unread {
            platform_id,
            reason,
        }
    };
    let bytes = match answer {
        Ok(bytes) => bytes,
        Err(reason) => return unread(None, reason),
    };
    let mut record = bytes.as_slice();
    let count = match record.try_get_u32().map_err(truncated) {
        Ok(count) => count,
        Err(error) => return unread(None, error.to_string()),
    };
    let mut rest = record;
    let named = read_string(&mut rest).map(PlatformId::try_new);
    let platform_id = named.as_ref().ok().and_then(|id| id.as_ref().ok()).cloned();
    if count == 0 {
        let reason = read_string(&mut rest).unwrap_or_else(|error| error.to_string());
        return unread(platform_id, reason);
    }
    match decode_media_asset(&mut record) {
        Ok(Ok(asset)) => SavedMedia::Asset(asset),
        Ok(Err(refused)) => unread(None, refused.to_string()),
        Err(error) => unread(platform_id, error.to_string()),
    }
}

/// The records of assets, each with what its id was refused for.
fn read_asset_records(
    buf: &mut &[u8],
) -> Result<Vec<Result<MediaAsset, PlatformIdError>>, MediaLibraryError> {
    let count = buf.try_get_u32().map_err(truncated)? as usize;
    (0..count).map(|_| decode_media_asset(buf)).collect()
}

// Wire: the assets as `list_media_since`'s, then [count u32][id strings]
// of the named ids the gallery no longer holds – `encodeChanges` in
// MediaLibrary.swift / MediaLibrary.kt.
fn decode_media_changes(
    mut buf: &[u8],
    known: &[PlatformId],
) -> Result<MediaChanges, MediaLibraryError> {
    let assets = read_media_assets(&mut buf)?;
    let gone = read_answered_ids(&mut buf, known)?;
    Ok(MediaChanges { assets, gone })
}

// Wire: [file_name string][mime_kind u8][mime_subtype u8] — encoder is
// `amboss_media_library_get_file_info` in MediaLibrary.swift.
fn decode_media_file_info(mut buf: &[u8]) -> Result<MediaFileInfo, MediaLibraryError> {
    let file_name = read_string(&mut buf)?;
    let mime_kind = buf.try_get_u8().map_err(truncated)?;
    let mime_subtype = buf.try_get_u8().map_err(truncated)?;
    let mime_type = refine_mime_type(
        decode_mime_type(mime_kind, mime_subtype),
        file_name.as_str(),
    );
    Ok(MediaFileInfo {
        file_name,
        mime_type,
    })
}

/// The next record, read whole whatever its id: the one after it begins
/// where it ends.
fn decode_media_asset(
    buf: &mut &[u8],
) -> Result<Result<MediaAsset, PlatformIdError>, MediaLibraryError> {
    let platform_id = read_string(buf)?;
    let uri = read_string(buf)?;
    let file_name = read_string(buf)?;
    let mime_kind = buf.try_get_u8().map_err(truncated)?;
    let mime_subtype = buf.try_get_u8().map_err(truncated)?;
    let mime_type = refine_mime_type(
        decode_mime_type(mime_kind, mime_subtype),
        file_name.as_str(),
    );
    // Wire order: taken_at presence + i64, modified_at i64. Presence byte
    // is 0 (absent) or 1 (present); the value follows in both cases —
    // native side writes 0 for the absent case so the buffer stays
    // fixed-width.
    let taken_present = buf.try_get_u8().map_err(truncated)?;
    let taken_at_value = buf.try_get_i64().map_err(truncated)?;
    let taken_at_ms = if taken_present == 0 {
        None
    } else {
        Some(taken_at_value)
    };
    let modified_at_ms = buf.try_get_i64().map_err(truncated)?;
    let width = buf.try_get_u32().map_err(truncated)?;
    let height = buf.try_get_u32().map_err(truncated)?;
    let size_bytes = buf.try_get_u64().map_err(truncated)?;
    // Same presence + always-written-i64 shape as `taken_at_ms` above, so
    // the record stays fixed-width. Appended last, after `size_bytes`.
    let duration_present = buf.try_get_u8().map_err(truncated)?;
    let duration_value = buf.try_get_i64().map_err(truncated)?;
    let duration_ms = if duration_present == 0 {
        None
    } else {
        Some(duration_value)
    };
    Ok(
        PlatformId::try_new(platform_id).map(|platform_id| MediaAsset {
            platform_id,
            uri,
            file_name,
            mime_type,
            taken_at_ms,
            modified_at_ms,
            width,
            height,
            size_bytes,
            duration_ms,
        }),
    )
}

fn read_string(buf: &mut &[u8]) -> Result<String, MediaLibraryError> {
    let len = buf.try_get_u32().map_err(truncated)? as usize;
    let mut raw = vec![0u8; len];
    buf.try_copy_to_slice(&mut raw).map_err(truncated)?;
    String::from_utf8(raw).map_err(|err| MediaLibraryError::DecodeFailed(err.to_string()))
}

fn truncated(_: TryGetError) -> MediaLibraryError {
    MediaLibraryError::DecodeFailed("Media list truncated".to_string())
}

fn decode_mime_type(kind: u8, subtype: u8) -> MediaMimeType {
    match kind {
        1 => MediaMimeType::Image(decode_image_type(subtype)),
        2 => MediaMimeType::Video(decode_video_type(subtype)),
        _ => MediaMimeType::Unknown,
    }
}

fn decode_image_type(code: u8) -> MediaImageType {
    match code {
        1 => MediaImageType::Jpeg,
        2 => MediaImageType::Png,
        3 => MediaImageType::Heic,
        4 => MediaImageType::Heif,
        5 => MediaImageType::Gif,
        6 => MediaImageType::Webp,
        7 => MediaImageType::Bmp,
        8 => MediaImageType::Tiff,
        _ => MediaImageType::Unknown,
    }
}

fn decode_video_type(code: u8) -> MediaVideoType {
    match code {
        1 => MediaVideoType::Mp4,
        2 => MediaVideoType::Quicktime,
        3 => MediaVideoType::Mkv,
        4 => MediaVideoType::Webm,
        5 => MediaVideoType::Avi,
        6 => MediaVideoType::M4v,
        _ => MediaVideoType::Unknown,
    }
}

fn refine_mime_type(mime_type: MediaMimeType, file_name: &str) -> MediaMimeType {
    let needs_hint = matches!(
        mime_type,
        MediaMimeType::Unknown
            | MediaMimeType::Image(MediaImageType::Unknown)
            | MediaMimeType::Video(MediaVideoType::Unknown)
    );
    if !needs_hint {
        return mime_type;
    }
    infer_mime_from_extension(file_name).unwrap_or(mime_type)
}

fn infer_mime_from_extension(file_name: &str) -> Option<MediaMimeType> {
    let ext = file_name
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext.is_empty() {
        return None;
    }
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => MediaMimeType::Image(MediaImageType::Jpeg),
        "png" => MediaMimeType::Image(MediaImageType::Png),
        "heic" => MediaMimeType::Image(MediaImageType::Heic),
        "heif" => MediaMimeType::Image(MediaImageType::Heif),
        "gif" => MediaMimeType::Image(MediaImageType::Gif),
        "webp" => MediaMimeType::Image(MediaImageType::Webp),
        "bmp" => MediaMimeType::Image(MediaImageType::Bmp),
        "tif" | "tiff" => MediaMimeType::Image(MediaImageType::Tiff),
        "mp4" => MediaMimeType::Video(MediaVideoType::Mp4),
        "mov" => MediaMimeType::Video(MediaVideoType::Quicktime),
        "m4v" => MediaMimeType::Video(MediaVideoType::M4v),
        "mkv" => MediaMimeType::Video(MediaVideoType::Mkv),
        "webm" => MediaMimeType::Video(MediaVideoType::Webm),
        "avi" => MediaMimeType::Video(MediaVideoType::Avi),
        _ => return None,
    };
    Some(mime)
}

fn decode_permission_state(code: u8) -> Result<MediaLibraryPermissionState, MediaLibraryError> {
    match code {
        0 => Ok(MediaLibraryPermissionState::Authorized),
        1 => Ok(MediaLibraryPermissionState::Limited),
        2 => Ok(MediaLibraryPermissionState::Denied),
        3 => Ok(MediaLibraryPermissionState::NotDetermined),
        4 => Ok(MediaLibraryPermissionState::Restricted),
        _ => Err(MediaLibraryError::DecodeFailed(format!(
            "Unknown permission state code: {code}"
        ))),
    }
}

#[cfg(target_os = "android")]
mod platform {
    use super::{MediaLibraryError, SavedAnswer};
    use crate::android;

    /// The SharedPreferences file's name.
    pub type Stored = str;

    pub fn permission_status(preferences: &Stored) -> Result<u8, MediaLibraryError> {
        android::permission_status(preferences)
    }

    pub fn request_permission(preferences: &Stored) -> Result<u8, MediaLibraryError> {
        android::request_permission(preferences)
    }

    pub fn request_additional_access(preferences: &Stored) -> Result<(), MediaLibraryError> {
        android::request_additional_access(preferences)
    }

    pub fn open_settings() -> Result<(), MediaLibraryError> {
        android::open_settings()
    }

    pub fn list_media_since(
        preferences: &Stored,
        since_epoch_ms: i64,
    ) -> Result<Vec<u8>, MediaLibraryError> {
        android::list_media_since(preferences, since_epoch_ms)
    }

    pub fn list_media_changes_since(
        preferences: &Stored,
        since_epoch_ms: i64,
        known: &[u8],
    ) -> Result<Vec<u8>, MediaLibraryError> {
        android::list_media_changes_since(preferences, since_epoch_ms, known)
    }

    pub fn get_media_data(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        android::get_media_data(id)
    }

    pub fn download_original(_id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn decode_capabilities() -> Result<u8, MediaLibraryError> {
        android::decode_capabilities()
    }

    pub fn get_media_rendition(id: &str, receiver: u8) -> Result<Vec<u8>, MediaLibraryError> {
        android::get_media_rendition(id, receiver)
    }

    pub fn save_media_rendition(
        preferences: &Stored,
        file_name: &str,
        payload: &[u8],
        album: Option<&str>,
    ) -> Result<SavedAnswer, MediaLibraryError> {
        android::save_media_rendition(preferences, file_name, payload, album)
    }

    // Android's MediaStore listing already carries DISPLAY_NAME + MIME_TYPE,
    // so the two-phase lookup is never needed here.
    pub fn get_media_file_info(_id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::ApiCall(
            "get_media_file_info is not needed on Android (list carries name+mime)".to_string(),
        ))
    }

    pub fn get_media_thumbnail(
        id: &str,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, MediaLibraryError> {
        android::get_media_thumbnail(id, width, height)
    }

    pub fn get_playable_uri(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        android::get_playable_uri(id)
    }

    pub fn delete_media(
        preferences: &Stored,
        payload: &[u8],
    ) -> Result<Vec<u8>, MediaLibraryError> {
        android::delete_media(preferences, payload)
    }

    pub fn save_media(
        preferences: &Stored,
        file_name: &str,
        data: &[u8],
        album: Option<&str>,
    ) -> Result<SavedAnswer, MediaLibraryError> {
        android::save_media(preferences, file_name, data, album)
    }

    pub fn has_os_trash() -> Result<bool, MediaLibraryError> {
        android::has_os_trash()
    }

    pub fn supports_in_app_trash_restore() -> Result<bool, MediaLibraryError> {
        android::supports_in_app_trash_restore()
    }

    pub fn restore_from_trash(payload: &[u8]) -> Result<Vec<u8>, MediaLibraryError> {
        android::restore_media(payload)
    }
}

#[cfg(target_os = "ios")]
mod platform {
    use super::{MediaLibraryError, SavedAnswer};
    use crate::apple;

    /// The UserDefaults keys of the listing's anchor.
    pub type Stored = apple::ListingKeys;

    pub fn permission_status(_keys: &Stored) -> Result<u8, MediaLibraryError> {
        apple::permission_status()
    }

    pub fn request_permission(_keys: &Stored) -> Result<u8, MediaLibraryError> {
        apple::request_permission()
    }

    pub fn request_additional_access(_keys: &Stored) -> Result<(), MediaLibraryError> {
        apple::request_additional_access()
    }

    pub fn open_settings() -> Result<(), MediaLibraryError> {
        apple::open_settings()
    }

    pub fn list_media_since(
        keys: &Stored,
        since_epoch_ms: i64,
    ) -> Result<Vec<u8>, MediaLibraryError> {
        apple::list_media_since(keys, since_epoch_ms)
    }

    pub fn list_media_changes_since(
        keys: &Stored,
        since_epoch_ms: i64,
        known: &[u8],
    ) -> Result<Vec<u8>, MediaLibraryError> {
        apple::list_media_changes_since(keys, since_epoch_ms, known)
    }

    pub fn get_media_data(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        apple::get_media_data(id)
    }

    pub fn download_original(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        apple::download_original(id)
    }

    pub fn decode_capabilities() -> Result<u8, MediaLibraryError> {
        apple::decode_capabilities()
    }

    pub fn get_media_rendition(id: &str, receiver: u8) -> Result<Vec<u8>, MediaLibraryError> {
        apple::get_media_rendition(id, receiver)
    }

    pub fn save_media_rendition(
        _keys: &Stored,
        file_name: &str,
        payload: &[u8],
        album: Option<&str>,
    ) -> Result<SavedAnswer, MediaLibraryError> {
        apple::save_media_rendition(file_name, payload, album)
    }

    pub fn get_media_file_info(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        apple::get_media_file_info(id)
    }

    pub fn get_media_thumbnail(
        id: &str,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, MediaLibraryError> {
        apple::get_media_thumbnail(id, width, height)
    }

    pub fn get_playable_uri(id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        apple::get_playable_uri(id)
    }

    pub fn delete_media(_keys: &Stored, payload: &[u8]) -> Result<Vec<u8>, MediaLibraryError> {
        apple::delete_media(payload)
    }

    pub fn save_media(
        _keys: &Stored,
        file_name: &str,
        data: &[u8],
        album: Option<&str>,
    ) -> Result<SavedAnswer, MediaLibraryError> {
        apple::save_media(file_name, data, album)
    }

    // Photos always moves deletions to "Recently deleted" — no native call
    // needed.
    pub fn has_os_trash() -> Result<bool, MediaLibraryError> {
        Ok(true)
    }

    // PhotoKit has no restore API, and since iOS 16 Recently-deleted assets
    // are invisible to third-party fetches entirely — manual restore in
    // Photos plus the next-scan re-import is the only route.
    pub fn supports_in_app_trash_restore() -> Result<bool, MediaLibraryError> {
        Ok(false)
    }

    pub fn restore_from_trash(_payload: &[u8]) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod platform {
    use super::{MediaLibraryError, SavedAnswer};

    /// Nothing is stored here.
    pub type Stored = ();

    pub fn permission_status(_: &Stored) -> Result<u8, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn request_permission(_: &Stored) -> Result<u8, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn request_additional_access(_: &Stored) -> Result<(), MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn open_settings() -> Result<(), MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn list_media_since(
        _: &Stored,
        _since_epoch_ms: i64,
    ) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn list_media_changes_since(
        _: &Stored,
        _since_epoch_ms: i64,
        _known: &[u8],
    ) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn get_media_data(_id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn download_original(_id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn decode_capabilities() -> Result<u8, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn get_media_rendition(_id: &str, _receiver: u8) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn save_media_rendition(
        _: &Stored,
        _file_name: &str,
        _payload: &[u8],
        _album: Option<&str>,
    ) -> Result<SavedAnswer, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn get_media_file_info(_id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn get_media_thumbnail(
        _id: &str,
        _width: u32,
        _height: u32,
    ) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn get_playable_uri(_id: &str) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn delete_media(_: &Stored, _payload: &[u8]) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn save_media(
        _: &Stored,
        _file_name: &str,
        _data: &[u8],
        _album: Option<&str>,
    ) -> Result<SavedAnswer, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn has_os_trash() -> Result<bool, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    pub fn supports_in_app_trash_restore() -> Result<bool, MediaLibraryError> {
        Ok(false)
    }

    pub fn restore_from_trash(_payload: &[u8]) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a Live Photo crosses the FFI — the still and its paired
    // video, each typed — and comes back intact; capability bits survive
    // their byte.
    #[test]
    fn a_rendition_round_trips_the_native_wire() {
        let rendition = MediaRendition {
            primary: MediaResource {
                mime_type: MediaMimeType::Image(MediaImageType::Heic),
                bytes: vec![1, 2, 3],
            },
            paired_video: Some(MediaResource {
                mime_type: MediaMimeType::Video(MediaVideoType::Quicktime),
                bytes: vec![4, 5],
            }),
        };
        assert_eq!(
            decode_rendition(&encode_rendition(&rendition)).unwrap(),
            rendition
        );
        let old_android = DecodeCapabilities {
            heic: false,
            hevc: true,
            live_photo: false,
        };
        assert_eq!(
            decode_capability_flags(encode_capability_flags(old_android)),
            old_android
        );
    }

    /// Appends one asset record in the wire order `decode_media_asset`
    /// expects — the Kotlin `encodeAssets` / Swift `encodeAssets` shape.
    fn push_asset(
        out: &mut Vec<u8>,
        platform_id: &str,
        file_name: &str,
        mime_kind: u8,
        mime_subtype: u8,
        duration_ms: Option<i64>,
    ) {
        let mut push_str = |value: &str| {
            out.put_u32(value.len() as u32);
            out.put_slice(value.as_bytes());
        };
        push_str(platform_id);
        push_str("content://media/external/file/1");
        push_str(file_name);
        out.put_u8(mime_kind);
        out.put_u8(mime_subtype);
        out.put_u8(1);
        out.put_i64(1_700_000_000_000);
        out.put_i64(1_700_000_001_000);
        out.put_u32(1920);
        out.put_u32(1080);
        out.put_u64(4096);
        match duration_ms {
            Some(value) => {
                out.put_u8(1);
                out.put_i64(value);
            }
            None => {
                out.put_u8(0);
                out.put_i64(0);
            }
        }
    }

    // A video carries its duration, a still carries none — and BOTH ride
    // the same buffer. Decoding the second record correctly is what proves
    // the first one consumed exactly its own bytes: a native encoder that
    // forgets to append the duration field (or writes it as a bare i64
    // without the presence byte) desynchronises the stream and this second
    // asset comes back garbled or truncated, not merely duration-less.
    #[test]
    fn decodes_duration_present_and_absent_without_desyncing_the_stream() {
        let mut buf = Vec::new();
        buf.put_u32(2);
        push_asset(&mut buf, "video-1", "clip.mp4", 2, 1, Some(42_000));
        push_asset(&mut buf, "photo-1", "shot.jpg", 1, 1, None);

        let assets = decode_media_assets(buf.as_slice()).expect("decode two assets");

        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0].platform_id.as_str(), "video-1");
        assert_eq!(
            assets[0].mime_type,
            MediaMimeType::Video(MediaVideoType::Mp4)
        );
        assert_eq!(assets[0].duration_ms, Some(42_000));
        assert_eq!(assets[1].platform_id.as_str(), "photo-1");
        assert_eq!(
            assets[1].mime_type,
            MediaMimeType::Image(MediaImageType::Jpeg)
        );
        assert_eq!(assets[1].duration_ms, None);
    }

    // Scenario: a listing finds one new photo, and of the three ids the app
    // named two are gone – deleted outside the app. Both halves cross the
    // FFI in one answer: the asset, then the gone ids in the order named;
    // an answer cut before its gone ids is a decode error, not "none gone".
    #[test]
    fn a_listing_answers_its_assets_and_the_named_ids_gone() {
        let mut buf = Vec::new();
        buf.put_u32(1);
        push_asset(&mut buf, "photo-9", "new.jpg", 1, 1, None);
        let assets_only = buf.len();
        buf.put_u32(2);
        for id in ["photo-1", "photo-3"] {
            buf.put_u32(id.len() as u32);
            buf.put_slice(id.as_bytes());
        }

        let known = ["photo-1", "photo-2", "photo-3"].map(id);
        let changes = decode_media_changes(buf.as_slice(), &known).expect("decode the changes");

        assert_eq!(changes.assets.len(), 1);
        assert_eq!(changes.assets[0].platform_id.as_str(), "photo-9");
        assert_eq!(
            changes
                .gone
                .iter()
                .map(PlatformId::as_str)
                .collect::<Vec<_>>(),
            ["photo-1", "photo-3"]
        );
        assert!(matches!(
            decode_media_changes(&buf[..assets_only], &known),
            Err(MediaLibraryError::DecodeFailed(_))
        ));
    }

    // A record cut short at the duration field must surface as a decode
    // error rather than silently yielding an asset with no duration —
    // otherwise a stale native encoder would look like a library full of
    // durationless videos.
    #[test]
    fn a_record_truncated_before_the_duration_fails_to_decode() {
        let mut buf = Vec::new();
        buf.put_u32(1);
        push_asset(&mut buf, "video-1", "clip.mp4", 2, 1, Some(42_000));
        buf.truncate(buf.len() - 9);

        assert!(matches!(
            decode_media_assets(buf.as_slice()),
            Err(MediaLibraryError::DecodeFailed(_))
        ));
    }

    /// An id as the app holds it, whatever it is: what the database loads.
    fn id(text: &str) -> PlatformId {
        PlatformId {
            id: text.to_string(),
        }
    }

    fn push_text(out: &mut Vec<u8>, text: &str) {
        out.put_u32(text.len() as u32);
        out.put_slice(text.as_bytes());
    }

    // Scenario: one asset of a listing has an id no gallery gives – empty,
    // or with a control character. It is left out (told in the log); the
    // assets before and after it are listed.
    #[test]
    fn an_asset_whose_id_is_refused_does_not_cost_the_listing() {
        let mut buf = Vec::new();
        buf.put_u32(4);
        for listed in ["photo-1", "", "photo\0", "photo-3"] {
            push_asset(&mut buf, listed, "shot.jpg", 1, 1, None);
        }
        let ids = |assets: Vec<MediaAsset>| {
            assets
                .into_iter()
                .map(|asset| asset.platform_id.into_inner())
                .collect::<Vec<_>>()
        };

        let listed = decode_media_assets(buf.as_slice()).expect("the listing");
        assert_eq!(ids(listed), ["photo-1", "photo-3"]);

        buf.put_u32(0);
        let changes = decode_media_changes(buf.as_slice(), &[]).expect("the changes");
        assert_eq!(ids(changes.assets), ["photo-1", "photo-3"]);
    }

    /// What a save that happened answers when no asset could be read back:
    /// no record, then the id the system named it by ("" for none) and why
    /// – `encodeUnread` in SavedAnswer.swift and SavedAnswer.kt.
    fn unread_answer(named: &str, reason: &str) -> Vec<u8> {
        let mut out = Vec::new();
        out.put_u32(0);
        push_text(&mut out, named);
        push_text(&mut out, reason);
        out
    }

    fn saved_answer(named: &str) -> Vec<u8> {
        let mut out = Vec::new();
        out.put_u32(1);
        push_asset(&mut out, named, "shot.jpg", 1, 1, None);
        out
    }

    // Scenario: a photo was saved and the gallery answers with its record.
    #[test]
    fn a_saved_photo_read_back_is_its_asset() {
        match decode_saved(Ok(saved_answer("photo-1"))) {
            SavedMedia::Asset(asset) => assert_eq!(asset.platform_id, id("photo-1")),
            unread => panic!("{unread:?}"),
        }
    }

    // Scenario: a photo was saved, and what the gallery answers of it is of
    // no use to the app: an id no gallery gives, no asset (iOS: access only
    // to add, so the photo is not found again), a record cut short, bytes
    // that are none, no bytes at all, an answer the bridge could not hand
    // over. None of it is a failed save – the app would save the photo
    // again, and again –: it is saved, not read back, with the id where the
    // system gave one that can be one.
    #[test]
    fn a_save_that_happened_is_never_told_as_failed() {
        let unread = |platform_id: Option<&str>, reason: &str| SavedMedia::Unread {
            platform_id: platform_id.map(id),
            reason: reason.to_string(),
        };
        let truncated = "Failed to decode response: Media list truncated";
        for (answer, told) in [
            (
                saved_answer(" "),
                unread(None, "a platform id must not be empty or blank"),
            ),
            (
                unread_answer("99D53A1F/L0/001", "the app may not read the library"),
                unread(Some("99D53A1F/L0/001"), "the app may not read the library"),
            ),
            (
                unread_answer("", "Photos named no asset"),
                unread(None, "Photos named no asset"),
            ),
            (
                unread_answer("42\n", "not found"),
                unread(None, "not found"),
            ),
            (0_u32.to_be_bytes().to_vec(), unread(None, truncated)),
            (Vec::new(), unread(None, truncated)),
        ] {
            assert_eq!(decode_saved(Ok(answer)), told);
        }
        assert_eq!(
            decode_saved(Err("no answer came".to_string())),
            unread(None, "no answer came")
        );
        let whole = saved_answer("photo-1");
        let id_ends = 4 + 4 + "photo-1".len();
        for len in 0..whole.len() {
            let cut = whole.get(..len).unwrap_or_default().to_vec();
            let named = (len >= id_ends).then_some("photo-1");
            assert_eq!(decode_saved(Ok(cut)), unread(named, truncated), "{len}");
        }
        let mut garbled = unread_answer("photo-1", "why");
        let last = garbled.len() - 1;
        garbled[last] = 0xff;
        assert!(matches!(
            decode_saved(Ok(garbled)),
            SavedMedia::Unread { platform_id: Some(named), .. } if named == id("photo-1")
        ));
    }

    // Scenario: the app holds an id stored before ids were checked, "42\n",
    // and asks the gallery about it among others. What the gallery answers
    // of it – gone, deleted, refused, restored, failed – reaches the app as
    // the id it asked about; an id the app did not ask about that no gallery
    // gives is left out, and nothing else with it.
    #[test]
    fn an_answer_about_an_id_the_app_named_reaches_it_whatever_the_id() {
        let asked = [id("photo-1"), id("42\n"), id("")];
        let ids = |list: &[&str]| list.iter().copied().map(id).collect::<Vec<_>>();
        let list = |buf: &mut Vec<u8>, texts: &[&str]| {
            buf.put_u32(texts.len() as u32);
            texts.iter().for_each(|text| push_text(buf, text));
        };
        let outcome = |done: &[&str], not_done: &[&str]| {
            let mut buf = Vec::new();
            list(&mut buf, done);
            buf.put_u32(not_done.len() as u32);
            for text in not_done {
                push_text(&mut buf, text);
                buf.put_u8(1);
                push_text(&mut buf, "dismissed");
            }
            buf
        };

        let mut changes = Vec::new();
        changes.put_u32(0);
        list(&mut changes, &["photo-1", "\0", "42\n"]);
        assert_eq!(
            decode_media_changes(&changes, &asked).map(|changes| changes.gone),
            Ok(ids(&["photo-1", "42\n"]))
        );

        let answer = outcome(&["42\n", " ", "photo-1"], &["", "\u{7}", "photo-9"]);
        let deleted = decode_delete_outcome(&answer, &asked).expect("the delete's outcome");
        assert_eq!(deleted.deleted, ids(&["42\n", "photo-1"]));
        assert_eq!(
            deleted
                .refused
                .into_iter()
                .map(|refusal| refusal.platform_id)
                .collect::<Vec<_>>(),
            ids(&["", "photo-9"])
        );
        let restored = decode_trash_restore_outcome(&answer, &asked).expect("the restore's");
        assert_eq!(restored.restored, ids(&["42\n", "photo-1"]));
        assert_eq!(
            restored
                .failed
                .into_iter()
                .map(|failure| failure.platform_id)
                .collect::<Vec<_>>(),
            ids(&["", "photo-9"])
        );
    }
}
