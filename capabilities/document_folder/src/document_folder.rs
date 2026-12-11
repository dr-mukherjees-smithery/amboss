//! The platform's folder behind the contract, chosen by the target and the
//! [`FolderChoice`]: Swift on Apple platforms ([`crate::apple`]); on Android
//! a picked folder through Kotlin ([`crate::android`]), a path through
//! `std::fs` ([`StdDocumentFolder`]); elsewhere a path only.

#[cfg(not(any(target_os = "ios", target_os = "macos")))]
use crate::StdDocumentFolder;
use crate::{
    CheckedRemoval, CheckedWrite, ConflictVersion, DocumentFolderEffects, DocumentFolderError,
    EntryKind, FolderChoice, FolderEntry, FolderInfo, FolderOp, FolderPath, WriteMode,
};

/// Runs `ops` in order with `run`; the first failure stops the run, as
/// [`DocumentFolderError::Stopped`] with how many ran before it.
pub(crate) fn apply_in_order(
    ops: &[FolderOp],
    mut run: impl FnMut(&FolderOp) -> Result<(), DocumentFolderError>,
) -> Result<(), DocumentFolderError> {
    for (done, op) in ops.iter().enumerate() {
        run(op).map_err(|error| DocumentFolderError::Stopped {
            done: u32::try_from(done).unwrap_or(u32::MAX),
            error: Box::new(error),
        })?;
    }
    Ok(())
}

/// The entry a listing reports for `name` in `folder`: hidden names are
/// left out, an iCloud placeholder (`.Ideas.md.icloud`) is its file's entry,
/// not downloaded.
pub(crate) fn entry_of_name(
    folder: &FolderPath,
    name: &str,
    kind: EntryKind,
    is_downloaded: bool,
    has_unresolved_conflicts: bool,
) -> Option<FolderEntry> {
    let (name, is_downloaded) = match placeholder_of(name) {
        Some(file) => (file, false),
        None if name.starts_with('.') => return None,
        None => (name, is_downloaded),
    };
    Some(FolderEntry {
        path: folder.join(name).ok()?,
        kind,
        is_downloaded,
        has_unresolved_conflicts,
    })
}

/// The file an iCloud placeholder stands for: `Ideas.md` of
/// `.Ideas.md.icloud`.
pub(crate) fn placeholder_of(name: &str) -> Option<&str> {
    name.strip_prefix('.')?
        .strip_suffix(".icloud")
        .filter(|file| !file.is_empty())
}

/// The folder the platform offers for `choice`.
pub struct DocumentFolderCapability {
    folder: Platform,
}

enum Platform {
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    Apple(crate::apple::AppleFolder),
    #[cfg(not(any(target_os = "ios", target_os = "macos")))]
    Std(StdDocumentFolder),
    #[cfg(target_os = "android")]
    Picked(crate::android::PickedFolder),
    #[cfg(not(any(target_os = "ios", target_os = "macos")))]
    Unsupported(String),
}

impl DocumentFolderCapability {
    pub fn new(choice: FolderChoice) -> Self {
        Self {
            folder: Platform::for_choice(choice),
        }
    }
}

impl Platform {
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    fn for_choice(choice: FolderChoice) -> Self {
        Self::Apple(crate::apple::AppleFolder::new(choice))
    }

    #[cfg(target_os = "android")]
    fn for_choice(choice: FolderChoice) -> Self {
        match choice {
            FolderChoice::At(path) => Self::Std(StdDocumentFolder::new(path)),
            FolderChoice::Picked(tree) => Self::Picked(crate::android::PickedFolder::new(tree)),
            FolderChoice::Default => match crate::android::app_folder() {
                Ok(path) => Self::Std(StdDocumentFolder::new(path)),
                Err(error) => Self::Unsupported(format!("the app's folder: {error}")),
            },
        }
    }

    #[cfg(not(any(target_os = "ios", target_os = "macos", target_os = "android")))]
    fn for_choice(choice: FolderChoice) -> Self {
        match choice {
            FolderChoice::At(path) => Self::Std(StdDocumentFolder::new(path)),
            other => Self::Unsupported(format!("{other:?} on this platform")),
        }
    }

    /// Starts the watcher the opened folder has not started itself: Android's
    /// folder at a path (a picked one starts its own, Apple's folder too).
    /// Without one the folder still works; changes show when read again.
    fn watch(&self) {
        #[cfg(target_os = "android")]
        if let Self::Std(folder) = self {
            let _ = crate::android::watch_path(folder.root());
        }
    }

