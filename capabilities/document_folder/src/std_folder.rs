//! A folder of the file system, through `std::fs`: no coordination, no
//! iCloud (every file downloaded, no conflict versions), no watcher of its
//! own – on Android the capability watches it (`android.rs`). For
//! command-line tools, tests, desktops, and Android's paths.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::document_folder::{apply_in_order, entry_of_name};
use crate::{
    CheckedRemoval, CheckedWrite, ConflictVersion, DocumentFolderEffects, DocumentFolderError,
    EntryKind, FolderEntry, FolderInfo, FolderLocation, FolderOp, FolderPath, LastingCause,
    WriteMode,
};

/// The folder at `root`, made by [`DocumentFolderEffects::open`] when
/// missing.
#[derive(Debug, Clone)]
pub struct StdDocumentFolder {
    root: PathBuf,
}

impl StdDocumentFolder {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn at(&self, path: &FolderPath) -> PathBuf {
        if path.is_root() {
            self.root.clone()
        } else {
            self.root.join(path.as_str())
        }
    }

    fn io_error(path: &FolderPath, error: &io::Error) -> DocumentFolderError {
        let lasting = |cause| DocumentFolderError::Lasting {
            path: path.to_string(),
            cause,
            reason: error.to_string(),
        };
        match error.kind() {
            io::ErrorKind::NotFound => DocumentFolderError::NotFound {
                path: path.to_string(),
            },
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
                lasting(LastingCause::NoSpace)
            }
            io::ErrorKind::PermissionDenied => lasting(LastingCause::NoPermission),
            io::ErrorKind::ReadOnlyFilesystem => lasting(LastingCause::ReadOnly),
            _ => DocumentFolderError::Io {
                path: path.to_string(),
                reason: error.to_string(),
            },
        }
    }

    fn make_parent(&self, path: &FolderPath) -> Result<(), DocumentFolderError> {
        match self.at(path).parent() {
            Some(parent) => {
                fs::create_dir_all(parent).map_err(|error| Self::io_error(path, &error))
            }
            None => Ok(()),
        }
    }

    fn run(&self, op: &FolderOp) -> Result<(), DocumentFolderError> {
        match op {
            FolderOp::Move {
                from,
                to,
                missing_ok,
            } => {
                let source = self.at(from);
                if !source.exists() {
                    return missing(from, *missing_ok);
                }
                if self.at(to).exists() {
                    return Err(DocumentFolderError::Exists {
                        path: to.to_string(),
                    });
                }
                self.make_parent(to)?;
                fs::rename(source, self.at(to)).map_err(|error| Self::io_error(from, &error))
            }
            FolderOp::Remove { path, missing_ok } => {
                let at = self.at(path);
                if at.is_dir() {
                    fs::remove_dir_all(at).map_err(|error| Self::io_error(path, &error))
                } else if at.exists() {
                    fs::remove_file(at).map_err(|error| Self::io_error(path, &error))
                } else {
                    missing(path, *missing_ok)
                }
            }
        }
    }
}

/// A new file's write where the file system refuses hard links: the name is
/// claimed by an empty file made only if there is none, and `temporary`
/// renamed over it; the claim goes again if the rename fails. `temporary`
/// is gone either way.
fn placed_new_without_link(temporary: &Path, file: &Path) -> io::Result<()> {
    let placed = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
        .and_then(|_| fs::rename(temporary, file).inspect_err(|_| drop(fs::remove_file(file))));
    if placed.is_err() {
        let _ = fs::remove_file(temporary);
    }
    placed
}

/// The temporary file a write puts beside `file` before renaming it over:
/// hidden, named after the process and the write's count (`.4242-7.tmp`),
/// never after the file – a name the file system's 255 bytes just hold is
/// written too –, as `is_temporary` knows it.
fn temporary_beside(file: &Path) -> PathBuf {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let count = WRITES.fetch_add(1, Ordering::Relaxed);
    file.with_file_name(format!(".{}-{count}.tmp", std::process::id()))
}

