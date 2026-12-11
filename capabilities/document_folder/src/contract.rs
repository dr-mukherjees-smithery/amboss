use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A path inside the folder, `/`-separated: `Ideas.md`,
/// `Deleted/Ideas.md`, `Ideas.art/3.svg`. The empty path is the folder
/// itself ([`FolderPath::root`]). Valid: no leading `/`, no empty, `.` or
/// `..` segment. Build one with [`FolderPath::try_new`]; the field is public
/// for a generated persistence to rebuild a stored path.
///
/// Two paths are compared as their texts. Where the file system takes a
/// name in either Unicode form for one file (Apple platforms), the folder
/// hands names out composed (NFC): a caller that names its files composed
/// is told of them under the names it gave.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FolderPath(pub String);

impl FolderPath {
    pub fn try_new(path: impl Into<String>) -> Result<Self, DocumentFolderError> {
        let path = path.into();
        if path.is_empty() {
            return Ok(Self(path));
        }
        if path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
        {
            return Err(DocumentFolderError::InvalidPath {
                reason: format!("'{path}' is no path inside the folder"),
            });
        }
        Ok(Self(path))
    }

    /// The folder itself.
    pub fn root() -> Self {
        Self(String::new())
    }

    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The last segment: `3.svg` of `Ideas.art/3.svg`; empty for
    /// the folder itself.
    pub fn name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or_default()
    }

    /// The folder the path lies in: `Ideas.art` of `Ideas.art/3.svg`,
    /// the root for `Ideas.md`; none for the root.
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        Some(Self(
            self.0
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_string())
                .unwrap_or_default(),
        ))
    }

    /// `name` inside this folder.
    pub fn join(&self, name: &str) -> Result<Self, DocumentFolderError> {
        if self.is_root() {
            Self::try_new(name)
        } else {
            Self::try_new(format!("{}/{name}", self.0))
        }
    }

    /// Whether `self` lies inside `folder` (at any depth); the root holds
    /// every path but itself.
    pub fn is_inside(&self, folder: &FolderPath) -> bool {
        if folder.is_root() {
            return !self.is_root();
        }
        self.0
            .strip_prefix(folder.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

impl std::fmt::Display for FolderPath {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Which folder the capability is built for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FolderChoice {
    /// The platform's folder for the app's documents: on Apple platforms
    /// the iCloud container's `Documents/` while iCloud Drive is on, else
    /// the app's local Documents; on Android the app's own external files
    /// folder.
    Default,
    /// A folder by its absolute path.
    At(String),
    /// A folder the user picked (Android's Storage Access Framework): its
    /// tree URI.
    Picked(String),
}

/// Where the opened folder lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FolderLocation {
    /// The iCloud container: synced with the user's other devices, shown
    /// in Files and iCloud Drive.
    ICloud,
    /// A folder of this device.
    Local,
    /// A folder the user picked; its provider may sync it.
    Picked,
}

/// What opening the folder tells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderInfo {
    pub location: FolderLocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum EntryKind {
    File,
    Folder,
}

/// An entry directly in a folder. iCloud's placeholder of a file this
/// device has not downloaded (`.Ideas.md.icloud`) is the file's entry, not
/// downloaded; hidden entries (a name starting with `.`) are left out.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FolderEntry {
    pub path: FolderPath,
    pub kind: EntryKind,
    /// False while iCloud has the file but this device has not downloaded
    /// it; reading it downloads it.
    pub is_downloaded: bool,
    /// iCloud keeps versions of the file other devices wrote while this one
    /// wrote too ([`DocumentFolderEffects::conflict_versions`]).
    pub has_unresolved_conflicts: bool,
}

/// A version of a file another device wrote while this one wrote too;
/// iCloud keeps it beside the file until resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictVersion {
    pub bytes: Vec<u8>,
    /// When the version was written, epoch milliseconds; `None` if unknown.
    pub modified_ms: Option<i64>,
    /// The name of the device that wrote it; `None` if unknown.
    pub saving_device: Option<String>,
}

