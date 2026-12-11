//! The folder on Apple platforms (`swift/DocumentFolder.swift`): every
//! access coordinated (`NSFileCoordinator`), the folder watched
//! (`NSFilePresenter`, and in iCloud an `NSMetadataQuery` that asks for
//! what arrives to download), iCloud's conflict versions (`NSFileVersion`).
//! One folder per process: the last one opened.

use std::ffi::{CStr, c_char};

use amboss_ffi_apple::{SwiftFailure, c_text, call, required};

use crate::document_folder::apply_in_order;
use crate::{
    CheckedRemoval, CheckedWrite, ConflictVersion, DocumentFolderEffects, DocumentFolderError,
    FolderChoice, FolderEntry, FolderInfo, FolderLocation, FolderOp, FolderPath, LastingCause,
    WriteMode,
};

type Out = *mut *mut u8;
type OutLen = *mut usize;
type Err = *mut *mut c_char;

unsafe extern "C" {
    fn amboss_document_folder_open(at: *const c_char, out: Out, out_len: OutLen, err: Err) -> i32;
    fn amboss_document_folder_path(out: Out, out_len: OutLen, err: Err) -> i32;
    fn amboss_document_folder_list(
        folder: *const c_char,
        out: Out,
        out_len: OutLen,
        err: Err,
    ) -> i32;
    fn amboss_document_folder_read(path: *const c_char, out: Out, out_len: OutLen, err: Err)
    -> i32;
    fn amboss_document_folder_write(
        path: *const c_char,
        bytes: *const u8,
        length: usize,
        create_new: bool,
        out: Out,
        out_len: OutLen,
        err: Err,
    ) -> i32;
    fn amboss_document_folder_write_if_unchanged(
        path: *const c_char,
        expected: *const u8,
        expected_length: usize,
        bytes: *const u8,
        length: usize,
        out: Out,
        out_len: OutLen,
        err: Err,
    ) -> i32;
    fn amboss_document_folder_remove_if_unchanged(
        path: *const c_char,
        expected: *const u8,
        expected_length: usize,
        out: Out,
        out_len: OutLen,
        err: Err,
    ) -> i32;
    fn amboss_document_folder_move(
        from: *const c_char,
        to: *const c_char,
        missing_ok: bool,
        out: Out,
        out_len: OutLen,
        err: Err,
    ) -> i32;
    fn amboss_document_folder_remove(
        path: *const c_char,
        missing_ok: bool,
        out: Out,
        out_len: OutLen,
        err: Err,
    ) -> i32;
    fn amboss_document_folder_conflict_versions(
        path: *const c_char,
        out: Out,
        out_len: OutLen,
        err: Err,
    ) -> i32;
    fn amboss_document_folder_resolve_conflicts(
        path: *const c_char,
        out: Out,
        out_len: OutLen,
        err: Err,
    ) -> i32;
}

/// The typed failures `DocumentFolder.swift` answers (`ambossFailWith`).
const NOT_OPEN: u32 = 0;
const NOT_FOUND: u32 = 1;
const EXISTS: u32 = 2;
const COORDINATION: u32 = 3;
const NO_SPACE: u32 = 4;
const NO_PERMISSION: u32 = 5;
const READ_ONLY: u32 = 6;

fn failure(path: &str, failure: SwiftFailure) -> DocumentFolderError {
    let path = path.to_string();
    let lasting = |cause, reason| DocumentFolderError::Lasting {
        path: path.clone(),
        cause,
        reason,
    };
    match failure {
        SwiftFailure::Typed {
            code: NO_SPACE,
            message,
        } => lasting(LastingCause::NoSpace, message),
        SwiftFailure::Typed {
            code: NO_PERMISSION,
            message,
        } => lasting(LastingCause::NoPermission, message),
        SwiftFailure::Typed {
            code: READ_ONLY,
            message,
        } => lasting(LastingCause::ReadOnly, message),
        SwiftFailure::Typed { code: NOT_OPEN, .. } => DocumentFolderError::NotOpen,
        SwiftFailure::Typed {
            code: NOT_FOUND, ..
        } => DocumentFolderError::NotFound { path },
        SwiftFailure::Typed { code: EXISTS, .. } => DocumentFolderError::Exists { path },
        SwiftFailure::Typed {
            code: COORDINATION,
            message,
        } => DocumentFolderError::Coordination {
            path,
            reason: message,
        },
        other => DocumentFolderError::Io {
            path,
            reason: other.to_string(),
        },
    }
}

