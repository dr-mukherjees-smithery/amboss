//! A gallery in memory, for tests and hosts without one: seeded with
//! [`MockMediaLibrary::preload_asset`] (see [`crate::media_fixtures`]), it
//! simulates permissions, the OS trash, renditions and iCloud originals.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    DecodeCapabilities, DeleteOutcome, DeleteRefusal, DeleteRefusalKind,
    GalleryPermissionPromptAnswer, MediaAsset, MediaChanges, MediaImageType, MediaLibraryEffects,
    MediaLibraryError, MediaLibraryPermissionState, MediaLibraryPrompts, MediaMimeType,
    MediaRendition, MediaResource, MediaVideoType, PlatformId, RenditionRequest, SavedMedia,
    TrashRestoreFailure, TrashRestoreFailureKind, TrashRestoreOutcome,
};

/// What the user answers the OS dialog that confirms a delete or a restore
/// with, as the mock reports it.
const DECLINED: &str = "the user declined the system dialog";

/// What the mock prepends to a converted rendition's bytes — the bytes
/// are never decoded in tests, so the marker is what shows a conversion.
pub const MOCK_CONVERTED_MARKER: &[u8] = b"converted:";

/// A gate a test closes to hold the mock's gallery calls inside the
/// capability – an item still being read or saved while the app goes on –
/// and opens to let them return: every call ([`Self::hold`]) or the saves
/// alone ([`Self::hold_saves`]), the reads going on. Cloned handles share
/// the gate; take it ([`MockMediaLibrary::calls`]) before the mock is
/// handed to the app – a call waiting in the gate holds the mock, so only
/// the handle can let it go.
#[derive(Clone, Default)]
pub struct GalleryHold(std::sync::Arc<(std::sync::Mutex<Gate>, std::sync::Condvar)>);

/// A gate's state: closed or open – for every call, for the saves –, and
/// the calls waiting in it.
#[derive(Default)]
struct Gate {
    held: bool,
    saves_held: bool,
    waiting: usize,
}

/// Which calls a closed gate holds.
#[derive(Clone, Copy)]
enum Held {
    /// A listing, a read, a delete, a restore: held with every call.
    Call,
    /// A save: held with every call, and with the saves alone.
    Save,
}

impl Gate {
    fn holds(&self, call: Held) -> bool {
        self.held || (matches!(call, Held::Save) && self.saves_held)
    }
}

impl GalleryHold {
    /// From now on the calls wait inside the mock.
    pub fn hold(&self) {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .held = true;
    }

    /// The waiting calls, and every later one, return.
    pub fn release(&self) {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .held = false;
        self.0.1.notify_all();
    }

    /// From now on the saves (`save_media`, `save_media_rendition`) wait
    /// inside the mock, like a gallery that takes its time over a photo;
    /// every other call returns as before.
    pub fn hold_saves(&self) {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .saves_held = true;
    }

    /// The waiting saves, and every later one, return
    /// ([`Self::hold_saves`]) – unless every call is held
    /// ([`Self::hold`]).
    pub fn release_saves(&self) {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .saves_held = false;
        self.0.1.notify_all();
    }

    /// How many calls wait in the gate right now.
    pub fn waiting(&self) -> usize {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .waiting
    }

