//! In-memory staging for tests: what a restart keeps is the instance.
//! [`MockDownloadStaging::fail_next_block`],
//! [`MockDownloadStaging::fail_blocks`],
//! [`MockDownloadStaging::fail_blocks_after`] and
//! [`MockDownloadStaging::fail_next_read`] make a call fail – the disk full,
//! the folder refused, a read that may pass.

use crate::planned::{Call, PlannedFailures};
use crate::put_together::{lay, put_together};
use crate::{DownloadStagingEffects, DownloadStagingError, StagedBytes, UnwrittenBlock};
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct MockDownloadStaging {
    pub files: HashMap<String, Vec<u8>>,
    /// The failures a test planned.
    failing: PlannedFailures,
}

impl MockDownloadStaging {
    /// The next `write_block` of `key` fails with `error`, once; nothing is
    /// written. [`DownloadStagingError::Io`] for a failure that may pass,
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
}

impl DownloadStagingEffects for MockDownloadStaging {
    fn write_block(
        &mut self,
        key: String,
        offset: u64,
        bytes: Vec<u8>,
    ) -> Result<(), DownloadStagingError> {
        if let Some(error) = self.failing.take(Call::Block, &key) {
            return Err(error);
        }
        lay(self.files.entry(key).or_default(), offset, bytes)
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
        let file = self.files.get(&key).cloned();
        put_together(key, file, unwritten)
    }

    fn discard_staged(&mut self, key: String) -> Result<(), DownloadStagingError> {
        self.files.remove(&key);
        Ok(())
    }

    fn staged_keys(&mut self) -> Result<Vec<String>, DownloadStagingError> {
        Ok(self.files.keys().cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: the disk fills while a file is staged. The first two blocks
    // of a key land, every later one fails (`NoSpace`, lasting) – another
    // key's blocks land meanwhile. The read with the block that was not
    // written answers the whole file, half of it staged, half held in
    // memory. Cleared, the block lands.
    #[test]
    fn blocks_fail_after_the_first_ones_landed() {
        let mut staging = MockDownloadStaging::default();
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
    }

    // Scenario: the mock fails as planned and keeps what it holds. The next
    // block of a key fails once (`Io`, passing), nothing is written, the
    // block after it lands; blocks of a key fail (`NoPermission`, lasting)
    // until cleared, another key's block lands meanwhile; the next read of a
    // staged key fails once (`NoSpace`, lasting), the read after it returns
    // the file.
    #[test]
    fn a_planned_failure_fails_the_call_and_leaves_the_file() {
        let mut staging = MockDownloadStaging::default();
        let busy = || DownloadStagingError::Io("busy".into());
        let refused = || DownloadStagingError::NoPermission("refused".into());
        let full = || DownloadStagingError::NoSpace("full".into());

        staging.fail_next_block("abc123", busy());
        assert_eq!(
            staging.write_block("abc123".into(), 0, vec![1]),
            Err(busy())
        );
        assert!(staging.files.is_empty());
        staging.write_block("abc123".into(), 0, vec![1]).unwrap();

        staging.fail_blocks("abc123", refused());
        for _ in 0..2 {
            let failed = staging.write_block("abc123".into(), 1, vec![2]);
            assert!(failed.is_err_and(|error| error.is_lasting()));
        }
        staging.write_block("def456".into(), 0, vec![9]).unwrap();
        staging.clear_failures();
        staging.write_block("abc123".into(), 1, vec![2]).unwrap();

        staging.fail_next_read("abc123", full());
        assert_eq!(staging.read_staged("abc123".into()), Err(full()));
        assert_eq!(
            staging.read_staged("abc123".into()),
            Ok(StagedBytes::of(vec![1, 2]))
        );
        assert_eq!(
            staging.read_staged("def456".into()),
            Ok(StagedBytes::of(vec![9]))
        );
    }

    fn block(offset: u64, bytes: &[u8]) -> UnwrittenBlock {
        UnwrittenBlock {
            offset,
            bytes: bytes.to_vec(),
        }
    }

    // Scenario: an original is complete, its last blocks not staged. The
    // read takes them along: over the staged file – extending it, and
    // replacing what they overlap –, over no file at all, and without a
    // block as the plain read. Each answer carries the digest of the bytes
    // it hands out, and nothing was written: the staged file is as before.
    #[test]
    fn a_staged_read_takes_the_blocks_that_were_not_written() {
        let mut staging = MockDownloadStaging::default();
        staging
            .write_block("abc123".into(), 0, b"ab".to_vec())
            .unwrap();

        let extended = staging.read_staged_with("abc123".into(), vec![block(2, b"c")]);
        assert_eq!(extended, Ok(StagedBytes::of(b"abc".to_vec())));
        let overlapped = staging.read_staged_with("abc123".into(), vec![block(1, b"xy")]);
        assert_eq!(overlapped, Ok(StagedBytes::of(b"axy".to_vec())));
        let alone = staging.read_staged_with("new".into(), vec![block(1, b"z")]);
        assert_eq!(alone, Ok(StagedBytes::of(vec![0, b'z'])));
        assert_eq!(
            staging.read_staged_with("abc123".into(), Vec::new()),
            staging.read_staged("abc123".into())
        );
        assert_eq!(
            staging.read_staged_with("new".into(), Vec::new()),
            Err(DownloadStagingError::NotFound("new".into()))
        );
        assert_eq!(staging.files.len(), 1, "nothing was written");
        assert_eq!(
            staging.read_staged("abc123".into()),
            Ok(StagedBytes::of(b"ab".to_vec()))
        );
    }

    // Scenario: a planned read failure hits the read with blocks as the
    // plain one – once –, and leaves the file: the read after it answers.
    #[test]
    fn a_planned_read_failure_fails_the_read_with_blocks_and_leaves_the_file() {
        let mut staging = MockDownloadStaging::default();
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
    }
}
