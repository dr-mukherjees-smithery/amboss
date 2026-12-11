use amboss_generator::effect;
use std::io;

use crate::files::FileKey;
use std::num::NonZeroU8;
use thiserror::Error;

/// App-state persistence capability.
///
/// Listed in `generate_core_api`'s `effects:` so the macro generates the
/// capability slot (`PersistenceEffectsCapability` associated type +
/// matching `persistence_effects` field on `AppCapabilitiesImpl`). Its
/// methods are `#[effect(runtime)]`: the runtime's own calls, with
/// borrowed callbacks – the domain has no trigger for them, and the
/// app state is written by the runtime's job only.
pub trait PersistenceEffects {
    /// Run `f` inside a single write transaction. On `Ok(value)` the
    /// transaction commits and the value is returned; on `Err` the
    /// transaction rolls back via `Transaction`'s `Drop`.
    #[effect(runtime)]
    fn with_transaction<F, T>(&mut self, f: F) -> Result<T, PersistenceError>
    where
        F: FnOnce(&mut rusqlite::Transaction) -> rusqlite::Result<T>;

    /// Apply schema migrations against the underlying connection. The
    /// runtime calls this once during initialization, supplying the app's
    /// migration logic. Migration logic lives outside the capability because
    /// the capability is generic infrastructure — it does not know an app's
    /// schema — and refinery's runner needs raw `Connection` access (not
    /// `Transaction`), which `with_transaction` does not grant.
    #[effect(runtime)]
    fn migrate<F>(&mut self, apply: F) -> Result<(), PersistenceError>
    where
        F: FnOnce(&mut rusqlite::Connection) -> Result<(), String>;

    /// How the store's reserve of space stands. A store that keeps none
    /// – in memory, a test's double – answers [`Reserve::None`].
    #[effect(runtime)]
    fn reserve(&self) -> Reserve {
        Reserve::None
    }

    /// Gives the reserve up: its space is free for the write the full
    /// storage refused – the caller writes again, at once.
    #[effect(runtime)]
    fn give_up_reserve(&mut self) -> GivenUp {
        GivenUp::Nothing
    }

    /// Makes a spent reserve again, if there is space for it now; answers
    /// how it stands after the try.
    #[effect(runtime)]
    fn restore_reserve(&mut self) -> Reserve {
        Reserve::None
    }

    /// The file of `key` in the store's folder of files – the bytes of a
    /// value a model keeps in a file ([`crate::FileBytes`]) – holds `bytes`
    /// from now on, whole: written beside it, synced and renamed over it, so
    /// a kill leaves the file as it was or as it is now, never half. The
    /// runtime writes it before the row that names it.
    #[effect(runtime)]
    fn write_file(&mut self, key: &FileKey, bytes: &[u8]) -> Result<(), PersistenceError>;

    /// The bytes of the file of `key`; `None`: there is no such file.
    #[effect(runtime)]
    fn read_file(&self, key: &FileKey) -> Result<Option<Vec<u8>>, PersistenceError>;

    /// The file of `key` removed – once no row names it any more; one that
    /// is not there is no failure.
    #[effect(runtime)]
    fn remove_file(&mut self, key: &FileKey) -> Result<(), PersistenceError>;

    /// The keys of the files the folder holds; a name that is no key is
    /// left out (and left alone).
    #[effect(runtime)]
    fn file_keys(&self) -> Result<Vec<FileKey>, PersistenceError>;
}

/// How a store's reserve of space stands: space the store holds while
/// there is some, to give up when the storage is full – so the write
/// that was refused lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reserve {
    /// The store keeps none: in memory, not asked for – or it could not
    /// be made for another reason than space (logged).
    None,
    /// Whole, beside the store.
    Kept,
    /// Given up for a write, or not made for lack of space: the storage
    /// is full.
    Spent,
}

/// What giving the reserve up did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GivenUp {
    /// Its space is free: the write may be tried again.
    Freed,
    /// There was none to give.
    Nothing,
}

/// A reserve's size: whole mebibytes, never none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReserveSize {
    mebibytes: NonZeroU8,
}

impl ReserveSize {
    pub const fn mebibytes(count: NonZeroU8) -> Self {
        Self { mebibytes: count }
    }

    pub const fn bytes(self) -> u64 {
        self.mebibytes.get() as u64 * 1024 * 1024
    }
}