/// Whether a write may replace a file that is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WriteMode {
    /// The file's content is replaced, or the file made.
    Replace,
    /// Only a new file: one that is there (downloaded or not) is refused
    /// with [`DocumentFolderError::Exists`] and stays as it is.
    CreateNew,
}

/// What [`DocumentFolderEffects::write_if_unchanged`] found.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CheckedWrite {
    /// The file held what the caller expected: it holds the new bytes now.
    Written,
    /// The file held something else – another device's, another app's
    /// write since the caller read it: those bytes. The file is left as it
    /// is.
    Changed(Vec<u8>),
}

/// What [`DocumentFolderEffects::remove_if_unchanged`] found.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CheckedRemoval {
    /// The file held what the caller expected: it is gone now.
    Removed,
    /// The file held something else – another device's, another app's
    /// write since the caller read it: those bytes. The file is left as it
    /// is.
    Changed(Vec<u8>),
}

/// One change of [`DocumentFolderEffects::apply`]: a file or a folder (with
/// what it holds) moved or removed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FolderOp {
    /// Moves `from` to `to`, its folders made. Never replaces: a `to` that is
    /// there is refused with [`DocumentFolderError::Exists`]. A missing
    /// `from` is skipped when `missing_ok`, else `NotFound`.
    Move {
        from: FolderPath,
        to: FolderPath,
        missing_ok: bool,
    },
    /// Removes a file, or a folder with what it holds. A missing `path` is
    /// skipped when `missing_ok`, else `NotFound`.
    Remove { path: FolderPath, missing_ok: bool },
}

/// What the folder's watcher observed, reported the moment it lands
/// (`platform_events`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DocumentFolderEvent {
    /// An item changed, appeared, moved (its old and its new path, each
    /// reported) or gained a conflict version — another device through
    /// iCloud, another app, this app's own write coming back. A placeholder
    /// reports its file's path.
    Changed(FolderPath),
    /// Something changed that has no path inside the folder.
    FolderChanged,
}

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DocumentFolderError {
    /// The folder was not opened yet ([`DocumentFolderEffects::open`] first).
    #[error("the folder is not open")]
    NotOpen,
    #[error("{path} does not exist")]
    NotFound { path: String },
    /// A write ([`WriteMode::CreateNew`]) or a move found the target there.
    #[error("{path} exists")]
    Exists { path: String },
    /// The file coordinator refused the operation, for a reason that may
    /// pass.
    #[error("file coordination failed for {path}: {reason}")]
    Coordination { path: String, reason: String },
    /// The file system refused, for a reason that may pass – or one the
    /// platform does not tell as lasting ([`Self::Lasting`]).
    #[error("file operation failed for {path}: {reason}")]
    Io { path: String, reason: String },
    #[error("invalid path: {reason}")]
    InvalidPath { reason: String },
    /// [`DocumentFolderEffects::apply`] stopped: its first `done` ops ran,
    /// the next failed with `error`; the rest did not run.
    #[error("stopped after {done} changes: {error}")]
    Stopped {
        done: u32,
        error: Box<DocumentFolderError>,
    },
    /// The platform refused for a reason that lasts: the same call fails
    /// again until the user acts ([`LastingCause`]). An error the platform
    /// does not tell as lasting is `Io` or `Coordination`.
    #[error("{path} fails until the user acts – {cause}: {reason}")]
    Lasting {
        path: String,
        cause: LastingCause,
        reason: String,
    },
}