    fn effects(&self) -> Result<&dyn DocumentFolderEffects, DocumentFolderError> {
        match self {
            #[cfg(any(target_os = "ios", target_os = "macos"))]
            Self::Apple(folder) => Ok(folder),
            #[cfg(not(any(target_os = "ios", target_os = "macos")))]
            Self::Std(folder) => Ok(folder),
            #[cfg(target_os = "android")]
            Self::Picked(folder) => Ok(folder),
            #[cfg(not(any(target_os = "ios", target_os = "macos")))]
            Self::Unsupported(reason) => Err(DocumentFolderError::Io {
                path: String::new(),
                reason: format!("no document folder: {reason}"),
            }),
        }
    }
}

impl DocumentFolderEffects for DocumentFolderCapability {
    fn open(&self) -> Result<FolderInfo, DocumentFolderError> {
        let info = self.folder.effects()?.open()?;
        self.folder.watch();
        Ok(info)
    }

    fn list(&self, folder: FolderPath) -> Result<Vec<FolderEntry>, DocumentFolderError> {
        self.folder.effects()?.list(folder)
    }

    fn read(&self, path: FolderPath) -> Result<Vec<u8>, DocumentFolderError> {
        self.folder.effects()?.read(path)
    }

    fn write(
        &self,
        path: FolderPath,
        bytes: Vec<u8>,
        mode: WriteMode,
    ) -> Result<(), DocumentFolderError> {
        self.folder.effects()?.write(path, bytes, mode)
    }

    fn write_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
        bytes: Vec<u8>,
    ) -> Result<CheckedWrite, DocumentFolderError> {
        self.folder
            .effects()?
            .write_if_unchanged(path, expected, bytes)
    }

    fn remove_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
    ) -> Result<CheckedRemoval, DocumentFolderError> {
        self.folder.effects()?.remove_if_unchanged(path, expected)
    }

    fn apply(&self, ops: Vec<FolderOp>) -> Result<(), DocumentFolderError> {
        self.folder.effects()?.apply(ops)
    }

    fn conflict_versions(
        &self,
        path: FolderPath,
    ) -> Result<Vec<ConflictVersion>, DocumentFolderError> {
        self.folder.effects()?.conflict_versions(path)
    }

    fn resolve_conflicts(&self, path: FolderPath) -> Result<(), DocumentFolderError> {
        self.folder.effects()?.resolve_conflicts(path)
    }

    fn folder_path(&self) -> Result<String, DocumentFolderError> {
        self.folder.effects()?.folder_path()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a listing leaves hidden names out and shows iCloud's
    // placeholder of a file not yet downloaded as that file.
    #[test]
    fn a_placeholder_is_its_file_not_downloaded() {
        let root = FolderPath::root();
        let entry = |name| entry_of_name(&root, name, EntryKind::File, true, false);
        assert_eq!(
            entry(".Ideas.md.icloud").map(|entry| (entry.path.to_string(), entry.is_downloaded)),
            Some(("Ideas.md".to_string(), false))
        );
        assert_eq!(
            entry("Ideas.md").map(|entry| (entry.path.to_string(), entry.is_downloaded)),
            Some(("Ideas.md".to_string(), true))
        );
        assert_eq!(entry(".DS_Store"), None);
        assert_eq!(entry(".icloud"), None);
    }

    // Scenario: a path inside the folder is relative and plain; the root is
    // the folder itself and holds every other path.
    #[test]
    fn a_folder_path_is_relative_and_plain() {
        for valid in [
            "",
            "Ideas.md",
            "Deleted/Ideas.md",
            "Ideas.art/12.svg",
            ".Ideas.md.icloud",
        ] {
            assert!(FolderPath::try_new(valid).is_ok(), "{valid:?}");
        }
        for invalid in ["/Ideas.md", "Ideas/", "a//b", "./a", "a/../b", ".."] {
            assert!(FolderPath::try_new(invalid).is_err(), "{invalid:?}");
        }
        let drawing =
            FolderPath::try_new("Ideas.art/12.svg").unwrap_or_else(|_| FolderPath::root());
        assert_eq!(drawing.name(), "12.svg");
        assert_eq!(
            drawing.parent().map(|parent| parent.to_string()),
            Some("Ideas.art".to_string())
        );
        assert!(drawing.is_inside(&FolderPath::root()));
        assert!(drawing.is_inside(&FolderPath("Ideas.art".to_string())));
        assert!(!drawing.is_inside(&FolderPath("Ideas".to_string())));
        assert_eq!(FolderPath::root().parent(), None);
    }
}