    /// Waits until a call waits in the gate, at most `timeout`; whether one
    /// does. A test holds the gate, lets the app go on, and asks this
    /// before it looks at the app – instead of sleeping and hoping.
    pub fn wait_for_call(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut gate = self
            .0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while gate.waiting == 0 {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            gate = self
                .0
                .1
                .wait_timeout(gate, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        true
    }

    fn wait(&self, call: Held) {
        let mut gate = self
            .0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !gate.holds(call) {
            return;
        }
        gate.waiting += 1;
        self.0.1.notify_all();
        while gate.holds(call) {
            gate = self
                .0
                .1
                .wait(gate)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        gate.waiting -= 1;
        self.0.1.notify_all();
    }
}

/// What the gallery says of a save it does not read back
/// ([`MockMediaLibrary::leave_next_save_unread`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnreadSave {
    /// The new asset's id – iOS to an app that may only add.
    Named,
    /// Nothing the app can use.
    Unnamed,
}

/// [`MediaLibraryEffects`] over a gallery in memory.
pub struct MockMediaLibrary {
    /// The gate of the calls that go to the gallery.
    calls: GalleryHold,
    assets: Vec<MediaAsset>,
    data_by_platform_id: HashMap<PlatformId, Vec<u8>>,
    counter: u64,
    permission_state: MediaLibraryPermissionState,
    has_os_trash: bool,
    decodes: DecodeCapabilities,
    /// A Live Photo's paired video, by the still's id.
    paired_videos: HashMap<PlatformId, Vec<u8>>,
    /// Videos the mock treats as HEVC-encoded.
    hevc_videos: HashSet<PlatformId>,
    /// Every thumbnail asked for, in order.
    thumbnail_requests: Vec<PlatformId>,
    /// Originals kept only in iCloud: reads fail with `OriginalInCloud`,
    /// a download brings them back — unless the phone is offline.
    in_icloud: HashSet<PlatformId>,
    offline: bool,
    /// What a delete put in the OS trash (a device with one), by its id.
    trash: HashMap<PlatformId, (MediaAsset, Vec<u8>)>,
    /// Whether [`MediaLibraryEffects::supports_in_app_trash_restore`].
    in_app_trash_restore: bool,
    /// The user declines the next delete's / restore's system dialog.
    declines_delete: bool,
    declines_restore: bool,
    /// The next save fails with this; then `failing_saves`, until cleared.
    next_save_failure: Option<MediaLibraryError>,
    failing_saves: Option<MediaLibraryError>,
    /// The next save is not read back.
    next_save_unread: Option<UnreadSave>,
    /// While set, every read of an item's bytes fails with it
    /// ([`MockMediaLibrary::fail_reads`]).
    failing_reads: Option<MediaLibraryError>,
}

impl MockMediaLibrary {
    /// The gate of the calls that go to the gallery – the listings
    /// (`list_media_since`, `list_media_changes_since`), the reads of an
    /// item's bytes (`get_media_data`, `download_original`,
    /// `get_media_rendition`, `get_media_thumbnail`), the saves
    /// (`save_media`, `save_media_rendition`), `delete_media` and
    /// `restore_from_trash`: closed, they wait inside the mock.
    pub fn calls(&self) -> GalleryHold {
        self.calls.clone()
    }

    /// The user declines the system dialog of the next `delete_media`:
    /// every id it names is refused, retryable, and stays in the gallery.
    pub fn decline_next_delete(&mut self) {
        self.declines_delete = true;
    }

    /// The user declines the system dialog of the next
    /// `restore_from_trash`: every id fails, retryable, and stays in the
    /// trash.
    pub fn decline_next_restore(&mut self) {
        self.declines_restore = true;
    }

    /// The next save (`save_media`, `save_media_rendition`) fails with
    /// `error` and saves nothing – one that may pass
    /// ([`MediaLibraryError::SaveFailed`]) or one that lasts
    /// ([`MediaLibraryError::NoSpace`]).
    pub fn fail_next_save(&mut self, error: MediaLibraryError) {
        self.next_save_failure = Some(error);
    }

    /// The next save (`save_media`, `save_media_rendition`) lands, and the
    /// gallery does not answer with the asset ([`SavedMedia::Unread`]).
    pub fn leave_next_save_unread(&mut self, unread: UnreadSave) {
        self.next_save_unread = Some(unread);
    }

    /// Every save fails with `error` until [`Self::clear_failures`]: the
    /// storage stays full.
    pub fn fail_saves(&mut self, error: MediaLibraryError) {
        self.failing_saves = Some(error);
    }

    /// Every read of an item's bytes – `get_media_data`,
    /// `download_original`, `get_media_rendition`, `get_media_thumbnail` –
    /// fails with `error` until [`Self::clear_failures`], like a gallery
    /// that cannot open its files ([`MediaLibraryError::ReadFailed`]) or
    /// may not ([`MediaLibraryError::PermissionDenied`]). The listings and
    /// the saves are not touched, and nothing is downloaded from iCloud.
    pub fn fail_reads(&mut self, error: MediaLibraryError) {
        self.failing_reads = Some(error);
    }

    /// From now on the saves wait inside the mock ([`GalleryHold::hold_saves`]).
    pub fn hold_saves(&self) {
        self.calls.hold_saves();
    }

    /// The waiting saves, and every later one, return. A test that let the
    /// app have the mock lets them go by the gate it took before
    /// ([`Self::calls`], [`GalleryHold::release_saves`]): a save waiting in
    /// the gate holds the mock.
    pub fn release_saves(&self) {
        self.calls.release_saves();
    }

    /// No planned failure or declined dialog is left.
    pub fn clear_failures(&mut self) {
        self.next_save_failure = None;
        self.failing_saves = None;
        self.failing_reads = None;
        self.declines_delete = false;
        self.declines_restore = false;
    }

    /// Simulates Android API 30+: a deleted asset can be restored from the
    /// OS trash in the app ([`MediaLibraryEffects::restore_from_trash`]).
    pub fn with_in_app_trash_restore(mut self) -> Self {
        self.in_app_trash_restore = true;
        self
    }

    /// Whether `id` lies in the OS trash.
    pub fn is_in_trash(&self, id: &PlatformId) -> bool {
        self.trash.contains_key(id)
    }

    /// The save's planned failure, if one is due; a one-time one is used up.
    /// The error a read of an item's bytes fails with now, if a test set
    /// one ([`Self::fail_reads`]).
    fn planned_read_failure(&self) -> Result<(), MediaLibraryError> {
        self.failing_reads.clone().map_or(Ok(()), Err)
    }

    fn planned_save_failure(&mut self) -> Option<MediaLibraryError> {
        self.next_save_failure
            .take()
            .or_else(|| self.failing_saves.clone())
    }

    /// What a save answers of the asset it left in the gallery.
    fn answer_of(&mut self, asset: MediaAsset) -> SavedMedia {
        let unread = |platform_id| SavedMedia::Unread {
            platform_id,
            reason: "the saved asset is not read back".to_string(),
        };
        match self.next_save_unread.take() {
            None => SavedMedia::Asset(asset),
            Some(UnreadSave::Named) => unread(Some(asset.platform_id)),
            Some(UnreadSave::Unnamed) => unread(None),
        }
    }

    /// Seeds a pre-existing asset. Integration tests use this to simulate
    /// photos already present in the device gallery before import runs.
    pub fn preload_asset(&mut self, asset: MediaAsset, data: Vec<u8>) {
        self.data_by_platform_id
            .insert(asset.platform_id.clone(), data);
        self.assets.push(asset);
    }

    /// The user deleted `id` in the gallery app, outside this app: its
    /// bytes and its listing are gone.
    pub fn delete_outside_app(&mut self, id: &PlatformId) {
        self.data_by_platform_id.remove(id);
        self.assets.retain(|asset| asset.platform_id != *id);
    }

    /// Simulates a fresh install: the OS has not asked for gallery access
    /// yet; `request_permission` grants it.
    pub fn permission_not_determined(&mut self) {
        self.permission_state = MediaLibraryPermissionState::NotDetermined;
    }

    /// Simulates a user who gave gallery access – at the OS's question or in
    /// the system's settings, after [`Self::permission_denied`]. The state a
    /// new mock starts in.
    pub fn permission_authorized(&mut self) {
        self.permission_state = MediaLibraryPermissionState::Authorized;
    }

    /// Simulates a user who refused gallery access: the OS does not ask a
    /// second time, so `request_permission` answers denied too – only the
    /// user changes that, in the system's settings.
    pub fn permission_denied(&mut self) {
        self.permission_state = MediaLibraryPermissionState::Denied;
    }

    /// Simulates a trash-less device (Android < API 30): deletions are
    /// permanent, only circle recovery applies.
    pub fn without_os_trash(mut self) -> Self {
        self.has_os_trash = false;
        self
    }

    /// What this simulated device can show (an old Android: no HEIC, no
    /// HEVC, no Live Photos).
    pub fn set_decode_capabilities(&mut self, decodes: DecodeCapabilities) {
        self.decodes = decodes;
    }

    /// Seeds a Live Photo: the still as the asset, plus its paired video.
    pub fn preload_live_photo(&mut self, asset: MediaAsset, still: Vec<u8>, paired_video: Vec<u8>) {
        self.paired_videos
            .insert(asset.platform_id.clone(), paired_video);
        self.preload_asset(asset, still);
    }

    /// Seeds a video the mock treats as HEVC-encoded.
    pub fn preload_hevc_video(&mut self, asset: MediaAsset, data: Vec<u8>) {
        self.hevc_videos.insert(asset.platform_id.clone());
        self.preload_asset(asset, data);
    }

    /// The paired video saved with the asset `id`, if it was saved as a
    /// Live Photo.
    pub fn paired_video_of(&self, id: &PlatformId) -> Option<&Vec<u8>> {
        self.paired_videos.get(id)
    }

    /// Moves the original of `id` to iCloud (what "Optimize iPhone
    /// Storage" does): reads fail until it is downloaded.
    pub fn move_to_icloud(&mut self, id: &PlatformId) {
        self.in_icloud.insert(id.clone());
    }

    /// Whether downloads from iCloud can reach it.
    pub fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
    }

    /// Every thumbnail asked for so far, in order.
    pub fn thumbnail_requests(&self) -> &[PlatformId] {
        &self.thumbnail_requests
    }

    /// The bytes saved under `id`.
    pub fn data_of(&self, id: &PlatformId) -> Option<&Vec<u8>> {
        self.data_by_platform_id.get(id)
    }

    fn asset(&self, id: &PlatformId) -> Option<&MediaAsset> {
        self.assets.iter().find(|asset| asset.platform_id == *id)
    }

    fn save_asset(
        &mut self,
        file_name: String,
        mime_type: MediaMimeType,
        data: Vec<u8>,
    ) -> MediaAsset {
        self.counter += 1;
        let platform_id = PlatformId::try_new(format!("mock-photo-{}", self.counter))
            .expect("mock PlatformId is always valid");
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let asset = MediaAsset {
            platform_id: platform_id.clone(),
            uri: format!("mock://{}", platform_id.as_str()),
            file_name,
            mime_type,
            // Mock-saved photo: capture and modification coincide.
            taken_at_ms: Some(now_ms),
            modified_at_ms: now_ms,
            width: 0,
            height: 0,
            size_bytes: data.len() as u64,
            duration_ms: None,
        };
        self.data_by_platform_id.insert(platform_id, data);
        self.assets.push(asset.clone());
        asset
    }
}

fn converted(bytes: Vec<u8>) -> Vec<u8> {
    [MOCK_CONVERTED_MARKER, bytes.as_slice()].concat()
}

impl Default for MockMediaLibrary {
    fn default() -> Self {
        Self {
            calls: GalleryHold::default(),
            assets: Vec::new(),
            data_by_platform_id: HashMap::new(),
            counter: 0,
            permission_state: MediaLibraryPermissionState::Authorized,
            has_os_trash: true,
            decodes: DecodeCapabilities::EVERYTHING,
            paired_videos: HashMap::new(),
            hevc_videos: HashSet::new(),
            thumbnail_requests: Vec::new(),
            in_icloud: HashSet::new(),
            offline: false,
            trash: HashMap::new(),
            in_app_trash_restore: false,
            declines_delete: false,
            declines_restore: false,
            next_save_failure: None,
            failing_saves: None,
            next_save_unread: None,
            failing_reads: None,
        }
    }
}

impl MediaLibraryEffects for MockMediaLibrary {
    fn permission_status(&mut self) -> Result<MediaLibraryPermissionState, MediaLibraryError> {
        Ok(self.permission_state)
    }

