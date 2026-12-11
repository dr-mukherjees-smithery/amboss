//! The private-files capability: the app's own files, by key – local,
//! never synced, outside the database, surviving a restart. The contract
//! ([`PrivateFilesEffects`], [`PrivateFilesError`]) and, with feature
//! `impl`, a file per key in one folder (`FolderPrivateFiles`), or a map
//! in memory for tests (`MockPrivateFiles`). Both fail on a test's
//! request – a replace or a read of one key, once or until cleared
//! (`fail_next_replace`, `fail_replaces`, `fail_next_read`,
//! `clear_failures`), with a passing or a lasting error.

mod contract;
pub use contract::*;

#[cfg(feature = "impl")]
mod folder;
#[cfg(feature = "impl")]
mod mock;
#[cfg(feature = "impl")]
mod planned;
#[cfg(feature = "impl")]
pub use folder::FolderPrivateFiles;
#[cfg(feature = "impl")]
pub use mock::MockPrivateFiles;