/// Why a failure lasts – what the user has to do before the same call can
/// work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LastingCause {
    /// The device's storage, or the user's iCloud, is full: `ENOSPC`,
    /// `EDQUOT`, `NSFileWriteOutOfSpaceError`, iCloud's quota
    /// (`NSUbiquitousFileNotUploadedDueToQuotaError`).
    NoSpace,
    /// The app may not read or write there – denied, or a picked folder's
    /// grant revoked: `EACCES`, `EPERM`, `NSFileWriteNoPermissionError`,
    /// `NSFileReadNoPermissionError`, Android's `SecurityException`.
    NoPermission,
    /// The folder lies on a volume mounted read-only: `EROFS`,
    /// `NSFileWriteVolumeReadOnlyError`.
    ReadOnly,
    /// The folder cannot be reached: a picked folder deleted, or its
    /// document provider uninstalled.
    FolderGone,
}

impl std::fmt::Display for LastingCause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NoSpace => "no space left",
            Self::NoPermission => "no permission",
            Self::ReadOnly => "read-only",
            Self::FolderGone => "the folder is gone",
        })
    }
}

/// What a failure means to a caller that would try the call again – a
/// job after a failed run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FailureKind {
    /// The folder's answer about the path – there is no such file, the name
    /// is taken, the path is no path: the same call answers the same until
    /// the folder changes. The caller decides what follows.
    Answer,
    /// May pass by itself – the coordinator timed out or was busy, the
    /// network, a provider or a download not answering: try again later.
    Passing,
    /// Fails until the user acts: no retry helps (an app's "cannot save").
    Lasting(LastingCause),
}

impl DocumentFolderError {
    /// What the failure means to a caller that would try again; a
    /// [`Self::Stopped`] run, what its failed op's error means.
    pub fn kind(&self) -> FailureKind {
        match self {
            Self::NotFound { .. } | Self::Exists { .. } | Self::InvalidPath { .. } => {
                FailureKind::Answer
            }
            Self::NotOpen | Self::Coordination { .. } | Self::Io { .. } => FailureKind::Passing,
            Self::Lasting { cause, .. } => FailureKind::Lasting(*cause),
            Self::Stopped { error, .. } => error.kind(),
        }
    }

    /// Whether the failure lasts until the user acts ([`FailureKind::Lasting`]).
    pub fn is_lasting(&self) -> bool {
        matches!(self.kind(), FailureKind::Lasting(_))
    }
}

/// A folder of files, read and written whole. Every call can block — on
/// the file coordinator, on an iCloud download, on a document provider —
/// so a command triggers these as follow-up effects and a settle command
/// takes the results.
pub trait DocumentFolderEffects {
    /// Opens the folder the capability was built for, making it when
    /// missing, and starts watching it: every change made elsewhere is a
    /// [`DocumentFolderEvent`].
    #[effect(write)]
    fn open(&self) -> Result<FolderInfo, DocumentFolderError>;

    /// The entries directly in `folder`, in no particular order; `NotFound`
    /// when there is no such folder.
    #[effect(read)]
    fn list(&self, folder: FolderPath) -> Result<Vec<FolderEntry>, DocumentFolderError>;

    /// The file's bytes; a file iCloud has not downloaded yet is downloaded
    /// first. `NotFound` when there is none.
    #[effect(read)]
    fn read(&self, path: FolderPath) -> Result<Vec<u8>, DocumentFolderError>;

    /// Writes the file whole, atomically, its folders made.
    #[effect(write)]
    fn write(
        &self,
        path: FolderPath,
        bytes: Vec<u8>,
        mode: WriteMode,
    ) -> Result<(), DocumentFolderError>;