fn text(path: &str) -> Result<std::ffi::CString, DocumentFolderError> {
    c_text(path).map_err(|error| DocumentFolderError::InvalidPath {
        reason: error.to_string(),
    })
}

/// The folder the platform offers for a choice: `Default` is the iCloud
/// container's `Documents/` or the local Documents, `At` a path; a picked
/// folder is Android's.
#[derive(Debug, Clone)]
pub struct AppleFolder {
    choice: FolderChoice,
}

impl AppleFolder {
    pub fn new(choice: FolderChoice) -> Self {
        Self { choice }
    }
}

impl AppleFolder {
    fn move_or_remove(op: &FolderOp) -> Result<(), DocumentFolderError> {
        match op {
            FolderOp::Move {
                from,
                to,
                missing_ok,
            } => {
                let (from_c, to_c) = (text(from.as_str())?, text(to.as_str())?);
                // SAFETY: both texts outlive the call; Swift writes only
                // through the out-pointers `call` hands it.
                call(|out, out_len, err| unsafe {
                    amboss_document_folder_move(
                        from_c.as_ptr(),
                        to_c.as_ptr(),
                        *missing_ok,
                        out,
                        out_len,
                        err,
                    )
                })
                .map(|_| ())
                .map_err(|swift| match failure(from.as_str(), swift) {
                    DocumentFolderError::Exists { .. } => DocumentFolderError::Exists {
                        path: to.to_string(),
                    },
                    other => other,
                })
            }
            FolderOp::Remove { path, missing_ok } => {
                let path_c = text(path.as_str())?;
                // SAFETY: as above.
                call(|out, out_len, err| unsafe {
                    amboss_document_folder_remove(path_c.as_ptr(), *missing_ok, out, out_len, err)
                })
                .map(|_| ())
                .map_err(|swift| failure(path.as_str(), swift))
            }
        }
    }
}

impl DocumentFolderEffects for AppleFolder {
    fn open(&self) -> Result<FolderInfo, DocumentFolderError> {
        let at = match &self.choice {
            FolderChoice::Default => None,
            FolderChoice::At(path) => Some(text(path)?),
            FolderChoice::Picked(tree) => {
                return Err(DocumentFolderError::Io {
                    path: tree.clone(),
                    reason: "a picked folder is Android's".to_string(),
                });
            }
        };
        let at_ptr = at.as_ref().map_or(std::ptr::null(), |at| at.as_ptr());
        // SAFETY: `at` outlives the call (or is null).
        let location = required(call(|out, out_len, err| unsafe {
            amboss_document_folder_open(at_ptr, out, out_len, err)
        }))
        .map_err(|swift| failure("", swift))?;
        Ok(FolderInfo {
            location: if location == b"iCloud" {
                FolderLocation::ICloud
            } else {
                FolderLocation::Local
            },
        })
    }

    fn list(&self, folder: FolderPath) -> Result<Vec<FolderEntry>, DocumentFolderError> {
        let folder_c = text(folder.as_str())?;
        // SAFETY: as above.
        let json = required(call(|out, out_len, err| unsafe {
            amboss_document_folder_list(folder_c.as_ptr(), out, out_len, err)
        }))
        .map_err(|swift| failure(folder.as_str(), swift))?;
        crate::wire::entries(&folder, &json)
    }

    fn read(&self, path: FolderPath) -> Result<Vec<u8>, DocumentFolderError> {
        let path_c = text(path.as_str())?;
        // SAFETY: as above.
        required(call(|out, out_len, err| unsafe {
            amboss_document_folder_read(path_c.as_ptr(), out, out_len, err)
        }))
        .map_err(|swift| failure(path.as_str(), swift))
    }

