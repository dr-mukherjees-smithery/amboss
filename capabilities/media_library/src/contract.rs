use amboss_generator::{capability, effect, validated};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash, Default)]
pub enum MediaLibraryPermissionState {
    Authorized,
    Limited,
    Denied,
    #[default]
    NotDetermined,
    Restricted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum MediaMimeType {
    Video(MediaVideoType),
    Image(MediaImageType),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum MediaVideoType {
    Mp4,
    Quicktime,
    Mkv,
    Webm,
    Avi,
    M4v,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum MediaImageType {
    Jpeg,
    Png,
    Heic,
    Heif,
    Gif,
    Webp,
    Bmp,
    Tiff,
    Unknown,
}

/// What a device can show: the formats a receiver states when it asks for
/// a photo's bytes, so the sender serves a rendition it can open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct DecodeCapabilities {
    /// HEIC / HEIF stills (iOS; Android from API 28).
    pub heic: bool,
    /// HEVC (H.265) video (iOS; Android when a `video/hevc` decoder exists).
    pub hevc: bool,
    /// A Live Photo — a still with its paired video saved as one asset
    /// (iOS only).
    pub live_photo: bool,
}

impl DecodeCapabilities {
    /// A device that opens everything — the originals pass unchanged.
    pub const EVERYTHING: Self = Self {
        heic: true,
        hevc: true,
        live_photo: true,
    };
}

/// What the sender serves for one asset (see
/// [`MediaLibraryEffects::get_media_rendition`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct RenditionRequest {
    pub receiver: DecodeCapabilities,
}

/// One file of a rendition: its type and bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct MediaResource {
    pub mime_type: MediaMimeType,
    pub bytes: Vec<u8>,
}

/// The bytes a receiver saves for one asset: the photo or video itself and,
/// for a Live Photo served to a device that shows one, its paired video.
/// The shape makes "a paired video without its still" unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct MediaRendition {
    pub primary: MediaResource,
    pub paired_video: Option<MediaResource>,
}

impl MediaRendition {
    /// A single-file rendition.
    pub fn single(primary: MediaResource) -> Self {
        Self {
            primary,
            paired_video: None,
        }
    }
}

/// Result of [`MediaLibraryEffects::get_media_file_info`]: the per-asset
/// fields that are too expensive to resolve during a bulk listing on iOS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct MediaFileInfo {
    pub file_name: String,
    pub mime_type: MediaMimeType,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct MediaAsset {
    pub platform_id: PlatformId,
    pub uri: String,
    pub file_name: String,
    pub mime_type: MediaMimeType,
    /// Capture timestamp (EXIF/system creation date):
    /// - **iOS**: `PHAsset.creationDate`.
    /// - **Android**: `MediaStore.MediaColumns.DATE_TAKEN`.
    ///
    /// `None` when the source has no capture metadata — typical for
    /// messenger-saved photos (WhatsApp, Telegram) and screenshots
    /// without EXIF. Use this for "when was this photo taken"
    /// decisions: circle-window membership, vacation grouping. Domain
    /// callers should fall back to [`Self::modified_at_ms`] when this is
    /// `None`.
    pub taken_at_ms: Option<i64>,
    /// Last-touched timestamp:
    /// - **iOS**: `PHAsset.modificationDate` (falls back to
    ///   `creationDate` when absent).
    /// - **Android**: `MediaStore.DATE_MODIFIED * 1000`.
    ///
    /// Always set — the OS records *something* whenever the file lands
    /// on disk. Use this for review-window scoping ("show me what's
    /// new on this device since the cut-off") and sync freshness.
    /// Messenger-saved photos surface here even without EXIF capture
    /// dates; that's the property that gates `items_in_review_window`.
    pub modified_at_ms: i64,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
    /// Playback length:
    /// - **iOS**: `PHAsset.duration` (seconds, converted to ms).
    /// - **Android**: `MediaStore.MediaColumns.DURATION` (already ms).
    ///
    /// `None` for stills, and for a video whose platform reports no
    /// duration. Deliberately not `0`: a zero-length video and "the
    /// platform did not say" must stay distinguishable. The domain reads
    /// it through `MediaAssetMeta::video_duration_ms`, which additionally
    /// refuses to hand a duration to a non-video.
    pub duration_ms: Option<i64>,
}

