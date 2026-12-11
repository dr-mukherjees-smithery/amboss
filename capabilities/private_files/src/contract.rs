use amboss_generator::effect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrivateFilesError {
    #[error("private file not found: {0}")]
    NotFound(String),
    /// The file system refused, for a reason that may pass – or one not
    /// told as lasting.
    #[error("private file IO failed: {0}")]
    Io(String),
    /// The device's storage is full (`ENOSPC`, `EDQUOT`): no retry helps
    /// until the user frees space.
    #[error("no space left for the private file: {0}")]
    NoSpace(String),
    /// The app may not write in its folder (`EACCES`, `EPERM`, `EROFS`): no
    /// retry helps.
    #[error("the private files' folder cannot be written: {0}")]
    NoPermission(String),
}

/// Why a failure lasts – what the user has to do before the same call can
/// work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PrivateFilesLastingCause {
    /// The storage is full ([`PrivateFilesError::NoSpace`]).
    NoSpace,
    /// The folder may not be written ([`PrivateFilesError::NoPermission`]).
    NoPermission,
}

/// What a failure means to a caller that would try the call again – a job
/// after a failed run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PrivateFilesFailureKind {
    /// The capability's answer – no file under the key: the same call
    /// answers the same. The caller decides what follows.
    Answer,
    /// May pass by itself, or not told as lasting: try again later.
    Passing,
    /// Fails until the user acts: no retry helps.
    Lasting(PrivateFilesLastingCause),
}

impl PrivateFilesError {
    /// What the failure means to a caller that would try again.
    pub fn kind(&self) -> PrivateFilesFailureKind {
        match self {
            Self::NotFound(_) => PrivateFilesFailureKind::Answer,
            Self::Io(_) => PrivateFilesFailureKind::Passing,
            Self::NoSpace(_) => PrivateFilesFailureKind::Lasting(PrivateFilesLastingCause::NoSpace),
            Self::NoPermission(_) => {
                PrivateFilesFailureKind::Lasting(PrivateFilesLastingCause::NoPermission)
            }
        }
    }

    /// Whether the failure lasts until the user acts – a job stops trying
    /// instead of trying again later.
    pub fn is_lasting(&self) -> bool {
        matches!(self.kind(), PrivateFilesFailureKind::Lasting(_))
    }
}

/// The app's own files, by `key` (the domain's: a plain name of ASCII
/// letters, digits, `-` and `_`) – local, never synced, outside the
/// database, surviving a restart: what an app keeps for itself, apart from
/// the files it shares. A file is replaced whole, at once.
pub trait PrivateFilesEffects {
    /// The file `key` holds `bytes` from now on, whole: a kill while it is
    /// replaced leaves the file as it was before or as it is now, never a
    /// part of it.
    #[effect(write)]
    fn replace(&mut self, key: String, bytes: Vec<u8>) -> Result<(), PrivateFilesError>;

    /// The whole file `key`.
    #[effect(read)]
    fn read(&mut self, key: String) -> Result<Vec<u8>, PrivateFilesError>;

    /// Removes the file `key`; a missing one is no error.
    #[effect(write)]
    fn remove(&mut self, key: String) -> Result<(), PrivateFilesError>;

    /// The keys of the files there are now – a file being replaced is
    /// listed once, under its key.
    #[effect(read)]
    fn keys(&mut self) -> Result<Vec<String>, PrivateFilesError>;
}
