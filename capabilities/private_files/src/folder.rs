//! The private files as files in one folder (beside the app's database). A
//! file is replaced at once: written whole beside it, synced, renamed over
//! it. A test makes a call fail on a real folder:
//! [`FolderPrivateFiles::fail_next_replace`],
//! [`FolderPrivateFiles::fail_replaces`] and
//! [`FolderPrivateFiles::fail_next_read`] – the disk full, the folder
//! refused, a read that may pass.

use crate::planned::{Call, PlannedFailures};
use crate::{PrivateFilesEffects, PrivateFilesError};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

pub struct FolderPrivateFiles {
    dir: PathBuf,
    /// The failures a test planned; none in an app.
    failing: PlannedFailures,
}

impl FolderPrivateFiles {
    /// The files in `dir`, created if missing.
    pub fn new(dir: impl Into<PathBuf>) -> Result<Self, PrivateFilesError> {
        let dir = dir.into();
        fs::create_dir_all(&dir).map_err(|error| io_error(&error))?;
        Ok(Self {
            dir,
            failing: PlannedFailures::default(),
        })
    }

    /// The next `replace` of `key` fails with `error`, once; the file stays
    /// as it was. [`PrivateFilesError::Io`] for one that may pass,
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

    /// The file of `key` – a plain name inside the folder, nothing else: for
    /// a capability built on these files that writes them its own way (the
    /// download staging's blocks).
    pub fn path_of(&self, key: &str) -> Result<PathBuf, PrivateFilesError> {
        if is_key(key) {
            Ok(self.dir.join(key))
        } else {
            Err(PrivateFilesError::Io(format!(
                "not a private file's key: {key}"
            )))
        }
    }

    /// Where `key`'s next bytes are written before they replace its file:
    /// beside it, under a name no key has.
    fn replacing_path_of(&self, key: &str) -> PathBuf {
        self.dir.join(format!(".{key}.replacing"))
    }
}

/// Whether `name` is a key: ASCII letters, digits, `-` and `_` – no dot, so
/// a file being replaced is never one.
fn is_key(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// An IO error as the capability tells it: a full disk and a folder the app
/// may not write last, the rest may pass.
pub(crate) fn io_error(error: &std::io::Error) -> PrivateFilesError {
    match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
            PrivateFilesError::NoSpace(error.to_string())
        }
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            PrivateFilesError::NoPermission(error.to_string())
        }
        _ => PrivateFilesError::Io(error.to_string()),
    }
}