/// What [`MediaLibraryEffects::list_media_changes_since`] found: the assets
/// [`MediaLibraryEffects::list_media_since`] lists, and which of the ids the
/// caller named the gallery no longer holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct MediaChanges {
    pub assets: Vec<MediaAsset>,
    /// Of the ids named, those the app can no longer reach – deleted outside
    /// the app, moved to the OS trash, or (limited access) no longer among
    /// the ones the user shares –, in the order named.
    pub gone: Vec<PlatformId>,
}

/// What the gallery calls an asset: iOS `PHAsset.localIdentifier`, Android
/// `MediaStore.MediaColumns._ID` as text. Opaque – Apple documents no form,
/// and either system may change its own –, so [`PlatformId::try_new`]
/// refuses only what no gallery gives.
///
/// The constructor checks what the platform answers and what a shell that
/// speaks bytes sends (`ProcessingError::RefusedArgument`). Taken as it is:
/// what a database holds – an id stored before the check still loads – and
/// what is deserialised, a peer's message among it: one bad id must not
/// cost the rest. The field is `pub` for the bridges, whose mirror is built
/// from it; a flutter_rust_bridge shell's id is not checked.
#[validated(by = try_new)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct PlatformId {
    pub id: String,
}

/// Why a text is no [`PlatformId`].
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum PlatformIdError {
    #[error("a platform id must not be empty or blank")]
    Empty,
    /// Holds a control character, or is longer than
    /// [`PlatformId::MAX_LEN`]: which, in words – never the text itself.
    #[error("wrong format of a platform id: {0}")]
    Malformed(String),
}

impl PlatformId {
    /// The most bytes an id has – many times the longest known (43 on iOS,
    /// 20 on Android).
    pub const MAX_LEN: usize = 1024;

    /// The id a gallery gave. Refused is only what none gives: an empty or
    /// blank text, one with a control character (NUL among them), one
    /// longer than [`Self::MAX_LEN`].
    pub fn try_new(id: String) -> Result<Self, PlatformIdError> {
        if id.len() > Self::MAX_LEN {
            return Err(PlatformIdError::Malformed(format!(
                "it is {} bytes long, more than {}",
                id.len(),
                Self::MAX_LEN
            )));
        }
        if id.trim().is_empty() {
            return Err(PlatformIdError::Empty);
        }
        match id.chars().find(|character| character.is_control()) {
            Some(control) => Err(PlatformIdError::Malformed(format!(
                "it holds the control character U+{:04X}",
                u32::from(control)
            ))),
            None => Ok(Self { id }),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.id
    }

    pub fn into_inner(self) -> String {
        self.id
    }
}

/// What a save – [`MediaLibraryEffects::save_media`],
/// [`MediaLibraryEffects::save_media_rendition`] – left in the gallery: the
/// photo or video, either way. A save that happened is never an `Err`: an
/// `Err` says that nothing was saved, and is the only answer after which
/// the save may be made again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum SavedMedia {
    /// Saved, and read back: this asset.
    Asset(MediaAsset),
    /// Saved, and not read back: the app may only add to the gallery (iOS
    /// "Add Photos Only"), the answer names no asset, or one with an id no
    /// gallery gives ([`PlatformIdError`]), or cannot be read. Saved again
    /// it would be in the gallery twice. A listing finds it once the app
    /// may read it.
    Unread {
        /// What the system named it by, where it did: the id it is listed
        /// under. No read of it has worked, and one that fails says nothing
        /// of the photo ([`MediaLibraryError::NotFound`]: the app may not
        /// see it).
        platform_id: Option<PlatformId>,
        /// Why, in words: for the log.
        reason: String,
    },
}

