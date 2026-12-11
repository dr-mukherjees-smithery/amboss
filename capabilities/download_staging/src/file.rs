//! Staged downloads as files in one directory (beside the app database),
//! built on the private files' folder ([`FolderPrivateFiles`]: the key's
//! check, the reads, removals and the listing); the blocks at an offset are
//! the staging's own.
//! A test makes a call fail on a real directory:
//! [`FileDownloadStaging::fail_next_block`], [`FileDownloadStaging::fail_blocks`],
//! [`FileDownloadStaging::fail_blocks_after`] and
//! [`FileDownloadStaging::fail_next_read`] – the disk full, also part-way
//! through a file, the folder refused, a read that may pass.

use crate::planned::{Call, PlannedFailures};
use crate::put_together::put_together;
use crate::{DownloadStagingEffects, DownloadStagingError, StagedBytes, UnwrittenBlock};
use amboss_private_files::{FolderPrivateFiles, PrivateFilesEffects, PrivateFilesError};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Seek, SeekFrom, Write};
use std::path::PathBuf;

pub struct FileDownloadStaging {
    files: FolderPrivateFiles,
    /// The failures a test planned; none in an app.
    failing: PlannedFailures,
}

impl FileDownloadStaging {
    /// Stages into `dir`, created if missing.
    pub fn new(dir: impl Into<PathBuf>) -> Result<Self, DownloadStagingError> {
        Ok(Self {
            files: FolderPrivateFiles::new(dir).map_err(staging_error)?,
            failing: PlannedFailures::default(),
        })
    }

    /// The next `write_block` of `key` fails with `error`, once; nothing is
    /// written. A test of a job whose run fails:
    /// [`DownloadStagingError::Io`] for one that may pass,
    /// [`DownloadStagingError::NoSpace`] or
    /// [`DownloadStagingError::NoPermission`] for one that lasts.
    pub fn fail_next_block(&mut self, key: impl Into<String>, error: DownloadStagingError) {
        self.failing.plan(Call::Block, key.into(), error, true);
    }

    /// Every `write_block` of `key` fails with `error` until
    /// [`Self::clear_failures`]: the disk stays full, the folder refused.
    pub fn fail_blocks(&mut self, key: impl Into<String>, error: DownloadStagingError) {
        self.failing.plan(Call::Block, key.into(), error, false);
    }

    /// The first `written` `write_block`s of `key` land, every later one
    /// fails with `error` until [`Self::clear_failures`]: the disk fills
    /// while a file is staged, so part of it is staged and the rest is not
    /// (the blocks a `read_staged_with` takes as unwritten).
    pub fn fail_blocks_after(
        &mut self,
        key: impl Into<String>,
        written: usize,
        error: DownloadStagingError,
    ) {
        self.failing
            .plan_after(Call::Block, key.into(), written, error);
    }

    /// The next read of `key` – `read_staged` or `read_staged_with` – fails
    /// with `error`, once; the staged file stays as it was.
    pub fn fail_next_read(&mut self, key: impl Into<String>, error: DownloadStagingError) {
        self.failing.plan(Call::Read, key.into(), error, true);
    }

    /// No planned failure is left: the staging works again.
    pub fn clear_failures(&mut self) {
        self.failing.clear();
    }

    /// The file of `key` — a plain name inside the directory, nothing else.
    fn path_of(&self, key: &str) -> Result<PathBuf, DownloadStagingError> {
        self.files.path_of(key).map_err(staging_error)
    }
}

/// The private files' failure as the staging tells it – the same kinds.
fn staging_error(error: PrivateFilesError) -> DownloadStagingError {
    match error {
        PrivateFilesError::NotFound(key) => DownloadStagingError::NotFound(key),
        PrivateFilesError::Io(reason) => DownloadStagingError::Io(reason),
        PrivateFilesError::NoSpace(reason) => DownloadStagingError::NoSpace(reason),
        PrivateFilesError::NoPermission(reason) => DownloadStagingError::NoPermission(reason),
    }
}