#[derive(Error, Debug)]
pub enum PersistenceError {
    #[error("Cannot read the file from path: {1}")]
    IOError(#[source] io::Error, String),
    #[error("No file found in: {0}")]
    FileNotFound(String),
    #[error("sqlite error on {1}: {0}")]
    SqlError(#[source] rusqlite::Error, String),
}

/// Why a failure lasts – what has to change before the same write can
/// work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LastingCause {
    /// The device's storage is full: SQLite's `SQLITE_FULL` and – its
    /// shared-memory file not grown, which SQLite documents as "may
    /// indicate that the underlying filesystem volume is out of space" –
    /// `SQLITE_IOERR_SHMSIZE`; `ENOSPC`, `EDQUOT`.
    NoSpace,
    /// The app may not write the store: SQLite's `SQLITE_PERM`, `EACCES`,
    /// `EPERM`.
    NoPermission,
    /// The store is read-only: SQLite's `SQLITE_READONLY`, `EROFS`.
    ReadOnly,
}

/// What a failure means to a caller that would try again – the runtime
/// after a failed write of the app state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailureKind {
    /// May pass by itself – the store busy or locked, any failure not
    /// known to last: try again later.
    Passing,
    /// Fails until the user acts: no retry helps.
    Lasting(LastingCause),
}

impl PersistenceError {
    /// What the failure means to a caller that would try again.
    pub fn kind(&self) -> FailureKind {
        let lasting = match self {
            Self::SqlError(rusqlite::Error::SqliteFailure(failure, _), _) => match failure.code {
                rusqlite::ErrorCode::DiskFull => Some(LastingCause::NoSpace),
                // The base code is the plain IO error's; only the
                // extended one tells the file that could not grow.
                _ if failure.extended_code == rusqlite::ffi::SQLITE_IOERR_SHMSIZE => {
                    Some(LastingCause::NoSpace)
                }
                rusqlite::ErrorCode::PermissionDenied => Some(LastingCause::NoPermission),
                rusqlite::ErrorCode::ReadOnly => Some(LastingCause::ReadOnly),
                _ => None,
            },
            Self::IOError(error, _) => match error.kind() {
                io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
                    Some(LastingCause::NoSpace)
                }
                io::ErrorKind::PermissionDenied => Some(LastingCause::NoPermission),
                io::ErrorKind::ReadOnlyFilesystem => Some(LastingCause::ReadOnly),
                _ => None,
            },
            Self::SqlError(..) | Self::FileNotFound(_) => None,
        };
        lasting.map_or(FailureKind::Passing, FailureKind::Lasting)
    }

    /// Whether the failure lasts until the user acts
    /// ([`FailureKind::Lasting`]).
    pub fn is_lasting(&self) -> bool {
        matches!(self.kind(), FailureKind::Lasting(_))
    }
}

impl From<(rusqlite::Error, String)> for PersistenceError {
    fn from((error, path): (rusqlite::Error, String)) -> Self {
        Self::SqlError(error, path)
    }
}