/// Per-id outcome of a bulk `delete_media` call. Bulk delete is intentionally
/// not all-or-nothing: the OS may refuse individual items (iOS shared-album
/// assets the user did not contribute, files held open by another process,
/// scoped-storage edge cases on Android, …) and the rest must still complete
/// so the user isn't left with a half-cleared selection. The caller should
/// surface `refused` to the user — typically a dialog asking whether to leave
/// each photo on device or tombstone it inside the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteOutcome {
    pub deleted: Vec<PlatformId>,
    pub refused: Vec<DeleteRefusal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteRefusal {
    pub platform_id: PlatformId,
    pub kind: DeleteRefusalKind,
    /// Platform-supplied human-readable detail. Not parsed — surfaced to the
    /// user as-is. iOS returns either the pre-flight `canPerform(.delete)`
    /// explanation or the localized `NSError` description from
    /// `PHPhotoLibrary.performChanges`; Android returns the
    /// `SecurityException` / `IllegalArgumentException` message, or the
    /// system-trash dialog dismissal text.
    pub detail: String,
}

/// Why the OS rejected a delete for a specific asset.
///
/// Distinct from [`MediaLibraryError::PermissionDenied`], which fires when
/// gallery access itself was revoked — that surfaces as a top-level error,
/// not a per-id refusal. The kinds below describe rejections that happen
/// *while the app has gallery permission*.
///
/// Drives the dialog's affordances: `Retryable` refusals get a "Retry"
/// button; `ReadOnly` refusals only offer "Keep" / "Remove from app".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeleteRefusalKind {
    /// The asset is read-only from this device's point of view — owned by
    /// another iCloud user, contributed to a shared album by someone else,
    /// or coming from a read-only sync source. The local user cannot
    /// delete it.
    /// - **iOS**: `PHAsset.canPerform(.delete) == false`.
    /// - **Android**: `SecurityException` for a foreign-owned file, or an
    ///   unparseable id.
    ///
    /// Retrying the same call yields the same answer.
    ReadOnly,
    /// The OS could have deleted the asset but didn't this time — user
    /// dismissed the system confirmation dialog, network unreachable for
    /// an iCloud-only asset, file held open by another process. Retry may
    /// succeed.
    Retryable,
}

/// Per-id outcome of a bulk `restore_from_trash` call. Like
/// [`DeleteOutcome`], intentionally not all-or-nothing: individual trash
/// entries may already be purged (30-day window lapsed, user emptied the
/// trash) while the rest restore fine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashRestoreOutcome {
    /// Back in the gallery, visible under their original `platform_id`.
    pub restored: Vec<PlatformId>,
    pub failed: Vec<TrashRestoreFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashRestoreFailure {
    pub platform_id: PlatformId,
    pub kind: TrashRestoreFailureKind,
    /// Platform-supplied human-readable detail, surfaced as-is (same
    /// contract as [`DeleteRefusal::detail`]).
    pub detail: String,
}

/// Why a specific asset could not be restored from the OS trash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrashRestoreFailureKind {
    /// Definitive: the OS trash no longer holds the asset (entry expired or
    /// the user emptied the trash early). Retrying can never succeed — this
    /// is the "gone for good from this device" signal.
    Gone,
    /// The restore did not happen this time (user dismissed the system
    /// consent dialog). Retry may succeed.
    Retryable,
}

#[derive(Debug, Error, Hash, PartialEq, Eq, Serialize, Deserialize, Clone)]
pub enum MediaLibraryError {
    #[error("Media library not supported on this device")]
    NotSupported,
    #[error("Permission denied")]
    PermissionDenied,
    #[error("Media not found with platform_id: {0}")]
    NotFound(String),
    #[error("Failed to read media: {0}")]
    ReadFailed(String),
    /// The original sits only in iCloud ("Optimize iPhone Storage"): a
    /// read without network cannot have it; [`MediaLibraryEffects::
    /// download_original`] can, online.
    #[error("the original is in iCloud, not on this phone")]
    OriginalInCloud,
    #[error("Failed to load thumbnail: {0}")]
    ThumbnailFailed(String),
    #[error("Failed to delete media: {0}")]
    DeleteFailed(String),
    #[error("Failed to save media: {0}")]
    SaveFailed(String),
    #[error("Failed to decode response: {0}")]
    DecodeFailed(String),
    #[error("Underlying API call failed: {0}")]
    ApiCall(String),
    /// The device's storage, or the user's iCloud, is full: a save fails
    /// until the user frees space (iOS `PHPhotosError.notEnoughSpace`,
    /// `NSFileWriteOutOfSpaceError`, `ENOSPC`, `EDQUOT`; Android the errno
    /// a MediaStore write's `IOException` wraps).
    #[error("no space left for the media: {0}")]
    NoSpace(String),
}

