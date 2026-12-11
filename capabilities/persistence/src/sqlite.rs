//! SQLite-backed persistence for the app state.
//!
//! Opens the database in WAL journaling mode and exposes
//! [`PersistenceEffects::with_transaction`] (the row-op path the runtime
//! uses for per-model save/load) and [`PersistenceEffects::migrate`]
//! (which the runtime calls during initialization with the app's
//! migrations, the function in its `RuntimeConfig`).
//!
//! The capability is intentionally agnostic of any specific migration
//! set: it knows no app and no embedded SQL file — pure infrastructure.

use std::fs::create_dir_all;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::folder::FilesFolder;
use crate::reserve::ReserveFile;
use crate::{FileKey, GivenUp, PersistenceEffects, PersistenceError, Reserve, ReserveSize};
use log::trace;
use rusqlite::Connection;

/// SQLite-backed implementation of the persistence capability.
///
/// Opens the database in WAL journaling mode. The connection is wrapped
/// in a [`Mutex`] because `rusqlite::Connection` is `Send` but not
/// `Sync`. Migrations are applied later via
/// [`PersistenceEffects::migrate`], which the runtime calls
/// during initialization.
pub struct SqlitePersistence {
    connection: Mutex<Connection>,
    storage_path: PathBuf,
    /// The reserve of space beside the database, if the app asked for
    /// one ([`Self::with_reserve`]).
    reserve: Option<ReserveFile>,
    /// The values kept in files beside the database
    /// (`<database>-files/`, out of the device's backups).
    files: FilesFolder,
}

impl std::fmt::Debug for SqlitePersistence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqlitePersistence")
            .field("storage_path", &self.storage_path)
            .finish()
    }
}

impl SqlitePersistence {
    /// Open (or create) the database at `path` with the production
    /// pragmas. Schema migrations are not applied here — the runtime
    /// invokes [`PersistenceEffects::migrate`] with the app's migrations
    /// during initialization.
    pub fn new<P: Into<PathBuf>>(path: P) -> Result<Self, PersistenceError> {
        let storage_path = path.into();
        if let Some(parent) = storage_path.parent()
            && !parent.as_os_str().is_empty()
        {
            create_dir_all(parent).map_err(|error| io_error(error, &storage_path))?;
        }

        let connection =
            Connection::open(&storage_path).map_err(|error| sqlite_error(error, &storage_path))?;

        // WAL journal: atomic durable commits, readers don't block writers.
        // synchronous=NORMAL is the standard mobile setting — durable against
        // process crash, may lose the last transaction on sudden power loss.
        // foreign_keys must be enabled per connection.
        connection
            .execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA synchronous  = NORMAL;
                 PRAGMA foreign_keys = ON;",
            )
            .map_err(|error| sqlite_error(error, &storage_path))?;

        trace!("SqlitePersistence opened at {:?}", storage_path);

        Ok(Self {
            connection: Mutex::new(connection),
            files: FilesFolder::beside(&storage_path),
            storage_path,
            reserve: None,
        })
    }

    /// [`Self::new`], with a reserve of space beside the database: a
    /// file of `size` (`<path>-reserve`), made here unless it is there
    /// and whole. When the storage is full the runtime gives it up and
    /// writes the app state again – the write lands on the space it
    /// freed –, and makes it again once there is room
    /// ([`PersistenceEffects::give_up_reserve`],
    /// [`PersistenceEffects::restore_reserve`]).
    ///
    /// The open never fails for its reserve: one that cannot be made is
    /// [`Reserve::Spent`] (no space: the storage is full already) or
    /// [`Reserve::None`] (anything else, logged).
    pub fn with_reserve<P: Into<PathBuf>>(
        path: P,
        size: ReserveSize,
    ) -> Result<Self, PersistenceError> {
        let mut store = Self::new(path)?;
        store.reserve = Some(ReserveFile::open(&store.storage_path, size));
        Ok(store)
    }
}