    fn write(
        &self,
        path: FolderPath,
        bytes: Vec<u8>,
        mode: WriteMode,
    ) -> Result<(), DocumentFolderError> {
        let path_c = text(path.as_str())?;
        // SAFETY: the path and the bytes outlive the call.
        call(|out, out_len, err| unsafe {
            amboss_document_folder_write(
                path_c.as_ptr(),
                bytes.as_ptr(),
                bytes.len(),
                mode == WriteMode::CreateNew,
                out,
                out_len,
                err,
            )
        })
        .map(|_| ())
        .map_err(|swift| failure(path.as_str(), swift))
    }

    /// Read, compared and written in one coordination (Swift).
    fn write_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
        bytes: Vec<u8>,
    ) -> Result<CheckedWrite, DocumentFolderError> {
        let path_c = text(path.as_str())?;
        // SAFETY: the path and both byte buffers outlive the call.
        call(|out, out_len, err| unsafe {
            amboss_document_folder_write_if_unchanged(
                path_c.as_ptr(),
                expected.as_ptr(),
                expected.len(),
                bytes.as_ptr(),
                bytes.len(),
                out,
                out_len,
                err,
            )
        })
        .map(crate::wire::checked_write)
        .map_err(|swift| failure(path.as_str(), swift))
    }

    /// Read, compared and removed in one coordination (Swift).
    fn remove_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
    ) -> Result<CheckedRemoval, DocumentFolderError> {
        let path_c = text(path.as_str())?;
        // SAFETY: the path and the byte buffer outlive the call.
        call(|out, out_len, err| unsafe {
            amboss_document_folder_remove_if_unchanged(
                path_c.as_ptr(),
                expected.as_ptr(),
                expected.len(),
                out,
                out_len,
                err,
            )
        })
        .map(crate::wire::checked_removal)
        .map_err(|swift| failure(path.as_str(), swift))
    }

    fn apply(&self, ops: Vec<FolderOp>) -> Result<(), DocumentFolderError> {
        apply_in_order(&ops, Self::move_or_remove)
    }

    fn conflict_versions(
        &self,
        path: FolderPath,
    ) -> Result<Vec<ConflictVersion>, DocumentFolderError> {
        let path_c = text(path.as_str())?;
        // SAFETY: as above.
        let json = required(call(|out, out_len, err| unsafe {
            amboss_document_folder_conflict_versions(path_c.as_ptr(), out, out_len, err)
        }))
        .map_err(|swift| failure(path.as_str(), swift))?;
        crate::wire::versions(&json)
    }

    fn resolve_conflicts(&self, path: FolderPath) -> Result<(), DocumentFolderError> {
        let path_c = text(path.as_str())?;
        // SAFETY: as above.
        call(|out, out_len, err| unsafe {
            amboss_document_folder_resolve_conflicts(path_c.as_ptr(), out, out_len, err)
        })
        .map(|_| ())
        .map_err(|swift| failure(path.as_str(), swift))
    }

    fn folder_path(&self) -> Result<String, DocumentFolderError> {
        // SAFETY: Swift writes only through the out-pointers.
        required(call(|out, out_len, err| unsafe {
            amboss_document_folder_path(out, out_len, err)
        }))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .map_err(|swift| failure("", swift))
    }
}