/// Whether `name` is the temporary file a write puts beside its file before
/// renaming it over (`.<process id>-<count>.tmp`), or the one an earlier
/// version put there (`Ideas.md.<process id>.tmp`) – a write that broke
/// halfway leaves it.
#[cfg(any(target_os = "android", test))]
pub(crate) fn is_temporary(name: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    name.strip_suffix(".tmp").is_some_and(|rest| {
        rest.strip_prefix('.')
            .and_then(|counted| counted.split_once('-'))
            .is_some_and(|(process, count)| digits(process) && digits(count))
            || rest
                .rsplit_once('.')
                .is_some_and(|(file, process)| !file.is_empty() && digits(process))
    })
}

fn missing(path: &FolderPath, missing_ok: bool) -> Result<(), DocumentFolderError> {
    if missing_ok {
        Ok(())
    } else {
        Err(DocumentFolderError::NotFound {
            path: path.to_string(),
        })
    }
}

impl DocumentFolderEffects for StdDocumentFolder {
    fn open(&self) -> Result<FolderInfo, DocumentFolderError> {
        fs::create_dir_all(&self.root)
            .map_err(|error| Self::io_error(&FolderPath::root(), &error))?;
        Ok(FolderInfo {
            location: FolderLocation::Local,
        })
    }