impl PersistenceEffects for SqlitePersistence {
    fn with_transaction<F, T>(&mut self, f: F) -> Result<T, PersistenceError>
    where
        F: FnOnce(&mut rusqlite::Transaction) -> rusqlite::Result<T>,
    {
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| poisoned_error(&self.storage_path))?;
        let mut tx = connection
            .transaction()
            .map_err(|error| sqlite_error(error, &self.storage_path))?;
        // On Err the Transaction's Drop rolls back automatically.
        let value = f(&mut tx).map_err(|error| sqlite_error(error, &self.storage_path))?;
        tx.commit()
            .map_err(|error| sqlite_error(error, &self.storage_path))?;
        Ok(value)
    }

    fn migrate<F>(&mut self, apply: F) -> Result<(), PersistenceError>
    where
        F: FnOnce(&mut rusqlite::Connection) -> Result<(), String>,
    {
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| poisoned_error(&self.storage_path))?;
        apply(&mut connection).map_err(|error| migration_error(error, &self.storage_path))
    }

    fn reserve(&self) -> Reserve {
        self.reserve
            .as_ref()
            .map_or(Reserve::None, ReserveFile::standing)
    }

    fn give_up_reserve(&mut self) -> GivenUp {
        self.reserve
            .as_mut()
            .map_or(GivenUp::Nothing, ReserveFile::give_up)
    }

    fn restore_reserve(&mut self) -> Reserve {
        self.reserve
            .as_mut()
            .map_or(Reserve::None, ReserveFile::restore)
    }

    fn write_file(&mut self, key: &FileKey, bytes: &[u8]) -> Result<(), PersistenceError> {
        self.files
            .write(key, bytes)
            .map_err(|error| io_error(error, self.files.dir()))
    }

    fn read_file(&self, key: &FileKey) -> Result<Option<Vec<u8>>, PersistenceError> {
        self.files
            .read(key)
            .map_err(|error| io_error(error, self.files.dir()))
    }

    fn remove_file(&mut self, key: &FileKey) -> Result<(), PersistenceError> {
        self.files
            .remove(key)
            .map_err(|error| io_error(error, self.files.dir()))
    }

    fn file_keys(&self) -> Result<Vec<FileKey>, PersistenceError> {
        self.files
            .keys()
            .map_err(|error| io_error(error, self.files.dir()))
    }
}

fn io_error(error: io::Error, path: &Path) -> PersistenceError {
    let path_string = path.to_string_lossy().into_owned();
    if error.kind() == io::ErrorKind::NotFound {
        PersistenceError::FileNotFound(path_string)
    } else {
        PersistenceError::IOError(error, path_string)
    }
}

/// SQLite's failure with its code: what it means to one who would try
/// again is read from it ([`PersistenceError::kind`]).
fn sqlite_error(error: rusqlite::Error, path: &Path) -> PersistenceError {
    PersistenceError::SqlError(error, path.to_string_lossy().into_owned())
}

fn migration_error(error: String, path: &Path) -> PersistenceError {
    PersistenceError::IOError(io::Error::other(error), path.to_string_lossy().into_owned())
}