    fn request_permission(&mut self) -> Result<MediaLibraryPermissionState, MediaLibraryError> {
        if self.permission_state != MediaLibraryPermissionState::Denied {
            self.permission_state = MediaLibraryPermissionState::Authorized;
        }
        Ok(self.permission_state)
    }

    fn request_additional_access(&mut self) -> Result<(), MediaLibraryError> {
        self.permission_state = MediaLibraryPermissionState::Authorized;
        Ok(())
    }

    fn open_settings(&mut self) -> Result<(), MediaLibraryError> {
        Ok(())
    }

    fn has_os_trash(&mut self) -> Result<bool, MediaLibraryError> {
        Ok(self.has_os_trash)
    }

    fn list_media_since(
        &mut self,
        since_epoch_ms: i64,
    ) -> Result<Vec<MediaAsset>, MediaLibraryError> {
        self.calls.wait(Held::Call);
        // Filter and sort by modification — matches the native side, which
        // gates `list_media_since` on `DATE_MODIFIED` / `modificationDate`.
        let mut filtered: Vec<MediaAsset> = self
            .assets
            .iter()
            .filter(|asset| asset.modified_at_ms >= since_epoch_ms)
            .cloned()
            .collect();
        filtered.sort_by_key(|asset| std::cmp::Reverse(asset.modified_at_ms));
        Ok(filtered)
    }