    fn list(&self, folder: FolderPath) -> Result<Vec<FolderEntry>, DocumentFolderError> {
        let entries =
            fs::read_dir(self.at(&folder)).map_err(|error| Self::io_error(&folder, &error))?;
        Ok(entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let kind = if entry.path().is_dir() {
                    EntryKind::Folder
                } else {
                    EntryKind::File
                };
                entry_of_name(
                    &folder,
                    &entry.file_name().to_string_lossy(),
                    kind,
                    true,
                    false,
                )
            })
            .collect())
    }

    fn read(&self, path: FolderPath) -> Result<Vec<u8>, DocumentFolderError> {
        let at = self.at(&path);
        if at.is_dir() {
            return Err(DocumentFolderError::NotFound {
                path: path.to_string(),
            });
        }
        fs::read(at).map_err(|error| Self::io_error(&path, &error))
    }

    /// Atomic: written beside, then renamed over the file – or, for a new
    /// file only, linked to its name, which fails when the name is taken
    /// (where links are refused, the name is claimed first).
    fn write(
        &self,
        path: FolderPath,
        bytes: Vec<u8>,
        mode: WriteMode,
    ) -> Result<(), DocumentFolderError> {
        if path.is_root() {
            return Err(DocumentFolderError::InvalidPath {
                reason: "the folder itself is no file".to_string(),
            });
        }
        let file = self.at(&path);
        if mode == WriteMode::CreateNew && file.exists() {
            return Err(DocumentFolderError::Exists {
                path: path.to_string(),
            });
        }
        self.make_parent(&path)?;
        let temporary = temporary_beside(&file);
        fs::write(&temporary, bytes).map_err(|error| Self::io_error(&path, &error))?;
        let placed = match mode {
            WriteMode::Replace => fs::rename(&temporary, &file),
            WriteMode::CreateNew => match fs::hard_link(&temporary, &file) {
                // No hard links here (Android's shared storage, FUSE under
                // SELinux): the name is claimed by an empty file made only
                // if there is none, and the written one renamed over it.
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                    placed_new_without_link(Path::new(&temporary), &file)
                }
                linked => {
                    let _ = fs::remove_file(&temporary);
                    linked
                }
            },
        };
        placed.map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                DocumentFolderError::Exists {
                    path: path.to_string(),
                }
            } else {
                Self::io_error(&path, &error)
            }
        })
    }

    /// Written beside first, then the file read again and compared: renamed
    /// over it only if unchanged (atomic). Changed or gone, the bytes beside
    /// go and the file stays as it is.
    fn write_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
        bytes: Vec<u8>,
    ) -> Result<CheckedWrite, DocumentFolderError> {
        let file = self.at(&path);
        if path.is_root() || file.is_dir() || !file.exists() {
            return Err(DocumentFolderError::NotFound {
                path: path.to_string(),
            });
        }
        let temporary = temporary_beside(&file);
        fs::write(&temporary, bytes).map_err(|error| Self::io_error(&path, &error))?;
        let checked = match fs::read(&file) {
            Ok(current) if current == expected => fs::rename(&temporary, &file)
                .map(|()| CheckedWrite::Written)
                .map_err(|error| Self::io_error(&path, &error)),
            Ok(current) => Ok(CheckedWrite::Changed(current)),
            Err(error) => Err(Self::io_error(&path, &error)),
        };
        if checked != Ok(CheckedWrite::Written) {
            let _ = fs::remove_file(&temporary);
        }
        checked
    }

    /// Read and compared, removed right after only if unchanged. Changed,
    /// the file stays as it is.
    fn remove_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
    ) -> Result<CheckedRemoval, DocumentFolderError> {
        let file = self.at(&path);
        if path.is_root() || file.is_dir() || !file.exists() {
            return Err(DocumentFolderError::NotFound {
                path: path.to_string(),
            });
        }
        let current = fs::read(&file).map_err(|error| Self::io_error(&path, &error))?;
        if current != expected {
            return Ok(CheckedRemoval::Changed(current));
        }
        fs::remove_file(&file)
            .map(|()| CheckedRemoval::Removed)
            .map_err(|error| Self::io_error(&path, &error))
    }

    fn apply(&self, ops: Vec<FolderOp>) -> Result<(), DocumentFolderError> {
        apply_in_order(&ops, |op| self.run(op))
    }

    fn conflict_versions(
        &self,
        _path: FolderPath,
    ) -> Result<Vec<ConflictVersion>, DocumentFolderError> {
        Ok(Vec::new())
    }

    fn resolve_conflicts(&self, _path: FolderPath) -> Result<(), DocumentFolderError> {
        Ok(())
    }

    fn folder_path(&self) -> Result<String, DocumentFolderError> {
        Ok(self.root.display().to_string())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::FailureKind;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh folder under the system's temporary folder, per call.
    pub(crate) fn scratch(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "amboss-document-folder-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    pub(crate) fn path(text: &str) -> FolderPath {
        FolderPath::try_new(text).unwrap_or_else(|error| panic!("{error}"))
    }

    fn opened(name: &str) -> StdDocumentFolder {
        let folder = StdDocumentFolder::new(scratch(name));
        assert_eq!(
            folder.open().map(|info| info.location),
            Ok(FolderLocation::Local)
        );
        folder
    }

    // Scenario: a file written new is there; written new again it is
    // refused and keeps its content; replaced it takes the new one. Its
    // folders are made.
    #[test]
    fn a_new_file_never_replaces_one_that_is_there() {
        let folder = opened("create-new");
        let ideas = path("Notes/Ideas.md");
        assert_eq!(
            folder.write(ideas.clone(), b"one".to_vec(), WriteMode::CreateNew),
            Ok(())
        );
        assert_eq!(
            folder.write(ideas.clone(), b"two".to_vec(), WriteMode::CreateNew),
            Err(DocumentFolderError::Exists {
                path: "Notes/Ideas.md".to_string()
            })
        );
        assert_eq!(folder.read(ideas.clone()), Ok(b"one".to_vec()));
        assert_eq!(
            folder.write(ideas.clone(), b"three".to_vec(), WriteMode::Replace),
            Ok(())
        );
        assert_eq!(folder.read(ideas), Ok(b"three".to_vec()));
        assert_eq!(
            folder.read(path("Missing.md")),
            Err(DocumentFolderError::NotFound {
                path: "Missing.md".to_string()
            })
        );
    }

    // Scenario: the file system refuses for good – a folder the app may not
    // write in, storage full, a volume mounted read-only, a quota reached:
    // each is told as lasting, with its cause, so a job stops trying; a
    // missing file stays the folder's answer, any other refusal may pass.
    #[cfg(unix)]
    #[test]
    fn a_refusal_for_good_is_told_from_one_that_may_pass() {
        use std::os::unix::fs::PermissionsExt;
        let folder = opened("lasting");
        let locked = folder.root().join("Locked");
        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let refused = folder.write(path("Locked/Ideas.md"), b"one".to_vec(), WriteMode::Replace);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            matches!(
                refused,
                Err(DocumentFolderError::Lasting {
                    cause: LastingCause::NoPermission,
                    ..
                })
            ),
            "{refused:?}"
        );

        let ideas = path("Ideas.md");
        let told = |kind| StdDocumentFolder::io_error(&ideas, &io::Error::from(kind)).kind();
        assert_eq!(
            told(io::ErrorKind::StorageFull),
            FailureKind::Lasting(LastingCause::NoSpace)
        );
        assert_eq!(
            told(io::ErrorKind::QuotaExceeded),
            FailureKind::Lasting(LastingCause::NoSpace)
        );
        assert_eq!(
            told(io::ErrorKind::ReadOnlyFilesystem),
            FailureKind::Lasting(LastingCause::ReadOnly)
        );
        assert_eq!(told(io::ErrorKind::NotFound), FailureKind::Answer);
        assert_eq!(told(io::ErrorKind::Interrupted), FailureKind::Passing);
        assert_eq!(told(io::ErrorKind::TimedOut), FailureKind::Passing);
    }

    /// A file name of 255 bytes, the most APFS, ext4 and F2FS hold.
    pub(crate) fn longest_name() -> String {
        format!("{}.md", "n".repeat(252))
    }

    // Scenario: a file whose name is as long as the file system allows
    // (255 bytes) is created, read, replaced and written if unchanged – a
    // write's temporary name does not grow with the file's –, the listing
    // holds it alone, and no temporary file stays behind.
    #[test]
    fn a_name_of_255_bytes_is_created_written_and_replaced() {
        let folder = opened("longest-name");
        let name = longest_name();
        assert_eq!(name.len(), 255);
        assert_eq!(
            folder.write(path(&name), b"one".to_vec(), WriteMode::CreateNew),
            Ok(())
        );
        assert_eq!(folder.read(path(&name)), Ok(b"one".to_vec()));
        assert_eq!(
            folder.write(path(&name), b"two".to_vec(), WriteMode::Replace),
            Ok(())
        );
        assert_eq!(
            folder.write_if_unchanged(path(&name), b"two".to_vec(), b"three".to_vec()),
            Ok(CheckedWrite::Written)
        );
        assert_eq!(folder.read(path(&name)), Ok(b"three".to_vec()));
        let on_disk: Vec<String> = fs::read_dir(&folder.root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(on_disk, vec![name]);
    }

    // Scenario: concurrent writes of two files in one folder get two
    // temporary names; neither the file's name nor its length is in them,
    // and the watcher knows them as temporary.
    #[test]
    fn a_temporary_name_is_hidden_unique_and_short() {
        let root = scratch("temporary-names");
        let (first, second) = (
            temporary_beside(&root.join(longest_name())),
            temporary_beside(&root.join("Ideas.md")),
        );
        assert_ne!(first, second);
        for temporary in [first, second] {
            assert_eq!(temporary.parent(), Some(root.as_path()));
            let name = temporary
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            assert!(name.starts_with('.') && name.len() < 40, "{name}");
            assert!(is_temporary(&name), "{name}");
        }
    }

    // Scenario (Android's shared storage refuses hard links, 2026-11-16): a
    // new file placed without a link lands with its content; on a name that
    // is taken it is refused, the file there keeps its content, and no
    // temporary file stays behind.
    #[test]
    fn a_new_file_without_a_link_never_replaces_one_that_is_there() {
        let root = scratch("no-link");
        fs::create_dir_all(&root).unwrap();
        let (file, temporary) = (root.join("Ideas.md"), root.join(".1-1.tmp"));
        fs::write(&temporary, b"one").unwrap();
        assert!(placed_new_without_link(&temporary, &file).is_ok());
        assert_eq!(fs::read(&file).unwrap(), b"one");
        fs::write(&temporary, b"two").unwrap();
        assert_eq!(
            placed_new_without_link(&temporary, &file).map_err(|error| error.kind()),
            Err(io::ErrorKind::AlreadyExists)
        );
        assert_eq!(fs::read(&file).unwrap(), b"one");
        assert!(!temporary.exists());
    }

    // Scenario: a write if unchanged replaces a file that still holds what
    // the caller read; one written since (another device, another app) is
    // answered with what it holds and left as it is; a file gone is not
    // found and not made. No write leaves its temporary file behind.
    #[test]
    fn a_write_if_unchanged_replaces_only_the_file_as_read() {
        let folder = opened("if-unchanged");
        let ideas = path("Ideas.md");
        assert_eq!(
            folder.write(ideas.clone(), b"read".to_vec(), WriteMode::Replace),
            Ok(())
        );
        assert_eq!(
            folder.write_if_unchanged(ideas.clone(), b"read".to_vec(), b"mine".to_vec()),
            Ok(CheckedWrite::Written)
        );
        assert_eq!(folder.read(ideas.clone()), Ok(b"mine".to_vec()));

        fs::write(folder.root().join("Ideas.md"), b"theirs").unwrap();
        assert_eq!(
            folder.write_if_unchanged(ideas.clone(), b"mine".to_vec(), b"mine again".to_vec()),
            Ok(CheckedWrite::Changed(b"theirs".to_vec()))
        );
        assert_eq!(folder.read(ideas), Ok(b"theirs".to_vec()));

        assert_eq!(
            folder.write_if_unchanged(path("Gone.md"), b"read".to_vec(), b"mine".to_vec()),
            Err(DocumentFolderError::NotFound {
                path: "Gone.md".to_string()
            })
        );
        let names: Vec<String> = fs::read_dir(folder.root())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["Ideas.md".to_string()]);
    }

    // Scenario: a removal if unchanged removes a file that still holds what
    // the caller read; one written since (another device, another app) is
    // answered with what it holds and left as it is; a file gone is not
    // found, and a folder is no file: it stays with what it holds.
    #[test]
    fn a_removal_if_unchanged_removes_only_the_file_as_read() {
        let folder = opened("remove-if-unchanged");
        let ideas = path("Ideas.md");
        assert_eq!(
            folder.write(ideas.clone(), b"read".to_vec(), WriteMode::Replace),
            Ok(())
        );
        fs::write(folder.root().join("Ideas.md"), b"theirs").unwrap();
        assert_eq!(
            folder.remove_if_unchanged(ideas.clone(), b"read".to_vec()),
            Ok(CheckedRemoval::Changed(b"theirs".to_vec()))
        );
        assert_eq!(folder.read(ideas.clone()), Ok(b"theirs".to_vec()));

        assert_eq!(
            folder.remove_if_unchanged(ideas.clone(), b"theirs".to_vec()),
            Ok(CheckedRemoval::Removed)
        );
        assert!(!folder.root().join("Ideas.md").exists());
        assert_eq!(
            folder.remove_if_unchanged(ideas, b"theirs".to_vec()),
            Err(DocumentFolderError::NotFound {
                path: "Ideas.md".to_string()
            })
        );

        let kept = path("Ideas.art/kept.svg");
        assert_eq!(
            folder.write(kept.clone(), b"svg".to_vec(), WriteMode::Replace),
            Ok(())
        );
        assert_eq!(
            folder.remove_if_unchanged(path("Ideas.art"), vec![]),
            Err(DocumentFolderError::NotFound {
                path: "Ideas.art".to_string()
            })
        );
        assert_eq!(folder.read(kept), Ok(b"svg".to_vec()));
    }

    // Scenario: a listing holds the files and folders directly in the
    // folder, not what lies deeper, not hidden ones; a missing folder is
    // not found.
    #[test]
    fn a_listing_holds_what_lies_directly_in_the_folder() {
        let folder = opened("list");
        for file in ["Ideas.md", "Ideas.art/1.svg", ".hidden", "Deleted/Old.md"] {
            assert_eq!(
                folder.write(path(file), vec![1], WriteMode::Replace),
                Ok(())
            );
        }
        let mut listed: Vec<(String, EntryKind)> = folder
            .list(FolderPath::root())
            .unwrap_or_default()
            .into_iter()
            .map(|entry| (entry.path.to_string(), entry.kind))
            .collect();
        listed.sort();
        assert_eq!(
            listed,
            vec![
                ("Deleted".to_string(), EntryKind::Folder),
                ("Ideas.art".to_string(), EntryKind::Folder),
                ("Ideas.md".to_string(), EntryKind::File),
            ]
        );
        assert_eq!(
            folder.list(path("Deleted")).map(|entries| entries.len()),
            Ok(1)
        );
        assert!(matches!(
            folder.list(path("Nowhere")),
            Err(DocumentFolderError::NotFound { .. })
        ));
    }

    // Scenario: changes run in order: a file and its folder move, a missing
    // one is skipped where that is fine; a move onto a file that is there
    // stops the run, says how far it got, and leaves both files as they were.
    #[test]
    fn changes_run_in_order_and_stop_at_the_first_failure() {
        let folder = opened("apply");
        for file in ["Ideas.md", "Ideas.art/1.svg", "Plans.md"] {
            assert_eq!(
                folder.write(path(file), file.as_bytes().to_vec(), WriteMode::Replace),
                Ok(())
            );
        }
        let moved = folder.apply(vec![
            FolderOp::Move {
                from: path("Ideas.md"),
                to: path("Deleted/Ideas.md"),
                missing_ok: false,
            },
            FolderOp::Move {
                from: path("Ideas.art"),
                to: path("Deleted/Ideas.art"),
                missing_ok: true,
            },
            FolderOp::Move {
                from: path("Plans.art"),
                to: path("Deleted/Plans.art"),
                missing_ok: true,
            },
        ]);
        assert_eq!(moved, Ok(()));
        assert_eq!(
            folder.read(path("Deleted/Ideas.art/1.svg")),
            Ok(b"Ideas.art/1.svg".to_vec())
        );

        let refused = folder.apply(vec![
            FolderOp::Remove {
                path: path("Deleted/Ideas.art"),
                missing_ok: false,
            },
            FolderOp::Move {
                from: path("Plans.md"),
                to: path("Deleted/Ideas.md"),
                missing_ok: false,
            },
            FolderOp::Remove {
                path: path("Plans.md"),
                missing_ok: false,
            },
        ]);
        assert_eq!(
            refused,
            Err(DocumentFolderError::Stopped {
                done: 1,
                error: Box::new(DocumentFolderError::Exists {
                    path: "Deleted/Ideas.md".to_string()
                })
            })
        );
        assert_eq!(folder.read(path("Plans.md")), Ok(b"Plans.md".to_vec()));
        assert_eq!(
            folder.read(path("Deleted/Ideas.md")),
            Ok(b"Ideas.md".to_vec())
        );
        assert!(matches!(
            folder.read(path("Deleted/Ideas.art/1.svg")),
            Err(DocumentFolderError::NotFound { .. })
        ));
        assert_eq!(
            folder.apply(vec![FolderOp::Remove {
                path: path("Gone.md"),
                missing_ok: false
            }]),
            Err(DocumentFolderError::Stopped {
                done: 0,
                error: Box::new(DocumentFolderError::NotFound {
                    path: "Gone.md".to_string()
                })
            })
        );
    }
}