/// `bytes` written whole into `path` and synced.
fn written(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// The folder's entries synced, so a rename in it outlives a power loss.
#[cfg(unix)]
fn synced_folder(dir: &Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn synced_folder(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

impl PrivateFilesEffects for FolderPrivateFiles {
    fn replace(&mut self, key: String, bytes: Vec<u8>) -> Result<(), PrivateFilesError> {
        if let Some(error) = self.failing.take(Call::Replace, &key) {
            return Err(error);
        }
        let path = self.path_of(&key)?;
        let replacing = self.replacing_path_of(&key);
        let replaced = written(&replacing, &bytes)
            .and_then(|()| fs::rename(&replacing, &path))
            .and_then(|()| synced_folder(&self.dir));
        if replaced.is_err() {
            // What was half written goes; the file stays as it was.
            let _ = fs::remove_file(&replacing);
        }
        replaced.map_err(|error| io_error(&error))
    }

    fn read(&mut self, key: String) -> Result<Vec<u8>, PrivateFilesError> {
        if let Some(error) = self.failing.take(Call::Read, &key) {
            return Err(error);
        }
        fs::read(self.path_of(&key)?).map_err(|error| match error.kind() {
            ErrorKind::NotFound => PrivateFilesError::NotFound(key),
            _ => io_error(&error),
        })
    }

    fn remove(&mut self, key: String) -> Result<(), PrivateFilesError> {
        match fs::remove_file(self.path_of(&key)?) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(io_error(&error)),
            _ => Ok(()),
        }
    }

    fn keys(&mut self) -> Result<Vec<String>, PrivateFilesError> {
        Ok(fs::read_dir(&self.dir)
            .map_err(|error| io_error(&error))?
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| is_key(name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PrivateFilesFailureKind, PrivateFilesLastingCause};

    fn folder(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("amboss-private-{name}-{}", std::process::id()))
    }

    // Scenario: a file replaced reads back the new bytes, whole – a longer
    // file replaced by a shorter one keeps nothing of the longer; it
    // survives a new instance on the same folder (the app restarted), is
    // listed, and is gone once removed – a second removal is no error. A
    // key that could leave the folder is refused.
    #[test]
    fn a_file_replaced_survives_a_restart_until_removed() {
        let dir = folder("replace");
        let mut files = FolderPrivateFiles::new(&dir).unwrap();
        files.replace("abc123".into(), vec![1, 2, 3, 4, 5]).unwrap();
        files.replace("abc123".into(), vec![6, 7]).unwrap();
        assert!(files.replace("../escape".into(), vec![1]).is_err());
        assert!(files.replace("a.b".into(), vec![1]).is_err());

        let mut restarted = FolderPrivateFiles::new(&dir).unwrap();
        assert_eq!(restarted.read("abc123".into()).unwrap(), vec![6, 7]);
        assert_eq!(restarted.keys().unwrap(), vec!["abc123".to_string()]);
        restarted.remove("abc123".into()).unwrap();
        restarted.remove("abc123".into()).unwrap();
        assert_eq!(
            restarted.read("abc123".into()),
            Err(PrivateFilesError::NotFound("abc123".into()))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    // Scenario: the app was killed while a file was replaced – the new
    // bytes half written beside it. The file reads as it was, the half
    // written one is no key; the next replace lands over both.
    #[test]
    fn a_kill_while_replacing_leaves_the_file_as_it_was() {
        let dir = folder("torn");
        let mut files = FolderPrivateFiles::new(&dir).unwrap();
        files.replace("abc123".into(), vec![1, 2, 3]).unwrap();
        fs::write(dir.join(".abc123.replacing"), [9, 9]).unwrap();

        let mut restarted = FolderPrivateFiles::new(&dir).unwrap();
        assert_eq!(restarted.read("abc123".into()).unwrap(), vec![1, 2, 3]);
        assert_eq!(restarted.keys().unwrap(), vec!["abc123".to_string()]);
        restarted.replace("abc123".into(), vec![4]).unwrap();
        assert_eq!(restarted.read("abc123".into()).unwrap(), vec![4]);
        assert!(!dir.join(".abc123.replacing").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    // Scenario: a file replaced in a folder the app may not write in, a
    // full disk, a quota reached, a read-only volume: each lasts – a job
    // stops trying; any other refusal may pass, a missing file is none.
    // The refused replace leaves the file as it was.
    #[cfg(unix)]
    #[test]
    fn a_refusal_for_good_is_told_from_one_that_may_pass() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("locked");
        let mut files = FolderPrivateFiles::new(&dir).unwrap();
        files.replace("abc123".into(), vec![1]).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        let refused = files.replace("abc123".into(), vec![2]);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            matches!(refused, Err(PrivateFilesError::NoPermission(_))),
            "{refused:?}"
        );
        assert!(refused.is_err_and(|error| error.is_lasting()));
        assert_eq!(files.read("abc123".into()).unwrap(), vec![1]);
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
            PrivateFilesFailureKind::Lasting(PrivateFilesLastingCause::NoSpace)
        );
        assert_eq!(
            io_error(&ErrorKind::Interrupted.into()).kind(),
            PrivateFilesFailureKind::Passing
        );
        assert_eq!(
            PrivateFilesError::NotFound("abc123".into()).kind(),
            PrivateFilesFailureKind::Answer
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    // Scenario: a test plans the failures on a real folder. The next
    // replace of a key fails once, passing (`Io`), the file stays; the one
    // after it lands. Replaces of a key fail lasting (`NoSpace`) until the
    // failures are cleared, another key's lands meanwhile. The next read
    // fails once (`NoPermission`, lasting); the read after it returns the
    // file.
    #[test]
    fn a_planned_failure_fails_the_call_and_leaves_the_file() {
        let dir = folder("planned");
        let mut files = FolderPrivateFiles::new(&dir).unwrap();
        let busy = || PrivateFilesError::Io("busy".into());
        let full = || PrivateFilesError::NoSpace("full".into());
        let refused = || PrivateFilesError::NoPermission("refused".into());

        files.replace("abc123".into(), vec![1]).unwrap();
        files.fail_next_replace("abc123", busy());
        assert_eq!(files.replace("abc123".into(), vec![2]), Err(busy()));
        assert!(!busy().is_lasting());
        assert_eq!(files.read("abc123".into()).unwrap(), vec![1]);
        files.replace("abc123".into(), vec![1, 2]).unwrap();

        files.fail_replaces("abc123", full());
        for _ in 0..2 {
            let failed = files.replace("abc123".into(), vec![3]);
            assert_eq!(failed, Err(full()));
            assert!(failed.is_err_and(|error| error.is_lasting()));
        }
        files.replace("def456".into(), vec![9]).unwrap();
        files.clear_failures();
        files.replace("abc123".into(), vec![1, 2, 3]).unwrap();

        files.fail_next_read("abc123", refused());
        let failed = files.read("abc123".into());
        assert_eq!(failed, Err(refused()));
        assert!(failed.is_err_and(|error| error.is_lasting()));
        assert_eq!(files.read("abc123".into()).unwrap(), vec![1, 2, 3]);
        assert_eq!(files.read("def456".into()).unwrap(), vec![9]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