    fn list_media_changes_since(
        &mut self,
        since_epoch_ms: i64,
        known: Vec<PlatformId>,
    ) -> Result<MediaChanges, MediaLibraryError> {
        let assets = self.list_media_since(since_epoch_ms)?;
        let gone = known
            .into_iter()
            .filter(|id| self.asset(id).is_none())
            .collect();
        Ok(MediaChanges { assets, gone })
    }

    fn get_media_data(&mut self, id: PlatformId) -> Result<Vec<u8>, MediaLibraryError> {
        self.calls.wait(Held::Call);
        self.planned_read_failure()?;
        if self.in_icloud.contains(&id) {
            return Err(MediaLibraryError::OriginalInCloud);
        }
        self.data_by_platform_id
            .get(&id)
            .cloned()
            .ok_or_else(|| MediaLibraryError::NotFound(id.into_inner()))
    }

    fn download_original(&mut self, id: PlatformId) -> Result<Vec<u8>, MediaLibraryError> {
        self.calls.wait(Held::Call);
        self.planned_read_failure()?;
        if self.in_icloud.contains(&id) && self.offline {
            return Err(MediaLibraryError::ReadFailed("offline".to_string()));
        }
        self.in_icloud.remove(&id);
        self.get_media_data(id)
    }

    fn decode_capabilities(&mut self) -> Result<DecodeCapabilities, MediaLibraryError> {
        Ok(self.decodes)
    }

    /// The platform mechanics, simulated: a HEIC/HEIF still for a receiver
    /// without HEIC becomes a (marked) JPEG, an HEVC video for one without
    /// HEVC a (marked) MP4; a Live Photo's paired video rides along only
    /// to a receiver that shows Live Photos.
    fn get_media_rendition(
        &mut self,
        id: PlatformId,
        request: RenditionRequest,
    ) -> Result<MediaRendition, MediaLibraryError> {
        self.calls.wait(Held::Call);
        let bytes = self.get_media_data(id.clone())?;
        let mime_type = self
            .asset(&id)
            .map_or(MediaMimeType::Unknown, |asset| asset.mime_type);
        let receiver = request.receiver;
        let primary = match mime_type {
            MediaMimeType::Image(MediaImageType::Heic | MediaImageType::Heif) if !receiver.heic => {
                MediaResource {
                    mime_type: MediaMimeType::Image(MediaImageType::Jpeg),
                    bytes: converted(bytes),
                }
            }
            MediaMimeType::Video(_) if self.hevc_videos.contains(&id) && !receiver.hevc => {
                MediaResource {
                    mime_type: MediaMimeType::Video(MediaVideoType::Mp4),
                    bytes: converted(bytes),
                }
            }
            _ => MediaResource { mime_type, bytes },
        };
        let paired_video = self
            .paired_videos
            .get(&id)
            .filter(|_| receiver.live_photo)
            .map(|video| MediaResource {
                mime_type: MediaMimeType::Video(MediaVideoType::Quicktime),
                bytes: video.clone(),
            });
        Ok(MediaRendition {
            primary,
            paired_video,
        })
    }

