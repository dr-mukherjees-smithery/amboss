//! The download-staging capability: the contract
//! ([`DownloadStagingEffects`], [`DownloadStagingError`]) and, with feature
//! `impl`, a file per download in one directory (`FileDownloadStaging`),
//! or a map in memory for tests (`MockDownloadStaging`). Both fail on a
//! test's request – a block's write or a staged read of one key, once or
//! until cleared, a key's blocks also only after some of them landed
//! (`fail_next_block`, `fail_blocks`, `fail_blocks_after`, `fail_next_read`,
//! `clear_failures`), with a passing or a lasting error.
//!
//! A staged file is read whole with its SHA-256 ([`StagedBytes`]): the
//! digest is made where the bytes are read, off every model's lock. The
//! read also takes the blocks that were not written
//! ([`DownloadStagingEffects::read_staged_with`], [`UnwrittenBlock`]) and
//! answers the file as it would be with them, without writing – for an
//! original that is complete while its last blocks could not be staged.

mod contract;
pub use contract::*;

#[cfg(feature = "impl")]
mod file;
#[cfg(feature = "impl")]
mod mock;
#[cfg(feature = "impl")]
mod planned;
#[cfg(feature = "impl")]
mod put_together;
#[cfg(feature = "impl")]
pub use file::FileDownloadStaging;
#[cfg(feature = "impl")]
pub use mock::MockDownloadStaging;