fn io_error(error: &std::io::Error) -> DownloadStagingError {
    match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
            DownloadStagingError::NoSpace(error.to_string())
        }
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            DownloadStagingError::NoPermission(error.to_string())
        }
        _ => DownloadStagingError::Io(error.to_string()),
    }
}

impl DownloadStagingEffects for FileDownloadStaging {
    fn write_block(
        &mut self,
        key: String,
        offset: u64,
        bytes: Vec<u8>,
    ) -> Result<(), DownloadStagingError> {
        if let Some(error) = self.failing.take(Call::Block, &key) {
            return Err(error);
        }
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path_of(&key)?)
            .map_err(|error| io_error(&error))?;
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(&bytes))
            .and_then(|()| file.sync_data())
            .map_err(|error| io_error(&error))
    }

    fn read_staged(&mut self, key: String) -> Result<StagedBytes, DownloadStagingError> {
        self.read_staged_with(key, Vec::new())
    }

    fn read_staged_with(
        &mut self,
        key: String,
        unwritten: Vec<UnwrittenBlock>,
    ) -> Result<StagedBytes, DownloadStagingError> {
        if let Some(error) = self.failing.take(Call::Read, &key) {
            return Err(error);
        }
        let file = match self.files.read(key.clone()) {
            Ok(file) => Some(file),
            Err(PrivateFilesError::NotFound(_)) => None,
            Err(error) => return Err(staging_error(error)),
        };
        put_together(key, file, unwritten)
    }

    fn discard_staged(&mut self, key: String) -> Result<(), DownloadStagingError> {
        self.files.remove(key).map_err(staging_error)
    }

    fn staged_keys(&mut self) -> Result<Vec<String>, DownloadStagingError> {
        self.files.keys().map_err(staging_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{StagingFailureKind, StagingLastingCause};
    use std::fs;

    // Scenario: blocks written out of order land at their offsets; the file
    // reads back whole, survives a new instance on the same directory (the
    // app restarted), is listed, and is gone once discarded. A key that
    // could leave the directory is refused.
    #[test]
    fn staged_blocks_survive_a_restart_until_discarded() {
        let dir = std::env::temp_dir().join(format!("amboss-staging-test-{}", std::process::id()));
        let mut staging = FileDownloadStaging::new(&dir).unwrap();
        staging
            .write_block("abc123".into(), 4, vec![5, 6, 7])
            .unwrap();
        staging
            .write_block("abc123".into(), 0, vec![1, 2, 3, 4])
            .unwrap();
        assert!(staging.write_block("../escape".into(), 0, vec![1]).is_err());

        let mut restarted = FileDownloadStaging::new(&dir).unwrap();
        assert_eq!(
            restarted.read_staged("abc123".into()),
            Ok(StagedBytes::of(vec![1, 2, 3, 4, 5, 6, 7]))
        );
        assert_eq!(restarted.staged_keys().unwrap(), vec!["abc123".to_string()]);
        restarted.discard_staged("abc123".into()).unwrap();
        restarted.discard_staged("abc123".into()).unwrap();
        assert_eq!(
            restarted.read_staged("abc123".into()),
            Err(DownloadStagingError::NotFound("abc123".into()))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    // Scenario: a block written into a folder the app may not write in, a
    // full disk, a quota reached, a read-only volume: each lasts – a job
    // stops trying; any other refusal may pass, a missing file is none.
    #[cfg(unix)]
    #[test]
    fn a_refusal_for_good_is_told_from_one_that_may_pass() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("amboss-staging-locked-{}", std::process::id()));
        let mut staging = FileDownloadStaging::new(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        let refused = staging.write_block("abc123".into(), 0, vec![1]);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            matches!(refused, Err(DownloadStagingError::NoPermission(_))),
            "{refused:?}"
        );
        assert!(refused.is_err_and(|error| error.is_lasting()));
        for (kind, lasting) in [
            (ErrorKind::StorageFull, true),
            (ErrorKind::QuotaExceeded, true),
            (ErrorKind::ReadOnlyFilesystem, true),
            (ErrorKind::Interrupted, false),
        ] {
            assert_eq!(io_error(&kind.into()).is_lasting(), lasting, "{kind:?}");
        }
        assert_eq!(
            io_error(&ErrorKind::StorageFull.into()).kind(),
            StagingFailureKind::Lasting(StagingLastingCause::NoSpace)
        );
        assert_eq!(
            io_error(&ErrorKind::Interrupted.into()).kind(),
            StagingFailureKind::Passing
        );
        assert_eq!(
            DownloadStagingError::NotFound("abc123".into()).kind(),
            StagingFailureKind::Answer
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    // Scenario: the disk fills while a file is staged. The first two blocks
    // of a key land, every later one fails (`NoSpace`, lasting) – another
    // key's blocks land meanwhile. The read with the block that was not
    // written answers the whole file, half of it staged, half held in
    // memory. Cleared, the block lands.
    #[test]
    fn blocks_fail_after_the_first_ones_landed() {
        let dir = std::env::temp_dir().join(format!("amboss-staging-after-{}", std::process::id()));
        let mut staging = FileDownloadStaging::new(&dir).unwrap();
        let full = || DownloadStagingError::NoSpace("full".into());

        staging.fail_blocks_after("abc123", 2, full());
        staging.write_block("abc123".into(), 0, vec![1]).unwrap();
        staging.write_block("abc123".into(), 1, vec![2]).unwrap();
        for _ in 0..2 {
            assert_eq!(
                staging.write_block("abc123".into(), 2, vec![3]),
                Err(full())
            );
        }
        staging.write_block("def456".into(), 0, vec![9]).unwrap();
        assert_eq!(
            staging.read_staged("abc123".into()),
            Ok(StagedBytes::of(vec![1, 2]))
        );
        assert_eq!(
            staging.read_staged_with(
                "abc123".into(),
                vec![UnwrittenBlock {
                    offset: 2,
                    bytes: vec![3]
                }]
            ),
            Ok(StagedBytes::of(vec![1, 2, 3]))
        );

        staging.clear_failures();
        staging.write_block("abc123".into(), 2, vec![3]).unwrap();
        assert_eq!(
            staging.read_staged("abc123".into()),
            Ok(StagedBytes::of(vec![1, 2, 3]))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    // Scenario: a test plans the staging's failures on a real directory. The
    // next block of a key fails once, passing (`Io`), and nothing is written;
    // the block after it lands. Blocks of a key fail lasting (`NoSpace`)
    // until the failures are cleared, another key's block lands meanwhile.
    // The next read of a staged key fails once (`NoPermission`, lasting) and
    // the file stays; the read after it returns the file.
    #[test]
    fn a_planned_failure_fails_the_call_and_leaves_the_file() {
        let dir =
            std::env::temp_dir().join(format!("amboss-staging-planned-{}", std::process::id()));
        let mut staging = FileDownloadStaging::new(&dir).unwrap();
        let busy = || DownloadStagingError::Io("busy".into());
        let full = || DownloadStagingError::NoSpace("full".into());
        let refused = || DownloadStagingError::NoPermission("refused".into());

        staging.fail_next_block("abc123", busy());
        assert_eq!(
            staging.write_block("abc123".into(), 0, vec![1, 2]),
            Err(busy())
        );
        assert!(!busy().is_lasting());
        assert_eq!(
            staging.read_staged("abc123".into()),
            Err(DownloadStagingError::NotFound("abc123".into()))
        );
        staging.write_block("abc123".into(), 0, vec![1, 2]).unwrap();

        staging.fail_blocks("abc123", full());
        for offset in [2, 3] {
            let failed = staging.write_block("abc123".into(), offset, vec![3]);
            assert_eq!(failed, Err(full()));
            assert!(failed.is_err_and(|error| error.is_lasting()));
        }
        staging.write_block("def456".into(), 0, vec![9]).unwrap();
        staging.clear_failures();
        staging.write_block("abc123".into(), 2, vec![3]).unwrap();

        staging.fail_next_read("abc123", refused());
        let failed = staging.read_staged("abc123".into());
        assert_eq!(failed, Err(refused()));
        assert!(failed.is_err_and(|error| error.is_lasting()));
        assert_eq!(
            staging.read_staged("abc123".into()),
            Ok(StagedBytes::of(vec![1, 2, 3]))
        );
        assert_eq!(
            staging.read_staged("def456".into()),
            Ok(StagedBytes::of(vec![9]))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    fn block(offset: u64, bytes: &[u8]) -> UnwrittenBlock {
        UnwrittenBlock {
            offset,
            bytes: bytes.to_vec(),
        }
    }

    // Scenario: an original is complete, its last blocks not staged – the
    // disk was full. The read takes them along: over the staged file,
    // extending it and replacing what they overlap; over no file at all;
    // without a block as the plain read. Each answer carries the digest of
    // the bytes it hands out, and nothing was written: the file on disk is
    // as before, no file was made for the key that had none.
    #[test]
    fn a_staged_read_takes_the_blocks_that_were_not_written() {
        let dir = std::env::temp_dir().join(format!("amboss-staging-with-{}", std::process::id()));
        let mut staging = FileDownloadStaging::new(&dir).unwrap();
        staging
            .write_block("abc123".into(), 0, b"ab".to_vec())
            .unwrap();

        let extended = staging.read_staged_with("abc123".into(), vec![block(2, b"c")]);
        assert_eq!(extended, Ok(StagedBytes::of(b"abc".to_vec())));
        let overlapped = staging.read_staged_with("abc123".into(), vec![block(1, b"xy")]);
        assert_eq!(overlapped, Ok(StagedBytes::of(b"axy".to_vec())));
        let alone = staging.read_staged_with("def456".into(), vec![block(1, b"z")]);
        assert_eq!(alone, Ok(StagedBytes::of(vec![0, b'z'])));
        assert_eq!(
            staging.read_staged_with("abc123".into(), Vec::new()),
            staging.read_staged("abc123".into())
        );
        assert_eq!(
            staging.read_staged_with("def456".into(), Vec::new()),
            Err(DownloadStagingError::NotFound("def456".into()))
        );
        assert_eq!(staging.staged_keys().unwrap(), vec!["abc123".to_string()]);
        assert_eq!(fs::read(dir.join("abc123")).unwrap(), b"ab");
        fs::remove_dir_all(&dir).unwrap();
    }

    // Scenario: a planned read failure hits the read with blocks as the
    // plain one – once –, and leaves the file: the read after it answers.
    #[test]
    fn a_planned_read_failure_fails_the_read_with_blocks_and_leaves_the_file() {
        let dir = std::env::temp_dir().join(format!(
            "amboss-staging-with-failing-{}",
            std::process::id()
        ));
        let mut staging = FileDownloadStaging::new(&dir).unwrap();
        staging.write_block("abc123".into(), 0, vec![1]).unwrap();
        let busy = || DownloadStagingError::Io("busy".into());
        staging.fail_next_read("abc123", busy());
        assert_eq!(
            staging.read_staged_with("abc123".into(), vec![block(1, &[2])]),
            Err(busy())
        );
        assert_eq!(
            staging.read_staged_with("abc123".into(), vec![block(1, &[2])]),
            Ok(StagedBytes::of(vec![1, 2]))
        );
        assert_eq!(
            staging.read_staged("abc123".into()),
            Ok(StagedBytes::of(vec![1]))
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