/// Why a failure lasts – what the user has to do before the same call can
/// work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaLastingCause {
    /// The storage is full ([`MediaLibraryError::NoSpace`]).
    NoSpace,
    /// The gallery access is not granted
    /// ([`MediaLibraryError::PermissionDenied`]).
    NoPermission,
}

/// What a failure means to a caller that would try the call again – a job
/// after a failed run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaFailureKind {
    /// The gallery's answer – no such asset, the original only in iCloud,
    /// no gallery on this device: the same call answers the same until the
    /// gallery changes. The caller decides what follows.
    Answer,
    /// May pass by itself – Photos interrupted, a read that timed out, a
    /// platform error not told as lasting: try again later.
    Passing,
    /// Fails until the user acts: no retry helps.
    Lasting(MediaLastingCause),
}

impl MediaLibraryError {
    /// What the failure means to a caller that would try again.
    pub fn kind(&self) -> MediaFailureKind {
        match self {
            Self::NotSupported | Self::NotFound(_) | Self::OriginalInCloud => {
                MediaFailureKind::Answer
            }
            Self::ReadFailed(_)
            | Self::ThumbnailFailed(_)
            | Self::DeleteFailed(_)
            | Self::SaveFailed(_)
            | Self::DecodeFailed(_)
            | Self::ApiCall(_) => MediaFailureKind::Passing,
            Self::PermissionDenied => MediaFailureKind::Lasting(MediaLastingCause::NoPermission),
            Self::NoSpace(_) => MediaFailureKind::Lasting(MediaLastingCause::NoSpace),
        }
    }

    /// Whether the failure lasts until the user acts
    /// ([`MediaFailureKind::Lasting`]).
    pub fn is_lasting(&self) -> bool {
        matches!(self.kind(), MediaFailureKind::Lasting(_))
    }
}

/// The device's photo and video gallery: permission, listing, reading,
/// renditions for a receiver, saving, deleting and the OS trash.
#[capability]
pub trait MediaLibraryEffects {
    /// returns the current permission status
    #[effect(read)]
    fn permission_status(&mut self) -> Result<MediaLibraryPermissionState, MediaLibraryError>;

    /// requests the user to grand more permission
    #[effect(action)]
    fn request_permission(&mut self) -> Result<MediaLibraryPermissionState, MediaLibraryError>;

    /// Asks the OS to expand a currently limited media permission.
    /// On iOS this presents the limited-library picker.
    /// On Android 14+ this re-opens the selected-photos chooser when access is limited.
    /// On older Android versions this re-requests any missing media permissions.
    #[effect(action)]
    fn request_additional_access(&mut self) -> Result<(), MediaLibraryError>;

    #[effect(action)]
    fn open_settings(&mut self) -> Result<(), MediaLibraryError>;

    /// Returns every photo and video newer than `since_epoch_ms`, regardless of
    /// origin (camera roll, iCloud, photos saved from messengers like WhatsApp,
    /// shared albums, …). Sorted by creation/added time, newest first.
    /// Filtering happens on the platform side so we never pull more bytes across
    /// the FFI boundary than the caller actually consumes. An asset whose id
    /// no gallery gives ([`PlatformIdError`]) is told in the log and left
    /// out.
    #[effect(read)]
    fn list_media_since(
        &mut self,
        since_epoch_ms: i64,
    ) -> Result<Vec<MediaAsset>, MediaLibraryError>;

    /// [`Self::list_media_since`], and which of `known` – the ids the app
    /// holds – the gallery no longer has ([`MediaChanges::gone`]): a photo
    /// deleted outside the app is seen at the next listing, not only when a
    /// read of it fails. One call on the listing's anchor: the assets are
    /// the same as `list_media_since`'s, the two are not called side by
    /// side. Each named id is looked up (iOS `PHAsset.fetchAssets(
    /// withLocalIdentifiers:)`, Android a MediaStore `_ID IN (…)` query),
    /// so the cost grows with `known`, not with the gallery. Defaults to
    /// [`MediaLibraryError::NotSupported`].
    #[effect(read)]
    fn list_media_changes_since(
        &mut self,
        _since_epoch_ms: i64,
        _known: Vec<PlatformId>,
    ) -> Result<MediaChanges, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    #[effect(read)]
    fn get_media_data(&mut self, id: PlatformId) -> Result<Vec<u8>, MediaLibraryError>;