    fn save_media_rendition(
        &mut self,
        file_name: String,
        rendition: MediaRendition,
        _album: Option<String>,
    ) -> Result<SavedMedia, MediaLibraryError> {
        self.calls.wait(Held::Save);
        if let Some(error) = self.planned_save_failure() {
            return Err(error);
        }
        let asset = self.save_asset(
            file_name,
            rendition.primary.mime_type,
            rendition.primary.bytes,
        );
        if let Some(video) = rendition.paired_video {
            self.paired_videos
                .insert(asset.platform_id.clone(), video.bytes);
        }
        Ok(self.answer_of(asset))
    }

    fn get_media_thumbnail(
        &mut self,
        id: PlatformId,
        _width: u32,
        _height: u32,
    ) -> Result<Vec<u8>, MediaLibraryError> {
        self.calls.wait(Held::Call);
        self.planned_read_failure()?;
        self.thumbnail_requests.push(id.clone());
        self.data_by_platform_id
            .get(&id)
            .cloned()
            .ok_or_else(|| MediaLibraryError::NotFound(id.into_inner()))
    }

    fn delete_media(
        &mut self,
        platform_ids: Vec<PlatformId>,
    ) -> Result<DeleteOutcome, MediaLibraryError> {
        self.calls.wait(Held::Call);
        if std::mem::take(&mut self.declines_delete) {
            return Ok(DeleteOutcome {
                deleted: Vec::new(),
                refused: platform_ids
                    .into_iter()
                    .map(|platform_id| DeleteRefusal {
                        platform_id,
                        kind: DeleteRefusalKind::Retryable,
                        detail: DECLINED.to_string(),
                    })
                    .collect(),
            });
        }
        let to_remove: HashSet<PlatformId> = platform_ids.iter().cloned().collect();
        let (removed, kept): (Vec<MediaAsset>, Vec<MediaAsset>) = std::mem::take(&mut self.assets)
            .into_iter()
            .partition(|asset| to_remove.contains(&asset.platform_id));
        self.assets = kept;
        for asset in removed {
            let data = self
                .data_by_platform_id
                .remove(&asset.platform_id)
                .unwrap_or_default();
            if self.has_os_trash {
                self.trash.insert(asset.platform_id.clone(), (asset, data));
            }
        }
        self.data_by_platform_id
            .retain(|id, _| !to_remove.contains(id));
        Ok(DeleteOutcome {
            deleted: platform_ids,
            refused: Vec::new(),
        })
    }

    fn supports_in_app_trash_restore(&mut self) -> Result<bool, MediaLibraryError> {
        Ok(self.in_app_trash_restore && self.has_os_trash)
    }

    /// Back from the trash under its id what a delete put there; an id the
    /// trash does not hold is gone for good.
    fn restore_from_trash(
        &mut self,
        ids: Vec<PlatformId>,
    ) -> Result<TrashRestoreOutcome, MediaLibraryError> {
        self.calls.wait(Held::Call);
        if std::mem::take(&mut self.declines_restore) {
            return Ok(TrashRestoreOutcome {
                restored: Vec::new(),
                failed: ids
                    .into_iter()
                    .map(|platform_id| TrashRestoreFailure {
                        platform_id,
                        kind: TrashRestoreFailureKind::Retryable,
                        detail: DECLINED.to_string(),
                    })
                    .collect(),
            });
        }
        let mut outcome = TrashRestoreOutcome {
            restored: Vec::new(),
            failed: Vec::new(),
        };
        for platform_id in ids {
            match self.trash.remove(&platform_id) {
                Some((asset, data)) => {
                    self.preload_asset(asset, data);
                    outcome.restored.push(platform_id);
                }
                None => outcome.failed.push(TrashRestoreFailure {
                    platform_id,
                    kind: TrashRestoreFailureKind::Gone,
                    detail: "not in the trash".to_string(),
                }),
            }
        }
        Ok(outcome)
    }