    /// Writes the file whole, atomically where the platform can, only if it
    /// still holds `expected` – what the caller last read: `Written`, or
    /// `Changed` with what it holds instead (nothing written). On Apple
    /// platforms the read, the compare and the write are one file
    /// coordination, closed against every coordinated writer (iCloud, other
    /// apps). Elsewhere the bytes are written beside first and the file is
    /// read again just before it is replaced: a moment stays open, as no
    /// lock binds a sync client. A picked folder on Android (Storage Access
    /// Framework) has no rename over a file: it is written in place.
    /// `NotFound` when there is no file; nothing is made.
    #[effect(write)]
    fn write_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
        bytes: Vec<u8>,
    ) -> Result<CheckedWrite, DocumentFolderError>;

    /// Removes the file only if it still holds `expected` – what the caller
    /// last read: `Removed`, or `Changed` with what it holds instead
    /// (nothing removed). On Apple platforms the read, the compare and the
    /// removal are one file coordination, closed against every coordinated
    /// writer (iCloud, other apps); a file iCloud has not downloaded is not
    /// compared and stays (`Io`). Elsewhere the file is read and removed
    /// right after: a moment stays open, as no lock binds a sync client.
    /// `NotFound` when there is no file; a folder is never removed by this.
    #[effect(write)]
    fn remove_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
    ) -> Result<CheckedRemoval, DocumentFolderError>;

    /// The changes in order, each on its own (no transaction); stops at the
    /// first that fails ([`DocumentFolderError::Stopped`]).
    #[effect(write)]
    fn apply(&self, ops: Vec<FolderOp>) -> Result<(), DocumentFolderError>;

    /// The versions iCloud keeps from writes that crossed this device's;
    /// empty for a file without conflicts, and where there is no iCloud.
    #[effect(read)]
    fn conflict_versions(
        &self,
        path: FolderPath,
    ) -> Result<Vec<ConflictVersion>, DocumentFolderError>;

    /// The conflict versions were taken into the file: marked resolved and
    /// removed.
    #[effect(write)]
    fn resolve_conflicts(&self, path: FolderPath) -> Result<(), DocumentFolderError>;

    /// The folder's absolute path (a share sheet's file URL); for a picked
    /// folder its tree URI. Fast: the folder opened.
    #[effect(read)]
    fn folder_path(&self) -> Result<String, DocumentFolderError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a job whose run failed asks what the failure means. A
    // missing file, a taken name, a path that is none: the folder's answer.
    // The folder not open yet, the coordinator, a file system error not
    // told as lasting: may pass – try again later. Storage full, no
    // permission, read-only, the folder gone: lasts until the user acts.
    // A stopped run of changes means what its failed change means.
    #[test]
    fn a_failure_tells_whether_it_passes_or_lasts() {
        let path = || "Ideas.md".to_string();
        let answers = [
            DocumentFolderError::NotFound { path: path() },
            DocumentFolderError::Exists { path: path() },
            DocumentFolderError::InvalidPath { reason: path() },
        ];
        let passing = [
            DocumentFolderError::NotOpen,
            DocumentFolderError::Coordination {
                path: path(),
                reason: "timed out".to_string(),
            },
            DocumentFolderError::Io {
                path: path(),
                reason: "busy".to_string(),
            },
        ];
        for error in &answers {
            assert_eq!(error.kind(), FailureKind::Answer, "{error}");
        }
        for error in &passing {
            assert_eq!(error.kind(), FailureKind::Passing, "{error}");
            assert!(!error.is_lasting());
        }
        for cause in [
            LastingCause::NoSpace,
            LastingCause::NoPermission,
            LastingCause::ReadOnly,
            LastingCause::FolderGone,
        ] {
            let error = DocumentFolderError::Lasting {
                path: path(),
                cause,
                reason: "refused".to_string(),
            };
            assert_eq!(error.kind(), FailureKind::Lasting(cause));
            assert!(error.is_lasting());
            assert!(error.to_string().contains(&cause.to_string()));
        }
        let stopped = |error| DocumentFolderError::Stopped {
            done: 1,
            error: Box::new(error),
        };
        assert_eq!(
            stopped(DocumentFolderError::Lasting {
                path: path(),
                cause: LastingCause::ReadOnly,
                reason: String::new(),
            })
            .kind(),
            FailureKind::Lasting(LastingCause::ReadOnly)
        );
        assert_eq!(
            stopped(DocumentFolderError::Exists { path: path() }).kind(),
            FailureKind::Answer
        );
    }
}