    /// What this device can show — stated to a sender when asking for a
    /// photo's bytes. Fast (an API-level / codec-list fact). Defaults to
    /// [`DecodeCapabilities::EVERYTHING`]: originals pass unchanged.
    #[effect(inline)]
    fn decode_capabilities(&mut self) -> Result<DecodeCapabilities, MediaLibraryError> {
        Ok(DecodeCapabilities::EVERYTHING)
    }

    /// The original of `id`, fetched from iCloud when it is not on the
    /// phone (network allowed, time-limited, on a queue of its own — never
    /// in the way of reads and thumbnails). Its bytes are what
    /// [`Self::get_media_data`] returns once the original is here. Defaults
    /// to [`MediaLibraryError::NotSupported`]: only iOS keeps originals in
    /// a cloud.
    #[effect(read)]
    fn download_original(&mut self, _id: PlatformId) -> Result<Vec<u8>, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    /// The bytes to serve for `id` to a receiver with `request.receiver`'s
    /// capabilities: the original, converted where the receiver cannot
    /// decode it (HEIC → JPEG, HEVC → H.264), with a Live Photo's paired
    /// video only for a receiver that shows Live Photos. Video conversion
    /// takes seconds — called only from an effect, never inside a model
    /// lock. Defaults to the original via [`Self::get_media_data`], type
    /// unknown (the receiver keeps the creator's file name).
    #[effect(read)]
    fn get_media_rendition(
        &mut self,
        id: PlatformId,
        _request: RenditionRequest,
    ) -> Result<MediaRendition, MediaLibraryError> {
        Ok(MediaRendition::single(MediaResource {
            mime_type: MediaMimeType::Unknown,
            bytes: self.get_media_data(id)?,
        }))
    }

    /// Exact file name + mime type for ONE asset — the expensive per-asset
    /// lookup deliberately excluded from [`Self::list_media_since`]
    /// (two-phase listing: on iOS `PHAssetResource.assetResources` costs
    /// ~4ms per asset, which made a 1000-asset listing take seconds).
    /// Callers invoke this only for assets whose listed `file_name` came
    /// back empty; platforms whose listing is already complete (Android
    /// MediaStore carries name+mime in the list row) never get called and
    /// keep the erroring default.
    #[effect(read)]
    fn get_media_file_info(&mut self, _id: PlatformId) -> Result<MediaFileInfo, MediaLibraryError> {
        Err(MediaLibraryError::ApiCall(
            "get_media_file_info is not provided by this platform".to_string(),
        ))
    }

    #[effect(read)]
    fn get_media_thumbnail(
        &mut self,
        id: PlatformId,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, MediaLibraryError>;

    /// A handle the platform's own player can open **without copying the
    /// asset out of the gallery**:
    ///
    /// - **Android**: the MediaStore `content://…/<id>` URI, which
    ///   ExoPlayer reads through the `ContentResolver`.
    /// - **iOS**: a `file://` URL inside the Photos container, obtained
    ///   from `PHImageManager.requestAVAsset` and readable through the
    ///   sandbox extension PhotoKit grants. Never an export — exporting
    ///   would write a second copy, which is the whole thing this exists
    ///   to avoid.
    ///
    /// Derived from `id`, never from a stored `MediaAsset::uri`: a
    /// recovered tombstone leaves that field empty.
    ///
    /// An `Err` means "no playable handle" — an iCloud asset that is not
    /// on device, an edited or slow-motion video that PhotoKit hands back
    /// as an `AVComposition` rather than a URL, or a platform without a
    /// gallery. Callers fall back to the poster frame; they never fall
    /// back to loading the bytes.
    #[effect(read)]
    fn get_playable_uri(&mut self, _id: PlatformId) -> Result<String, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }

    /// Attempts to remove each id from the device gallery. Per-id outcomes
    /// are reported in [`DeleteOutcome`] — a top-level `Err` is reserved for
    /// "the platform itself failed to start the call" (permission revoked
    /// mid-flight, OS off, decode failure). See [`DeleteOutcome`] for why
    /// per-id refusals are not promoted to errors.
    #[effect(action)]
    fn delete_media(&mut self, ids: Vec<PlatformId>) -> Result<DeleteOutcome, MediaLibraryError>;

    /// Saves a photo or a video as a new gallery asset. `Err` means that
    /// nothing was saved; whatever goes wrong once the gallery holds it is
    /// [`SavedMedia::Unread`].
    #[effect(write)]
    fn save_media(
        &mut self,
        file_name: String,
        data: Vec<u8>,
        album: Option<String>,
    ) -> Result<SavedMedia, MediaLibraryError>;

    /// Saves a received rendition as ONE gallery asset named `file_name`:
    /// on iOS a Live Photo's still and paired video become one Live Photo.
    /// Defaults to [`Self::save_media`] of the primary file (a paired
    /// video is dropped where the platform has no Live Photos).
    #[effect(write)]
    fn save_media_rendition(
        &mut self,
        file_name: String,
        rendition: MediaRendition,
        album: Option<String>,
    ) -> Result<SavedMedia, MediaLibraryError> {
        self.save_media(file_name, rendition.primary.bytes, album)
    }

    /// Whether this device's gallery moves deletions to an OS trash
    /// ("Recently deleted") the user can restore from — iOS and Android
    /// API 30+ — rather than deleting permanently (older Android). An
    /// API-level fact, so it never changes within a run. Defaults to `true`
    /// (the common modern-platform case) so only the Android capability and
    /// trash-less test doubles override it.
    #[effect(inline)]
    fn has_os_trash(&mut self) -> Result<bool, MediaLibraryError> {
        Ok(true)
    }

    /// Whether this device can restore assets from the OS trash in-app via
    /// [`MediaLibraryEffects::restore_from_trash`] — true only on Android API 30+
    /// (`MediaStore.createTrashRequest`). iOS has an OS trash but no
    /// restore API, and a trash-less device has nothing to restore: both
    /// keep the `false` default, as do mocks. An API-level fact like
    /// [`Self::has_os_trash`], so it never changes within a run.
    #[effect(inline)]
    fn supports_in_app_trash_restore(&mut self) -> Result<bool, MediaLibraryError> {
        Ok(false)
    }

    /// Restores assets from the OS trash back into the gallery, by the
    /// `platform_id` each asset had before it was trashed. Android 30+ only
    /// (`MediaStore.createTrashRequest` with `isTrashed = false` — one
    /// system consent dialog per batch); iOS has no PhotoKit restore API
    /// and since iOS 16 hides Recently-deleted assets from third-party
    /// apps entirely, so it keeps this erroring default, as do mocks and
    /// trash-less platforms. Per-id outcomes are reported in
    /// [`TrashRestoreOutcome`]; a top-level `Err` means the platform failed
    /// to attempt the call at all.
    #[effect(action)]
    fn restore_from_trash(
        &mut self,
        _ids: Vec<PlatformId>,
    ) -> Result<TrashRestoreOutcome, MediaLibraryError> {
        Err(MediaLibraryError::NotSupported)
    }
}

/// The user's answer to the prompt that asks them to grant the gallery
/// permission in the system settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GalleryPermissionPromptAnswer {
    /// Open the system settings (the shell follows with
    /// [`MediaLibraryEffects::open_settings`] on the domain's command).
    OpenSettings,
    Dismissed,
}