    fn save_media(
        &mut self,
        file_name: String,
        data: Vec<u8>,
        _album: Option<String>,
    ) -> Result<SavedMedia, MediaLibraryError> {
        self.calls.wait(Held::Save);
        if let Some(error) = self.planned_save_failure() {
            return Err(error);
        }
        let asset = self.save_asset(file_name, MediaMimeType::Image(MediaImageType::Jpeg), data);
        Ok(self.answer_of(asset))
    }
}

/// Answers the gallery permission prompt as a test set it (`Dismissed` by
/// default) and counts the asks.
#[derive(Debug)]
pub struct MockMediaLibraryPrompts {
    answer: std::sync::Mutex<GalleryPermissionPromptAnswer>,
    asked: std::sync::atomic::AtomicUsize,
}

impl Default for MockMediaLibraryPrompts {
    fn default() -> Self {
        Self {
            answer: std::sync::Mutex::new(GalleryPermissionPromptAnswer::Dismissed),
            asked: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl MockMediaLibraryPrompts {
    /// What the next asks are answered with.
    pub fn answer_with(&self, answer: GalleryPermissionPromptAnswer) {
        if let Ok(mut current) = self.answer.lock() {
            *current = answer;
        }
    }

    /// How often the domain asked.
    pub fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl MediaLibraryPrompts for MockMediaLibraryPrompts {
    fn ask_for_gallery_permission_settings(
        &self,
    ) -> Result<GalleryPermissionPromptAnswer, MediaLibraryError> {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self
            .answer
            .lock()
            .map(|answer| *answer)
            .unwrap_or(GalleryPermissionPromptAnswer::Dismissed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a test closes the gallery's gate before the mock is handed
    // on: reading an item's bytes waits inside the gallery – the test sees
    // it waiting, no sleep; the gate opened, the call returns and nothing
    // waits any more.
    #[test]
    fn a_held_gallery_call_waits_until_the_gate_opens() {
        let mut gallery = MockMediaLibrary::default();
        let calls = gallery.calls();
        calls.hold();
        let reading = std::thread::spawn(move || {
            gallery.get_media_data(PlatformId {
                id: "missing".to_string(),
            })
        });
        assert!(calls.wait_for_call(std::time::Duration::from_secs(1)));
        assert_eq!(calls.waiting(), 1);
        assert!(!reading.is_finished(), "the read is held");
        calls.release();
        assert!(reading.join().expect("no panic").is_err());
        assert_eq!(calls.waiting(), 0);
        assert!(!calls.wait_for_call(std::time::Duration::from_millis(20)));
    }

    fn id(id: &str) -> PlatformId {
        PlatformId { id: id.to_string() }
    }

    // Scenario: a test holds the gallery while the app lists, deletes and
    // restores – each call waits inside the mock, the test sees it waiting
    // and lets it go; nothing returned before the release.
    #[test]
    fn a_listing_a_delete_and_a_restore_wait_in_the_gate() {
        let mut gallery = MockMediaLibrary::default();
        gallery.preload_asset(photo("p", 10), vec![1]);
        let calls = gallery.calls();
        let held = |gallery: MockMediaLibrary, call: fn(&mut MockMediaLibrary) -> bool| {
            calls.hold();
            let app = std::thread::spawn(move || {
                let mut gallery = gallery;
                let answered = call(&mut gallery);
                (gallery, answered)
            });
            assert!(calls.wait_for_call(std::time::Duration::from_secs(1)));
            assert!(!app.is_finished(), "the call is held");
            calls.release();
            let (gallery, answered) = app.join().expect("no panic");
            assert!(answered);
            gallery
        };
        let gallery = held(gallery, |gallery| {
            gallery.list_media_since(0) == Ok(vec![photo("p", 10)])
        });
        let gallery = held(gallery, |gallery| {
            gallery.delete_media(vec![id("p")]).map(|out| out.deleted) == Ok(vec![id("p")])
        });
        held(gallery, |gallery| {
            gallery
                .restore_from_trash(vec![id("p")])
                .map(|out| out.restored)
                == Ok(vec![id("p")])
        });
    }

    // Scenario: the user declines the OS dialog of a delete: the photos are
    // refused, retryable, and still in the gallery; the next delete goes
    // through – into the OS trash. The user declines the restore's dialog:
    // the photo stays in the trash; restored then, it is back under its
    // id; one never trashed is gone for good.
    #[test]
    fn the_user_declines_a_delete_and_a_restore() {
        let mut gallery = MockMediaLibrary::default().with_in_app_trash_restore();
        gallery.preload_asset(photo("p", 10), vec![1]);
        assert_eq!(gallery.supports_in_app_trash_restore(), Ok(true));

        gallery.decline_next_delete();
        let declined = gallery.delete_media(vec![id("p")]).expect("answered");
        assert!(declined.deleted.is_empty());
        assert!(matches!(
            declined.refused.as_slice(),
            [DeleteRefusal {
                kind: DeleteRefusalKind::Retryable,
                ..
            }]
        ));
        assert_eq!(gallery.list_media_since(0).map(|a| a.len()), Ok(1));

        let deleted = gallery.delete_media(vec![id("p")]).expect("answered");
        assert_eq!(deleted.deleted, [id("p")]);
        assert!(gallery.is_in_trash(&id("p")));
        assert_eq!(gallery.list_media_since(0).map(|a| a.len()), Ok(0));

        gallery.decline_next_restore();
        let declined = gallery.restore_from_trash(vec![id("p")]).expect("answered");
        assert!(declined.restored.is_empty());
        assert_eq!(declined.failed[0].kind, TrashRestoreFailureKind::Retryable);
        assert!(gallery.is_in_trash(&id("p")));

        let restored = gallery
            .restore_from_trash(vec![id("p"), id("never")])
            .expect("answered");
        assert_eq!(restored.restored, [id("p")]);
        assert_eq!(restored.failed[0].platform_id, id("never"));
        assert_eq!(restored.failed[0].kind, TrashRestoreFailureKind::Gone);
        assert_eq!(gallery.get_media_data(id("p")), Ok(vec![1]));
    }

    // Scenario: a save interrupted once fails, passing, and the next one
    // lands; a full storage fails every save, lasting, until it is freed.
    // A failed save leaves nothing in the gallery.
    #[test]
    fn a_save_fails_once_passing_or_for_as_long_as_the_disk_is_full() {
        let mut gallery = MockMediaLibrary::default();
        gallery.fail_next_save(MediaLibraryError::SaveFailed("interrupted".to_string()));
        let interrupted = gallery.save_media("a.jpg".to_string(), vec![1], None);
        assert!(interrupted.is_err_and(|error| !error.is_lasting()));
        assert!(
            gallery
                .save_media("a.jpg".to_string(), vec![1], None)
                .is_ok()
        );

        gallery.fail_saves(MediaLibraryError::NoSpace("full".to_string()));
        for _ in 0..2 {
            let full = gallery.save_media_rendition(
                "b.jpg".to_string(),
                MediaRendition::single(MediaResource {
                    mime_type: MediaMimeType::Image(MediaImageType::Jpeg),
                    bytes: vec![2],
                }),
                None,
            );
            assert!(full.is_err_and(|error| error.is_lasting()));
        }
        assert_eq!(gallery.list_media_since(0).map(|a| a.len()), Ok(1));
        gallery.clear_failures();
        assert!(
            gallery
                .save_media("b.jpg".to_string(), vec![2], None)
                .is_ok()
        );
    }

    // Scenario: a save lands, and the gallery does not answer with the asset
    // – as iOS does to an app that may only add, which knows the new photo's
    // id, or a system whose answer is unreadable, which does not. The photo
    // is in the gallery once, the next listing has it, and the next save is
    // answered as usual.
    #[test]
    fn a_save_lands_and_is_not_read_back() {
        for (unread, named) in [(UnreadSave::Named, true), (UnreadSave::Unnamed, false)] {
            let mut gallery = MockMediaLibrary::default();
            gallery.leave_next_save_unread(unread);
            let saved = gallery.save_media("a.jpg".to_string(), vec![1], None);
            let listed = gallery.list_media_since(0).expect("listed");
            assert_eq!(listed.len(), 1);
            let expected = named.then(|| listed[0].platform_id.clone());
            assert!(
                matches!(
                    &saved,
                    Ok(SavedMedia::Unread { platform_id, .. }) if *platform_id == expected
                ),
                "{saved:?}"
            );
            assert!(matches!(
                gallery.save_media("b.jpg".to_string(), vec![2], None),
                Ok(SavedMedia::Asset(_))
            ));
        }
    }

    // Scenario: the gallery's access as the OS holds it. A fresh install:
    // not asked yet, and the request grants it. A user who refused: denied,
    // and a request stays denied – the OS does not ask twice. The user
    // gives it in the settings: authorized.
    #[test]
    fn the_access_is_not_asked_for_yet_denied_or_given_on_request() {
        let mut gallery = MockMediaLibrary::default();
        assert_eq!(
            gallery.permission_status(),
            Ok(MediaLibraryPermissionState::Authorized)
        );
        gallery.permission_not_determined();
        assert_eq!(
            gallery.permission_status(),
            Ok(MediaLibraryPermissionState::NotDetermined)
        );
        assert_eq!(
            gallery.request_permission(),
            Ok(MediaLibraryPermissionState::Authorized)
        );

        gallery.permission_denied();
        assert_eq!(
            gallery.permission_status(),
            Ok(MediaLibraryPermissionState::Denied)
        );
        assert_eq!(
            gallery.request_permission(),
            Ok(MediaLibraryPermissionState::Denied)
        );
        assert_eq!(
            gallery.permission_status(),
            Ok(MediaLibraryPermissionState::Denied)
        );

        gallery.permission_authorized();
        assert_eq!(
            gallery.permission_status(),
            Ok(MediaLibraryPermissionState::Authorized)
        );
    }

    // Scenario: the gallery cannot open its files. Every read of an
    // item's bytes – its data, its original from iCloud, its rendition, its
    // thumbnail – fails with the error the test named; the photo is still
    // listed and a save still lands. Cleared, the reads work.
    #[test]
    fn reads_fail_on_request_and_listings_and_saves_go_on() {
        let mut gallery = MockMediaLibrary::default();
        gallery.preload_asset(photo("a", 1), vec![1, 2, 3]);
        gallery.fail_reads(MediaLibraryError::ReadFailed("unreadable".to_string()));
        let failed = MediaLibraryError::ReadFailed("unreadable".to_string());
        for _ in 0..2 {
            assert_eq!(gallery.get_media_data(id("a")), Err(failed.clone()));
            assert_eq!(gallery.download_original(id("a")), Err(failed.clone()));
            assert_eq!(
                gallery
                    .get_media_rendition(
                        id("a"),
                        RenditionRequest {
                            receiver: DecodeCapabilities::EVERYTHING,
                        },
                    )
                    .err(),
                Some(failed.clone())
            );
            assert_eq!(
                gallery.get_media_thumbnail(id("a"), 8, 8),
                Err(failed.clone())
            );
        }
        assert!(
            gallery.thumbnail_requests().is_empty(),
            "no thumbnail was made"
        );
        assert_eq!(
            gallery.list_media_since(0).map(|listed| listed.len()),
            Ok(1)
        );
        assert!(
            gallery
                .save_media("b.jpg".to_string(), vec![4], None)
                .is_ok()
        );

        gallery.clear_failures();
        assert_eq!(gallery.get_media_data(id("a")), Ok(vec![1, 2, 3]));
        assert_eq!(
            gallery.get_media_thumbnail(id("a"), 8, 8),
            Ok(vec![1, 2, 3])
        );
    }

    // Scenario: the gallery takes its time over a photo. With the saves
    // held, a save waits inside the gallery – the test sees it waiting, no
    // sleep, and nothing is saved yet – while a read of another photo
    // returns at once. Let go by the gate's handle, the save lands; a later
    // save does not wait.
    #[test]
    fn held_saves_wait_while_the_reads_go_on() {
        let within = std::time::Duration::from_secs(5);
        let mut gallery = MockMediaLibrary::default();
        gallery.preload_asset(photo("a", 1), vec![1]);
        let calls = gallery.calls();
        gallery.hold_saves();
        assert_eq!(
            gallery.get_media_data(id("a")),
            Ok(vec![1]),
            "a read is not held"
        );
        let gallery = std::sync::Mutex::new(gallery);
        std::thread::scope(|scope| {
            let saving = scope.spawn(|| {
                gallery
                    .lock()
                    .expect("the gallery")
                    .save_media("b.jpg".to_string(), vec![2], None)
            });
            assert!(calls.wait_for_call(within), "the save waits");
            assert_eq!(calls.waiting(), 1);
            assert!(!saving.is_finished(), "the save is held");
            // the save holds the mock: only the handle lets it go
            calls.release_saves();
            assert!(saving.join().expect("no panic").is_ok());
        });
        assert_eq!(calls.waiting(), 0);
        let mut gallery = gallery.into_inner().expect("the gallery");
        assert_eq!(
            gallery.list_media_since(0).map(|listed| listed.len()),
            Ok(2)
        );
        assert!(
            gallery
                .save_media("c.jpg".to_string(), vec![3], None)
                .is_ok()
        );
    }

    // Scenario: every call is held and the saves too; the saves let go, a
    // save still waits – every call is held –, until the gate opens.
    #[test]
    fn a_save_waits_while_either_hold_stands() {
        let within = std::time::Duration::from_secs(5);
        let mut gallery = MockMediaLibrary::default();
        let calls = gallery.calls();
        calls.hold();
        gallery.hold_saves();
        gallery.release_saves();
        let saving =
            std::thread::spawn(move || gallery.save_media("a.jpg".to_string(), vec![1], None));
        assert!(
            calls.wait_for_call(within),
            "the save waits: every call is held"
        );
        assert!(!saving.is_finished());
        calls.release();
        assert!(saving.join().expect("no panic").is_ok());
    }

    fn photo(id: &str, modified_at_ms: i64) -> MediaAsset {
        MediaAsset {
            platform_id: PlatformId { id: id.to_string() },
            uri: format!("mock://{id}"),
            file_name: format!("{id}.jpg"),
            mime_type: MediaMimeType::Image(MediaImageType::Jpeg),
            taken_at_ms: Some(modified_at_ms),
            modified_at_ms,
            width: 1,
            height: 1,
            size_bytes: 1,
            duration_ms: None,
        }
    }

    // Scenario: the app holds three photos; the user deletes one in the
    // gallery app and a new one arrives. The next listing names the new
    // photo and, of the three the app named, the deleted one – also one
    // older than the listing's window; the ones still there are not named.
    #[test]
    fn a_listing_names_the_known_photos_deleted_outside_the_app() {
        let mut gallery = MockMediaLibrary::default();
        for (id, modified) in [("old", 100), ("kept", 2_000), ("deleted", 3_000)] {
            gallery.preload_asset(photo(id, modified), vec![1]);
        }
        let known: Vec<PlatformId> = ["old", "kept", "deleted"]
            .into_iter()
            .map(|id| PlatformId { id: id.to_string() })
            .collect();
        gallery.delete_outside_app(&known[2]);
        gallery.delete_outside_app(&known[0]);
        gallery.preload_asset(photo("new", 5_000), vec![2]);

        let changes = gallery
            .list_media_changes_since(1_000, known)
            .expect("listed");

        assert_eq!(
            changes
                .assets
                .iter()
                .map(|asset| asset.platform_id.as_str())
                .collect::<Vec<_>>(),
            ["new", "kept"]
        );
        assert_eq!(
            changes
                .gone
                .iter()
                .map(PlatformId::as_str)
                .collect::<Vec<_>>(),
            ["old", "deleted"]
        );
    }
}