fn poisoned_error(path: &Path) -> PersistenceError {
    PersistenceError::IOError(
        io::Error::other("sqlite connection mutex was poisoned"),
        path.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    //! Wiring-only smoke tests. We don't re-test rusqlite's commit/rollback
    //! semantics here — that lives in shell_integration's tests where the
    //! production migration set + a real `with_transaction` round-trip
    //! provide higher-fidelity coverage. These tests just prove the
    //! capability honors its construction contract: pragmas applied, and
    //! `migrate` invokes the supplied callback against the underlying
    //! connection (with errors propagated).

    use super::*;
    use crate::{FailureKind, LastingCause};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    fn temp_db_path() -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "amboss_sqlite_wiring_test_{}_{id}.db",
            std::process::id()
        ))
    }

    fn cleanup(path: &Path) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn migrate_invokes_callback_with_pragmas_already_set() {
        // Wiring contract: by the time the migration callback runs, the
        // capability has already opened the connection and applied its
        // pragmas (WAL, foreign_keys=ON). We verify by querying inside the
        // callback.
        let path = temp_db_path();
        let mut persistence = SqlitePersistence::new(&path).expect("open db");
        persistence
            .migrate(|conn| {
                let fk: i32 = conn
                    .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
                    .map_err(|e| e.to_string())?;
                assert_eq!(fk, 1, "foreign_keys pragma not enabled when migration ran");
                Ok(())
            })
            .expect("migrate runs");
        drop(persistence);
        cleanup(&path);
    }

    // Scenario: the storage is full – here: the database may not grow
    // past its page limit –, and the app state's write inserts more. The
    // failure says so: no space, lasting until the user frees some, and
    // its text names SQLite's error.
    #[test]
    fn a_full_database_is_told_as_no_space() {
        let path = temp_db_path();
        let mut persistence = SqlitePersistence::new(&path).expect("open db");
        persistence
            .migrate(|connection| {
                connection
                    .execute_batch("CREATE TABLE filler (bytes BLOB NOT NULL);")
                    .map_err(|error| error.to_string())?;
                let pages: i64 = connection
                    .query_row("PRAGMA page_count", [], |row| row.get(0))
                    .map_err(|error| error.to_string())?;
                connection
                    .query_row(
                        &format!("PRAGMA max_page_count = {}", pages + 2),
                        [],
                        |_| Ok(()),
                    )
                    .map_err(|error| error.to_string())
            })
            .expect("the page limit is set");
        let written = persistence.with_transaction(|tx| {
            tx.execute("INSERT INTO filler (bytes) VALUES (zeroblob(1048576))", [])
        });
        let error = written.expect_err("a megabyte does not fit two pages");
        assert_eq!(
            error.kind(),
            FailureKind::Lasting(LastingCause::NoSpace),
            "{error}"
        );
        assert!(error.to_string().contains("full"), "{error}");
        drop(persistence);
        cleanup(&path);
    }

    // Scenario: a write fails for another reason – its table is not
    // there. The failure keeps SQLite's error and may pass.
    #[test]
    fn a_failure_keeps_sqlites_code() {
        let path = temp_db_path();
        let mut persistence = SqlitePersistence::new(&path).expect("open db");
        let written =
            persistence.with_transaction(|tx| tx.execute("INSERT INTO missing VALUES (1)", []));
        let error = written.expect_err("no such table");
        assert!(
            matches!(
                error,
                PersistenceError::SqlError(rusqlite::Error::SqliteFailure(..), _)
            ),
            "{error:?}"
        );
        assert_eq!(error.kind(), FailureKind::Passing);
        assert!(error.to_string().contains("missing"), "{error}");
        drop(persistence);
        cleanup(&path);
    }

    #[test]
    fn migrate_propagates_callback_error() {
        // Wiring contract: a callback error becomes a PersistenceError.
        let path = temp_db_path();
        let mut persistence = SqlitePersistence::new(&path).expect("open db");
        let result = persistence.migrate(|_conn| Err("boom".to_string()));
        assert!(matches!(result, Err(PersistenceError::IOError(_, _))));
        cleanup(&path);
    }

    fn files_dir(path: &Path) -> PathBuf {
        crate::reserve::beside(path, crate::folder::FILES_SUFFIX)
    }

    // Scenario: a value kept in a file lies beside the database, in its
    // folder of files, under its key's name: written whole, read back,
    // listed, removed – removed twice is no failure, a file not there reads
    // as none. Before the first write there is no folder and nothing is
    // listed.
    #[test]
    fn a_file_lies_beside_the_database_by_its_key() {
        let path = temp_db_path();
        let mut persistence = SqlitePersistence::new(&path).expect("open db");
        let (key, other) = (FileKey::of(b"thumbnail"), FileKey::of(b"other"));
        assert_eq!(persistence.file_keys().expect("listed"), Vec::new());
        assert!(!files_dir(&path).exists());

        persistence.write_file(&key, b"thumbnail").expect("written");
        assert_eq!(
            std::fs::read(files_dir(&path).join(key.hex())).expect("the file"),
            b"thumbnail"
        );
        assert_eq!(
            persistence.read_file(&key).expect("read"),
            Some(b"thumbnail".to_vec())
        );
        assert_eq!(persistence.read_file(&other).expect("read"), None);
        assert_eq!(persistence.file_keys().expect("listed"), vec![key]);

        persistence.remove_file(&key).expect("removed");
        persistence.remove_file(&key).expect("removed again");
        assert_eq!(persistence.read_file(&key).expect("read"), None);
        drop(persistence);
        let _ = std::fs::remove_dir_all(files_dir(&path));
        cleanup(&path);
    }

    // Scenario: a kill left a file half written, and something else lies
    // in the folder. The next open removes what was half written; the
    // listing names the keys' files only and leaves the rest alone.
    #[test]
    fn a_half_written_file_goes_at_the_open_and_other_names_are_no_keys() {
        let path = temp_db_path();
        let key = FileKey::of(b"kept");
        {
            let mut persistence = SqlitePersistence::new(&path).expect("open db");
            persistence.write_file(&key, b"kept").expect("written");
        }
        let dir = files_dir(&path);
        let part = dir.join(format!(".{}.part", FileKey::of(b"half").hex()));
        std::fs::write(&part, b"ha").expect("a half-written file");
        std::fs::write(dir.join("notes.txt"), b"not a key").expect("another file");

        let persistence = SqlitePersistence::new(&path).expect("open again");
        assert!(!part.exists(), "what a kill left half written goes");
        assert!(dir.join("notes.txt").exists(), "another name is left alone");
        assert_eq!(persistence.file_keys().expect("listed"), vec![key]);
        drop(persistence);
        let _ = std::fs::remove_dir_all(dir);
        cleanup(&path);
    }

    // Scenario (Apple): the folder of files is made at the first write and
    // marked to stay out of the device's backups – iCloud Backup and the
    // computer's –; the database beside it is not marked.
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    #[test]
    fn the_folder_of_files_stays_out_of_the_backups() {
        let path = temp_db_path();
        let mut persistence = SqlitePersistence::new(&path).expect("open db");
        persistence
            .write_file(&FileKey::of(b"x"), b"x")
            .expect("written");
        assert!(crate::folder::backup::is_excluded(&files_dir(&path)));
        assert!(!crate::folder::backup::is_excluded(&path));
        drop(persistence);
        let _ = std::fs::remove_dir_all(files_dir(&path));
        cleanup(&path);
    }
}