/// The watcher's report (Swift's `NSFilePresenter`): an item changed at
/// `relative` (a path inside the folder), or – null – something the folder
/// holds no path for.
///
/// # Safety
/// `relative` is null or a NUL-terminated string for the call's duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_document_folder_report_changed(relative: *const c_char) {
    let relative = (!relative.is_null())
        // SAFETY: the caller hands a NUL-terminated string.
        .then(|| {
            unsafe { CStr::from_ptr(relative) }
                .to_string_lossy()
                .into_owned()
        });
    crate::platform_events::report(crate::wire::event(relative.as_deref()));
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::std_folder::tests::{longest_name, path, scratch};

    // Scenario: on a Mac the folder at a path works through Swift for real:
    // it opens (local), a new file never replaces one, a read gets the bytes,
    // a move never replaces and takes a folder along, a listing shows the
    // entries, a removal goes, a file without conflicts has no versions; a
    // name with an accent is one file in either Unicode form and is listed
    // composed (NFC), though macOS hands it back decomposed. A write if
    // unchanged replaces a file that holds what the caller read, answers
    // what one written since holds and leaves it, finds no missing one. A
    // removal if unchanged answers what a file written since holds and
    // leaves it, removes one that holds what the caller read, finds no
    // missing one and removes no folder. A write into a folder the app may
    // not write in is refused for good: no permission. A file whose name is
    // as long as APFS allows (255 bytes) is created, replaced and written
    // if unchanged – a write's temporary name does not grow with the
    // file's –, and no temporary file stays behind.
    // The one test of the process-wide folder: tests run in parallel.
    #[test]
    fn a_folder_at_a_path_works_through_swift() {
        let root = scratch("apple");
        let folder = AppleFolder::new(FolderChoice::At(root.display().to_string()));
        assert_eq!(
            folder.open().map(|info| info.location),
            Ok(FolderLocation::Local)
        );
        assert_eq!(
            folder.folder_path().ok().map(
                |path| path.ends_with(&*root.file_name().unwrap_or_default().to_string_lossy())
            ),
            Some(true)
        );
        assert_eq!(
            folder.write(path("Ideas.md"), b"one".to_vec(), WriteMode::CreateNew),
            Ok(())
        );
        assert_eq!(
            folder.write(path("Ideas.md"), b"two".to_vec(), WriteMode::CreateNew),
            Err(DocumentFolderError::Exists {
                path: "Ideas.md".to_string()
            })
        );
        assert_eq!(
            folder.write(path("Ideas.art/1.svg"), vec![7], WriteMode::Replace),
            Ok(())
        );
        assert_eq!(folder.read(path("Ideas.md")), Ok(b"one".to_vec()));
        assert_eq!(
            folder.read(path("Gone.md")),
            Err(DocumentFolderError::NotFound {
                path: "Gone.md".to_string()
            })
        );
        assert_eq!(
            folder.apply(vec![
                FolderOp::Move {
                    from: path("Ideas.md"),
                    to: path("Deleted/Ideas.md"),
                    missing_ok: false
                },
                FolderOp::Move {
                    from: path("Ideas.art"),
                    to: path("Deleted/Ideas.art"),
                    missing_ok: false
                },
                FolderOp::Move {
                    from: path("Plans.art"),
                    to: path("Deleted/Plans.art"),
                    missing_ok: true
                },
            ]),
            Ok(())
        );
        assert_eq!(folder.read(path("Deleted/Ideas.art/1.svg")), Ok(vec![7]));
        assert_eq!(
            folder.write(path("Ideas.md"), b"new".to_vec(), WriteMode::CreateNew),
            Ok(())
        );
        assert_eq!(
            folder.apply(vec![FolderOp::Move {
                from: path("Ideas.md"),
                to: path("Deleted/Ideas.md"),
                missing_ok: false
            }]),
            Err(DocumentFolderError::Stopped {
                done: 0,
                error: Box::new(DocumentFolderError::Exists {
                    path: "Deleted/Ideas.md".to_string()
                })
            })
        );
        let mut listed: Vec<String> = folder
            .list(path("Deleted"))
            .unwrap_or_default()
            .into_iter()
            .map(|entry| entry.path.to_string())
            .collect();
        listed.sort();
        assert_eq!(
            listed,
            vec![
                "Deleted/Ideas.art".to_string(),
                "Deleted/Ideas.md".to_string()
            ]
        );
        assert!(matches!(
            folder.list(path("Nowhere")),
            Err(DocumentFolderError::NotFound { .. })
        ));
        assert_eq!(folder.conflict_versions(path("Ideas.md")), Ok(vec![]));
        assert_eq!(
            folder.write_if_unchanged(path("Ideas.md"), b"new".to_vec(), b"mine".to_vec()),
            Ok(CheckedWrite::Written)
        );
        assert_eq!(folder.read(path("Ideas.md")), Ok(b"mine".to_vec()));
        assert!(std::fs::write(root.join("Ideas.md"), b"theirs").is_ok());
        assert_eq!(
            folder.write_if_unchanged(path("Ideas.md"), b"mine".to_vec(), b"again".to_vec()),
            Ok(CheckedWrite::Changed(b"theirs".to_vec()))
        );
        assert_eq!(folder.read(path("Ideas.md")), Ok(b"theirs".to_vec()));
        assert_eq!(
            folder.write_if_unchanged(path("Gone.md"), vec![], b"mine".to_vec()),
            Err(DocumentFolderError::NotFound {
                path: "Gone.md".to_string()
            })
        );
        assert!(!root.join("Gone.md").exists());
        assert_eq!(
            folder.remove_if_unchanged(path("Ideas.md"), b"mine".to_vec()),
            Ok(CheckedRemoval::Changed(b"theirs".to_vec()))
        );
        assert_eq!(folder.read(path("Ideas.md")), Ok(b"theirs".to_vec()));
        assert_eq!(
            folder.write(path("Sketch.svg"), b"svg".to_vec(), WriteMode::CreateNew),
            Ok(())
        );
        assert_eq!(
            folder.remove_if_unchanged(path("Sketch.svg"), b"svg".to_vec()),
            Ok(CheckedRemoval::Removed)
        );
        assert!(!root.join("Sketch.svg").exists());
        assert_eq!(
            folder.remove_if_unchanged(path("Sketch.svg"), b"svg".to_vec()),
            Err(DocumentFolderError::NotFound {
                path: "Sketch.svg".to_string()
            })
        );
        assert_eq!(
            folder.remove_if_unchanged(path("Deleted"), vec![]),
            Err(DocumentFolderError::NotFound {
                path: "Deleted".to_string()
            })
        );
        assert!(root.join("Deleted").is_dir());
        assert_eq!(
            folder.apply(vec![FolderOp::Remove {
                path: path("Deleted"),
                missing_ok: false
            }]),
            Ok(())
        );
        assert!(matches!(
            folder.list(path("Deleted")),
            Err(DocumentFolderError::NotFound { .. })
        ));
        assert_eq!(
            folder.write(path("Caf\u{e9}.md"), b"one".to_vec(), WriteMode::CreateNew),
            Ok(())
        );
        assert_eq!(
            folder.write(
                path("Cafe\u{301}.md"),
                b"two".to_vec(),
                WriteMode::CreateNew
            ),
            Err(DocumentFolderError::Exists {
                path: "Cafe\u{301}.md".to_string()
            })
        );
        let mut listed: Vec<String> = folder
            .list(FolderPath::root())
            .unwrap_or_default()
            .into_iter()
            .map(|entry| entry.path.to_string())
            .collect();
        listed.sort();
        assert_eq!(
            listed,
            vec!["Caf\u{e9}.md".to_string(), "Ideas.md".to_string()]
        );
        let locked = root.join("Locked");
        assert!(std::fs::create_dir_all(&locked).is_ok());
        let lock = |mode| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).is_ok()
        };
        assert!(lock(0o555));
        let refused = folder.write(path("Locked/Ideas.md"), b"one".to_vec(), WriteMode::Replace);
        assert!(lock(0o755));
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
        let longest = longest_name();
        assert_eq!(
            folder.write(path(&longest), b"one".to_vec(), WriteMode::CreateNew),
            Ok(())
        );
        assert_eq!(
            folder.write(path(&longest), b"two".to_vec(), WriteMode::Replace),
            Ok(())
        );
        assert_eq!(
            folder.write_if_unchanged(path(&longest), b"two".to_vec(), b"three".to_vec()),
            Ok(CheckedWrite::Written)
        );
        assert_eq!(folder.read(path(&longest)), Ok(b"three".to_vec()));
        let mut on_disk: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        on_disk.sort();
        assert_eq!(on_disk, Vec::<String>::new());
        let _ = std::fs::remove_dir_all(root);
    }
}