impl From<(io::Error, String)> for PersistenceError {
    fn from((error, path): (io::Error, String)) -> Self {
        if error.kind() == io::ErrorKind::NotFound {
            Self::FileNotFound(path)
        } else {
            Self::IOError(error, path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FailureKind, GivenUp, LastingCause, PersistenceEffects, PersistenceError, Reserve,
        ReserveSize,
    };
    use crate::FileKey;
    use std::io;
    use std::num::NonZeroU8;

    /// A store that only fails: a test's double, without a reserve.
    struct NoStore;

    impl PersistenceEffects for NoStore {
        fn with_transaction<F, T>(&mut self, _f: F) -> Result<T, PersistenceError>
        where
            F: FnOnce(&mut rusqlite::Transaction) -> rusqlite::Result<T>,
        {
            Err(PersistenceError::FileNotFound("nowhere".to_string()))
        }

        fn migrate<F>(&mut self, _apply: F) -> Result<(), PersistenceError>
        where
            F: FnOnce(&mut rusqlite::Connection) -> Result<(), String>,
        {
            Ok(())
        }

        fn write_file(&mut self, _key: &FileKey, _bytes: &[u8]) -> Result<(), PersistenceError> {
            Err(PersistenceError::FileNotFound("nowhere".to_string()))
        }

        fn read_file(&self, _key: &FileKey) -> Result<Option<Vec<u8>>, PersistenceError> {
            Ok(None)
        }

        fn remove_file(&mut self, _key: &FileKey) -> Result<(), PersistenceError> {
            Ok(())
        }

        fn file_keys(&self) -> Result<Vec<FileKey>, PersistenceError> {
            Ok(Vec::new())
        }
    }

    // Scenario: a store that keeps no reserve – in memory, a double – is
    // asked for it when the storage is full: it has none, gives nothing
    // up and makes none.
    #[test]
    fn a_store_without_a_reserve_has_none_to_give() {
        let mut store = NoStore;
        assert_eq!(store.reserve(), Reserve::None);
        assert_eq!(store.give_up_reserve(), GivenUp::Nothing);
        assert_eq!(store.restore_reserve(), Reserve::None);
    }

    // Scenario: an app asks for a reserve of four mebibytes.
    #[test]
    fn a_reserves_size_is_whole_mebibytes() {
        let four = NonZeroU8::new(4).expect("four is not zero");
        assert_eq!(ReserveSize::mebibytes(four).bytes(), 4 * 1024 * 1024);
        assert_eq!(
            ReserveSize::mebibytes(NonZeroU8::MAX).bytes(),
            255 * 1024 * 1024
        );
    }

    fn sqlite(code: std::ffi::c_int) -> PersistenceError {
        PersistenceError::SqlError(
            rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None),
            "state.db".to_string(),
        )
    }

    fn io_failure(kind: io::ErrorKind) -> PersistenceError {
        PersistenceError::IOError(io::Error::from(kind), "state.db".to_string())
    }

    // Scenario: the app state's write fails. A full disk, a store the app
    // may not write and a read-only one last until the user acts – told
    // by SQLite or by the OS; a busy store and anything unknown may pass
    // – a plain IO error of SQLite's too, whose cause it does not name.
    #[test]
    fn a_failure_says_whether_it_lasts() {
        let lasting = [
            (sqlite(rusqlite::ffi::SQLITE_FULL), LastingCause::NoSpace),
            (
                sqlite(rusqlite::ffi::SQLITE_IOERR_SHMSIZE),
                LastingCause::NoSpace,
            ),
            (
                sqlite(rusqlite::ffi::SQLITE_PERM),
                LastingCause::NoPermission,
            ),
            (
                sqlite(rusqlite::ffi::SQLITE_READONLY),
                LastingCause::ReadOnly,
            ),
            (
                io_failure(io::ErrorKind::StorageFull),
                LastingCause::NoSpace,
            ),
            (
                io_failure(io::ErrorKind::QuotaExceeded),
                LastingCause::NoSpace,
            ),
            (
                io_failure(io::ErrorKind::PermissionDenied),
                LastingCause::NoPermission,
            ),
            (
                io_failure(io::ErrorKind::ReadOnlyFilesystem),
                LastingCause::ReadOnly,
            ),
        ];
        for (error, cause) in lasting {
            assert_eq!(error.kind(), FailureKind::Lasting(cause), "{error}");
            assert!(error.is_lasting());
        }
        let passing = [
            sqlite(rusqlite::ffi::SQLITE_BUSY),
            sqlite(rusqlite::ffi::SQLITE_LOCKED),
            sqlite(rusqlite::ffi::SQLITE_IOERR_WRITE),
            sqlite(rusqlite::ffi::SQLITE_IOERR_FSYNC),
            io_failure(io::ErrorKind::TimedOut),
            PersistenceError::FileNotFound("state.db".to_string()),
        ];
        for error in passing {
            assert_eq!(error.kind(), FailureKind::Passing, "{error}");
            assert!(!error.is_lasting());
        }
    }

    // Scenario: a missing file and any other IO failure are told apart —
    // a first start finds no file, which is no fault.
    #[test]
    fn a_missing_file_is_not_an_io_fault() {
        let missing: PersistenceError = (
            io::Error::from(io::ErrorKind::NotFound),
            "state.db".to_string(),
        )
            .into();
        assert!(matches!(missing, PersistenceError::FileNotFound(path) if path == "state.db"));

        let denied: PersistenceError = (
            io::Error::from(io::ErrorKind::PermissionDenied),
            "state.db".to_string(),
        )
            .into();
        assert!(matches!(denied, PersistenceError::IOError(_, _)));
    }
}