/// What the gallery needs the user to be asked — rendered by the app's UI
/// shell, not by an SDK call. The domain decides to ask (it saw the
/// permission denied); the shell shows the dialog and answers. A prompt
/// waits for the user, so a command never takes it as a direct argument:
/// it is a follow-up effect whose answer arrives as a follow-up command.
pub trait MediaLibraryPrompts {
    /// Asks whether to open the system settings for the gallery permission.
    #[effect(action)]
    fn ask_for_gallery_permission_settings(
        &self,
    ) -> Result<GalleryPermissionPromptAnswer, MediaLibraryError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a received photo's save fails. A full disk and a revoked
    // gallery access last – a job stops trying and tells the user; an
    // interrupted save, a failed read, an unknown platform error may pass –
    // tried again later; a missing asset, an original only in iCloud, no
    // gallery at all are the gallery's answer.
    #[test]
    fn a_failure_for_good_is_told_from_one_that_may_pass() {
        let text = || "photo-1".to_string();
        for error in [
            MediaLibraryError::NotSupported,
            MediaLibraryError::NotFound(text()),
            MediaLibraryError::OriginalInCloud,
        ] {
            assert_eq!(error.kind(), MediaFailureKind::Answer, "{error}");
        }
        for error in [
            MediaLibraryError::ReadFailed(text()),
            MediaLibraryError::ThumbnailFailed(text()),
            MediaLibraryError::DeleteFailed(text()),
            MediaLibraryError::SaveFailed(text()),
            MediaLibraryError::DecodeFailed(text()),
            MediaLibraryError::ApiCall(text()),
        ] {
            assert_eq!(error.kind(), MediaFailureKind::Passing, "{error}");
            assert!(!error.is_lasting());
        }
        assert_eq!(
            MediaLibraryError::NoSpace(text()).kind(),
            MediaFailureKind::Lasting(MediaLastingCause::NoSpace)
        );
        assert_eq!(
            MediaLibraryError::PermissionDenied.kind(),
            MediaFailureKind::Lasting(MediaLastingCause::NoPermission)
        );
        assert!(MediaLibraryError::NoSpace(text()).is_lasting());
    }

    // Scenario: what Photos and MediaStore give out, the mock's ids and the
    // words the apps' tests use are ids – whatever form a system's next
    // version gives them: only the length is bounded, far above any id
    // seen (an iOS id has 43 characters, an Android one up to 20).
    #[test]
    fn every_id_a_gallery_could_give_is_one() {
        let longest = "9".repeat(PlatformId::MAX_LEN);
        for id in [
            // PHAsset.localIdentifier
            "99D53A1F-FEEF-40E1-8BB3-7DD55A43C8B7/L0/001",
            // MediaStore.MediaColumns._ID: a Long
            "1",
            "1000000033",
            "9223372036854775807",
            "-1",
            "content://media/external/images/media/42",
            "mock-photo-1",
            "saved-here-42",
            "p",
            "IMG 0042.HEIC",
            " 42",
            "Übung-é-写真-📷",
            longest.as_str(),
        ] {
            assert_eq!(
                PlatformId::try_new(id.to_string()).map(PlatformId::into_inner),
                Ok(id.to_string())
            );
        }
    }

    // Scenario: a text that can be no gallery's id is refused, with the
    // reason: nothing or only blanks, a control character – NUL, which ends
    // a C string on the way to Swift, among them –, longer than any id.
    #[test]
    fn a_text_no_gallery_gives_is_refused() {
        for id in ["", " ", " \t\n", "\u{a0}\u{3000}"] {
            assert_eq!(
                PlatformId::try_new(id.to_string()),
                Err(PlatformIdError::Empty),
                "{id:?}"
            );
        }
        for (id, told) in [
            ("42\0", "U+0000"),
            ("42\n", "U+000A"),
            ("a\u{1b}[2Jb", "U+001B"),
            ("a\u{7f}", "U+007F"),
            ("a\u{85}b", "U+0085"),
        ] {
            assert_eq!(
                PlatformId::try_new(id.to_string()),
                Err(PlatformIdError::Malformed(format!(
                    "it holds the control character {told}"
                ))),
                "{id:?}"
            );
        }
        let refused = PlatformId::try_new("9".repeat(PlatformId::MAX_LEN + 1));
        assert_eq!(
            refused,
            Err(PlatformIdError::Malformed(
                "it is 1025 bytes long, more than 1024".to_string()
            ))
        );
        assert_eq!(
            refused.map_err(|error| error.to_string()),
            Err("wrong format of a platform id: it is 1025 bytes long, more than 1024".to_string())
        );
        assert_eq!(
            PlatformIdError::Empty.to_string(),
            "a platform id must not be empty or blank"
        );
    }
}
