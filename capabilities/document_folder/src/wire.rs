//! What Swift and Kotlin answer, as JSON: a listing's raw entries (the
//! names as the platform has them; placeholders and hidden names are this
//! crate's to read) and the conflict versions (their bytes in base64); and
//! a write or a removal if unchanged's answer, nothing or the file's bytes.

use serde::Deserialize;

use crate::document_folder::entry_of_name;
use crate::{DocumentFolderError, EntryKind, FolderEntry, FolderPath};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEntry {
    name: String,
    is_folder: bool,
    #[serde(default = "downloaded")]
    is_downloaded: bool,
    #[serde(default)]
    has_unresolved_conflicts: bool,
}

fn downloaded() -> bool {
    true
}

#[cfg(any(target_os = "ios", target_os = "macos", test))]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawVersion {
    bytes: String,
    modified_ms: Option<i64>,
    saving_device: Option<String>,
}

fn undecodable(what: &str, error: impl std::fmt::Display) -> DocumentFolderError {
    DocumentFolderError::Io {
        path: String::new(),
        reason: format!("the platform's {what} could not be read: {error}"),
    }
}

/// The entries of `folder` from the platform's listing.
pub(crate) fn entries(
    folder: &FolderPath,
    json: &[u8],
) -> Result<Vec<FolderEntry>, DocumentFolderError> {
    let raw: Vec<RawEntry> =
        serde_json::from_slice(json).map_err(|error| undecodable("listing", error))?;
    Ok(raw
        .into_iter()
        .filter_map(|entry| {
            let kind = if entry.is_folder {
                EntryKind::Folder
            } else {
                EntryKind::File
            };
            entry_of_name(
                folder,
                &entry.name,
                kind,
                entry.is_downloaded,
                entry.has_unresolved_conflicts,
            )
        })
        .collect())
}

/// The conflict versions from the platform's answer (Swift's: Android keeps
/// none).
#[cfg(any(target_os = "ios", target_os = "macos", test))]
pub(crate) fn versions(json: &[u8]) -> Result<Vec<crate::ConflictVersion>, DocumentFolderError> {
    let raw: Vec<RawVersion> =
        serde_json::from_slice(json).map_err(|error| undecodable("conflict versions", error))?;
    raw.into_iter()
        .map(|version| {
            Ok(crate::ConflictVersion {
                bytes: base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    version.bytes,
                )
                .map_err(|error| undecodable("conflict version", error))?,
                modified_ms: version.modified_ms,
                saving_device: version.saving_device,
            })
        })
        .collect()
}

/// What Swift and Kotlin answer a write if unchanged: nothing when written,
/// else the bytes the file holds instead.
#[cfg(any(target_os = "ios", target_os = "macos", target_os = "android", test))]
pub(crate) fn checked_write(answer: Option<Vec<u8>>) -> crate::CheckedWrite {
    answer.map_or(crate::CheckedWrite::Written, crate::CheckedWrite::Changed)
}

/// What Swift and Kotlin answer a removal if unchanged: nothing when
/// removed, else the bytes the file holds instead.
#[cfg(any(target_os = "ios", target_os = "macos", target_os = "android", test))]
pub(crate) fn checked_removal(answer: Option<Vec<u8>>) -> crate::CheckedRemoval {
    answer.map_or(
        crate::CheckedRemoval::Removed,
        crate::CheckedRemoval::Changed,
    )
}

/// What a watcher reported, as a platform event: a path inside the folder (a
/// placeholder's name read as its file's), or the folder as a whole.
#[cfg(any(target_os = "ios", target_os = "macos", target_os = "android", test))]
pub(crate) fn event(relative: Option<&str>) -> crate::DocumentFolderEvent {
    use crate::DocumentFolderEvent;
    let Some(relative) = relative.filter(|relative| !relative.is_empty()) else {
        return DocumentFolderEvent::FolderChanged;
    };
    let (folder, name) = match relative.rsplit_once('/') {
        Some((folder, name)) => (Some(folder), name),
        None => (None, relative),
    };
    let name = crate::document_folder::placeholder_of(name).unwrap_or(name);
    let path = match folder {
        Some(folder) => format!("{folder}/{name}"),
        None => name.to_string(),
    };
    FolderPath::try_new(path).map_or(
        DocumentFolderEvent::FolderChanged,
        DocumentFolderEvent::Changed,
    )
}

