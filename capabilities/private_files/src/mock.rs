//! The private files in memory, for tests: what a restart keeps is the
//! instance. [`MockPrivateFiles::fail_next_replace`],
//! [`MockPrivateFiles::fail_replaces`] and
//! [`MockPrivateFiles::fail_next_read`] make a call fail – the disk full,
//! the folder refused, a read that may pass.

use crate::planned::{Call, PlannedFailures};
use crate::{PrivateFilesEffects, PrivateFilesError};
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct MockPrivateFiles {
    pub files: HashMap<String, Vec<u8>>,
    /// The failures a test planned.
    failing: PlannedFailures,
}

impl MockPrivateFiles {
    /// The next `replace` of `key` fails with `error`, once; the file stays
    /// as it was. [`PrivateFilesError::Io`] for a failure that may pass,
    /// [`PrivateFilesError::NoSpace`] or [`PrivateFilesError::NoPermission`]
    /// for one that lasts.
    pub fn fail_next_replace(&mut self, key: impl Into<String>, error: PrivateFilesError) {
        self.failing.plan(Call::Replace, key.into(), error, true);
    }

    /// Every `replace` of `key` fails with `error` until
    /// [`Self::clear_failures`]: the disk stays full, the folder refused.
    pub fn fail_replaces(&mut self, key: impl Into<String>, error: PrivateFilesError) {
        self.failing.plan(Call::Replace, key.into(), error, false);
    }

    /// The next `read` of `key` fails with `error`, once; the file stays as
    /// it was.
    pub fn fail_next_read(&mut self, key: impl Into<String>, error: PrivateFilesError) {
        self.failing.plan(Call::Read, key.into(), error, true);
    }

    /// No planned failure is left: the files work again.
    pub fn clear_failures(&mut self) {
        self.failing.clear();
    }
}

impl PrivateFilesEffects for MockPrivateFiles {
    fn replace(&mut self, key: String, bytes: Vec<u8>) -> Result<(), PrivateFilesError> {
        if let Some(error) = self.failing.take(Call::Replace, &key) {
            return Err(error);
        }
        self.files.insert(key, bytes);
        Ok(())
    }

    fn read(&mut self, key: String) -> Result<Vec<u8>, PrivateFilesError> {
        if let Some(error) = self.failing.take(Call::Read, &key) {
            return Err(error);
        }
        self.files
            .get(&key)
            .cloned()
            .ok_or(PrivateFilesError::NotFound(key))
    }

    fn remove(&mut self, key: String) -> Result<(), PrivateFilesError> {
        self.files.remove(&key);
        Ok(())
    }

    fn keys(&mut self) -> Result<Vec<String>, PrivateFilesError> {
        Ok(self.files.keys().cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: the mock replaces a file whole and fails as planned,
    // keeping what it holds. The next replace of a key fails once (`Io`,
    // passing), the file stays, the replace after it lands; replaces of a
    // key fail (`NoPermission`, lasting) until cleared, another key's
    // lands meanwhile; the next read of a key fails once (`NoSpace`,
    // lasting), the read after it returns the file; a removal twice is no
    // error.
    #[test]
    fn a_planned_failure_fails_the_call_and_leaves_the_file() {
        let mut files = MockPrivateFiles::default();
        let busy = || PrivateFilesError::Io("busy".into());
        let refused = || PrivateFilesError::NoPermission("refused".into());
        let full = || PrivateFilesError::NoSpace("full".into());

        files.replace("abc123".into(), vec![1, 2, 3]).unwrap();
        files.fail_next_replace("abc123", busy());
        assert_eq!(files.replace("abc123".into(), vec![9]), Err(busy()));
        assert_eq!(files.read("abc123".into()), Ok(vec![1, 2, 3]));
        files.replace("abc123".into(), vec![1]).unwrap();

        files.fail_replaces("abc123", refused());
        for _ in 0..2 {
            let failed = files.replace("abc123".into(), vec![2]);
            assert!(failed.is_err_and(|error| error.is_lasting()));
        }
        files.replace("def456".into(), vec![9]).unwrap();
        files.clear_failures();
        files.replace("abc123".into(), vec![1, 2]).unwrap();

        files.fail_next_read("abc123", full());
        assert_eq!(files.read("abc123".into()), Err(full()));
        assert_eq!(files.read("abc123".into()), Ok(vec![1, 2]));
        assert_eq!(files.read("def456".into()), Ok(vec![9]));

        files.remove("def456".into()).unwrap();
        files.remove("def456".into()).unwrap();
        assert_eq!(files.keys(), Ok(vec!["abc123".to_string()]));
    }
}
