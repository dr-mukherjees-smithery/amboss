//! In-memory persistence backend for tests and CLIs. Opens an
//! `:memory:` SQLite DB and wires
//! [`PersistenceEffects::with_transaction`] against that DB so tests
//! exercise the real row-op wiring.
//!
//! Like [`crate::SqlitePersistence`], schema migrations are applied later
//! via [`PersistenceEffects::migrate`] — the runtime invokes it during
//! initialization with the app's migrations.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::{FileKey, PersistenceEffects, PersistenceError};
use rusqlite::Connection;

const PATH: &str = "memory://in-memory";

pub struct InMemoryPersistence {
    connection: Mutex<Connection>,
    /// The values kept in files, in memory too.
    files: Mutex<HashMap<FileKey, Vec<u8>>>,
}

impl Default for InMemoryPersistence {
    /// Construct a fresh in-memory DB. Migrations are applied later via
    /// [`PersistenceEffects::migrate`].
    fn default() -> Self {
        Self::new().expect("open :memory: sqlite for InMemoryPersistence")
    }
}

impl InMemoryPersistence {
    /// Open an in-memory SQLite DB with `foreign_keys = ON`. Schema
    /// migrations are not applied here — the runtime invokes
    /// [`PersistenceEffects::migrate`] with the app's migrations during initialization.
    pub fn new() -> Result<Self, PersistenceError> {
        let connection = Connection::open_in_memory().map_err(sqlite_error)?;
        connection
            .execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(sqlite_error)?;
        Ok(Self {
            connection: Mutex::new(connection),
            files: Mutex::new(HashMap::new()),
        })
    }
}

fn sqlite_error(error: rusqlite::Error) -> PersistenceError {
    PersistenceError::SqlError(error, PATH.to_owned())
}

fn poisoned_error() -> PersistenceError {
    PersistenceError::IOError(
        std::io::Error::other("in-memory persistence mutex was poisoned"),
        PATH.to_owned(),
    )
}

impl PersistenceEffects for InMemoryPersistence {
    fn with_transaction<F, T>(&mut self, f: F) -> Result<T, PersistenceError>
    where
        F: FnOnce(&mut rusqlite::Transaction) -> rusqlite::Result<T>,
    {
        let mut connection = self.connection.lock().map_err(|_| poisoned_error())?;
        let mut tx = connection.transaction().map_err(sqlite_error)?;
        let value = f(&mut tx).map_err(sqlite_error)?;
        tx.commit().map_err(sqlite_error)?;
        Ok(value)
    }

    fn migrate<F>(&mut self, apply: F) -> Result<(), PersistenceError>
    where
        F: FnOnce(&mut rusqlite::Connection) -> Result<(), String>,
    {
        let mut connection = self.connection.lock().map_err(|_| poisoned_error())?;
        apply(&mut connection).map_err(|error| {
            PersistenceError::IOError(std::io::Error::other(error), PATH.to_owned())
        })
    }

    fn write_file(&mut self, key: &FileKey, bytes: &[u8]) -> Result<(), PersistenceError> {
        self.files
            .lock()
            .map_err(|_| poisoned_error())?
            .insert(*key, bytes.to_vec());
        Ok(())
    }

    fn read_file(&self, key: &FileKey) -> Result<Option<Vec<u8>>, PersistenceError> {
        Ok(self
            .files
            .lock()
            .map_err(|_| poisoned_error())?
            .get(key)
            .cloned())
    }

    fn remove_file(&mut self, key: &FileKey) -> Result<(), PersistenceError> {
        self.files.lock().map_err(|_| poisoned_error())?.remove(key);
        Ok(())
    }

    fn file_keys(&self) -> Result<Vec<FileKey>, PersistenceError> {
        Ok(self
            .files
            .lock()
            .map_err(|_| poisoned_error())?
            .keys()
            .copied()
            .collect())
    }
}