/// What Android's watcher reported, as a platform event – none for a hidden
/// name (no iCloud there: a dot names no placeholder) or for the temporary file
/// a write of [`crate::StdDocumentFolder`] renames over its file.
#[cfg(any(target_os = "android", test))]
pub(crate) fn android_event(relative: &str) -> Option<crate::DocumentFolderEvent> {
    let name = relative.rsplit('/').next().unwrap_or_default();
    if name.starts_with('.') || crate::std_folder::is_temporary(name) {
        return None;
    }
    Some(event(Some(relative)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ConflictVersion, DocumentFolderEvent};

    // Scenario: Swift's and Kotlin's listing — raw names, a placeholder, a
    // hidden file — reads as the folder's entries.
    #[test]
    fn a_platforms_listing_reads_as_entries() {
        let json = br#"[{"name":"Ideas.md","isFolder":false,"isDownloaded":true,"hasUnresolvedConflicts":true},
            {"name":".Plans.md.icloud","isFolder":false},
            {"name":".DS_Store","isFolder":false},
            {"name":"Ideas.art","isFolder":true}]"#;
        let read = entries(&FolderPath::root(), json).map(|entries| {
            entries
                .into_iter()
                .map(|entry| {
                    (
                        entry.path.to_string(),
                        entry.kind,
                        entry.is_downloaded,
                        entry.has_unresolved_conflicts,
                    )
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(
            read,
            Ok(vec![
                ("Ideas.md".to_string(), EntryKind::File, true, true),
                ("Plans.md".to_string(), EntryKind::File, false, false),
                ("Ideas.art".to_string(), EntryKind::Folder, true, false),
            ])
        );
    }

    // Scenario: a conflict version's bytes cross in base64, its date and
    // device as they are known.
    #[test]
    fn a_conflict_version_crosses_in_base64() {
        let json = br#"[{"bytes":"bWlsaw==","modifiedMs":5,"savingDevice":"iPad"},{"bytes":"","modifiedMs":null,"savingDevice":null}]"#;
        assert_eq!(
            versions(json),
            Ok(vec![
                ConflictVersion {
                    bytes: b"milk".to_vec(),
                    modified_ms: Some(5),
                    saving_device: Some("iPad".to_string())
                },
                ConflictVersion {
                    bytes: vec![],
                    modified_ms: None,
                    saving_device: None
                },
            ])
        );
    }

    // Scenario: a write if unchanged answers nothing when it wrote, and the
    // file's bytes – an empty file's none – when the file had changed.
    #[test]
    fn a_write_if_unchanged_answers_nothing_or_the_files_bytes() {
        use crate::CheckedWrite;
        assert_eq!(checked_write(None), CheckedWrite::Written);
        assert_eq!(
            checked_write(Some(b"theirs".to_vec())),
            CheckedWrite::Changed(b"theirs".to_vec())
        );
        assert_eq!(checked_write(Some(vec![])), CheckedWrite::Changed(vec![]));
    }

    // Scenario: a removal if unchanged answers nothing when it removed, and
    // the file's bytes – an empty file's none – when the file had changed.
    #[test]
    fn a_removal_if_unchanged_answers_nothing_or_the_files_bytes() {
        use crate::CheckedRemoval;
        assert_eq!(checked_removal(None), CheckedRemoval::Removed);
        assert_eq!(
            checked_removal(Some(b"theirs".to_vec())),
            CheckedRemoval::Changed(b"theirs".to_vec())
        );
        assert_eq!(
            checked_removal(Some(vec![])),
            CheckedRemoval::Changed(vec![])
        );
    }

    // Scenario: the watcher's report is the changed item's path, a
    // placeholder's as its file's; what has no path inside the folder is
    // the folder as a whole.
    #[test]
    fn a_watchers_report_is_an_platform_event() {
        let changed = |path: &str| DocumentFolderEvent::Changed(FolderPath(path.to_string()));
        assert_eq!(event(Some("Ideas.md")), changed("Ideas.md"));
        assert_eq!(
            event(Some("Ideas.art/.3.svg.icloud")),
            changed("Ideas.art/3.svg")
        );
        assert_eq!(event(Some(".Ideas.md.icloud")), changed("Ideas.md"));
        assert_eq!(event(None), DocumentFolderEvent::FolderChanged);
        assert_eq!(event(Some("")), DocumentFolderEvent::FolderChanged);
        assert_eq!(event(Some("../x")), DocumentFolderEvent::FolderChanged);
    }

    // Scenario: on Android a write's temporary file (`.4242-7.tmp`, and an
    // earlier version's leftover `Ideas.md.4242.tmp`) and a hidden file are
    // no platform event; a file, a drawing's page and a folder are, and a
    // file merely ending in `.tmp` too.
    #[test]
    fn androids_watcher_leaves_temporary_and_hidden_files_out() {
        let changed = |path: &str| Some(DocumentFolderEvent::Changed(FolderPath(path.to_string())));
        assert_eq!(android_event(".4242-7.tmp"), None);
        assert_eq!(android_event("Ideas.art/.17-3.tmp"), None);
        assert_eq!(android_event("Ideas.md.4242.tmp"), None);
        assert_eq!(android_event("Ideas.art/3.svg.17.tmp"), None);
        assert_eq!(android_event(".pending-Ideas.md"), None);
        assert_eq!(android_event("Ideas.md"), changed("Ideas.md"));
        assert_eq!(android_event("Ideas.art/3.svg"), changed("Ideas.art/3.svg"));
        assert_eq!(android_event("Deleted"), changed("Deleted"));
        assert_eq!(android_event("notes.tmp"), changed("notes.tmp"));
        assert_eq!(android_event("4242-7.tmp"), changed("4242-7.tmp"));
        assert_eq!(android_event(""), Some(DocumentFolderEvent::FolderChanged));
    }
}
