//! The persistence capability: the contract ([`PersistenceEffects`],
//! [`PersistenceError`]) and, with feature `impl`, the app state on SQLite —
//! a database file for the app (`SqlitePersistence`, with a reserve of
//! space beside it if asked: `SqlitePersistence::with_reserve`), an
//! in-memory one for tests and the CLI (`InMemoryPersistence`), and a
//! test's double that fails, fills and holds its writes on request
//! (`FailingPersistence`); and the state set aside – its database file
//! and those beside it renamed, so the next open starts empty – for an app
//! whose state does not open (`set_aside_state`); and the state deleted at
//! the next open, which a marker beside the database asks for
//! (`delete_at_next_open`, `delete_if_asked`).
//!
//! Beside the rows, the store keeps files: a value a model holds as
//! [`FileBytes`] lies in a file of its own, named by the SHA-256 of its
//! bytes ([`FileKey`]) – SQLite's in a folder beside the database
//! (`<database>-files/`, kept out of the device's backups), the others'
//! in memory.

mod contract;
mod files;
pub use contract::*;
pub use files::{FileBytes, FileKey, FilesRead, Landed};

#[cfg(feature = "impl")]
mod deletion;
#[cfg(feature = "impl")]
mod failing;
#[cfg(feature = "impl")]
mod folder;
#[cfg(feature = "impl")]
mod in_memory;
#[cfg(feature = "impl")]
mod reserve;
#[cfg(feature = "impl")]
mod set_aside;
#[cfg(feature = "impl")]
mod sqlite;
#[cfg(feature = "impl")]
pub use deletion::{Deletion, NotDeleted, delete_at_next_open, delete_if_asked};
#[cfg(feature = "impl")]
pub use failing::FailingPersistence;
#[cfg(feature = "impl")]
pub use in_memory::InMemoryPersistence;
#[cfg(feature = "impl")]
pub use set_aside::{NotSetAside, SetAside, set_aside_state};
#[cfg(feature = "impl")]
pub use sqlite::SqlitePersistence;
