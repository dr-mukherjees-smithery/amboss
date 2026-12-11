//! A folder in memory for command-line tools and tests: a map of paths to
//! bytes and the conflict versions iCloud would keep. A scenario plays the
//! other devices: [`MockDocumentFolder::another_device_wrote`] lands bytes
//! and reports the change as the watcher would;
//! [`MockDocumentFolder::add_conflict_version`] keeps a crossing write
//! beside the file; [`MockDocumentFolder::land_on_next_write`] lands bytes
//! between a caller's read and its write or checked removal;
//! [`MockDocumentFolder::fail_next_write`], [`MockDocumentFolder::fail_writes`],
//! [`MockDocumentFolder::fail_next_move`] and
//! [`MockDocumentFolder::fail_next_removal`] make a change of the folder fail
//! – storage full, a grant revoked, a coordinator busy.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use crate::document_folder::apply_in_order;
use crate::{
    CheckedRemoval, CheckedWrite, ConflictVersion, DocumentFolderEffects, DocumentFolderError,
    DocumentFolderEvent, EntryKind, FolderEntry, FolderInfo, FolderLocation, FolderOp, FolderPath,
    WriteMode,
};

/// Where a mock reports its platform events: the process registry by default, a
/// closure of the test's own when it must not touch that registry.
pub type EventReporter = Arc<dyn Fn(DocumentFolderEvent) + Send + Sync>;

/// Where the mock's files would lie: a folder that exists nowhere.
pub const MOCK_FOLDER: &str = "/mock-document-folder";

#[derive(Default)]
struct Files {
    files: BTreeMap<FolderPath, Vec<u8>>,
    /// Folders made empty; a folder holding a file exists without an entry.
    folders: BTreeSet<FolderPath>,
    conflicts: HashMap<FolderPath, Vec<ConflictVersion>>,
    /// Bytes iCloud puts on the device as the conflict versions of their
    /// path are asked for ([`MockDocumentFolder::land_on_next_conflict_versions`]),
    /// once.
    landing: Option<(FolderPath, Vec<u8>)>,
    /// Bytes another device puts at their path the moment the next write or
    /// checked removal of it begins
    /// ([`MockDocumentFolder::land_on_next_write`]), once.
    landing_on_write: BTreeMap<FolderPath, Vec<u8>>,
    /// Every write if unchanged, with its answer.
    checked: Vec<(FolderPath, CheckedWrite)>,
    /// Every removal if unchanged, with its answer.
    checked_removals: Vec<(FolderPath, CheckedRemoval)>,
    /// The failures planned for the folder's changes, in the order planned.
    failing: Vec<PlannedFailure>,
}

/// Which change of the folder a planned failure hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// `write`, `write_if_unchanged` of the path.
    Write,
    /// An `apply`'s move from the path.
    Move,
    /// `remove_if_unchanged` of the path, an `apply`'s removal of it.
    Removal,
}

/// A failure a test planned: the change it hits, the path, the error, and
/// whether it fails once or until cleared.
struct PlannedFailure {
    change: Change,
    path: FolderPath,
    error: DocumentFolderError,
    once: bool,
}

impl Files {
    /// The failure planned for `change` of `path`, if any; one planned once
    /// is used up.
    fn planned_failure(
        &mut self,
        change: Change,
        path: &FolderPath,
    ) -> Option<DocumentFolderError> {
        let index = self
            .failing
            .iter()
            .position(|planned| planned.change == change && planned.path == *path)?;
        let planned = self.failing.get(index)?;
        if planned.once {
            Some(self.failing.remove(index).error)
        } else {
            Some(planned.error.clone())
        }
    }

    /// The bytes set to land on the next write of `path` are there now.
    fn land_before_write(&mut self, path: &FolderPath) {
        if let Some(bytes) = self.landing_on_write.remove(path) {
            self.files.insert(path.clone(), bytes);
        }
    }

    fn is_folder(&self, path: &FolderPath) -> bool {
        path.is_root()
            || self.folders.contains(path)
            || self.files.keys().any(|file| file.is_inside(path))
            || self.folders.iter().any(|folder| folder.is_inside(path))
    }

    fn exists(&self, path: &FolderPath) -> bool {
        self.files.contains_key(path) || self.is_folder(path)
    }

    fn make_folders_of(&mut self, path: &FolderPath) {
        let mut parent = path.parent();
        while let Some(folder) = parent.filter(|folder| !folder.is_root()) {
            parent = folder.parent();
            self.folders.insert(folder);
        }
    }

    /// `path` itself, or what lies inside it moved under `to`.
    fn rebased(path: &FolderPath, from: &FolderPath, to: &FolderPath) -> FolderPath {
        if path == from {
            return to.clone();
        }
        let rest = path
            .as_str()
            .strip_prefix(from.as_str())
            .unwrap_or_default();
        FolderPath(format!("{to}{rest}"))
    }

    fn run(&mut self, op: &FolderOp) -> Result<(), DocumentFolderError> {
        match op {
            FolderOp::Move {
                from,
                to,
                missing_ok,
            } => {
                if let Some(error) = self.planned_failure(Change::Move, from) {
                    return Err(error);
                }
                if !self.exists(from) {
                    return missing(from, *missing_ok);
                }
                if self.exists(to) {
                    return Err(DocumentFolderError::Exists {
                        path: to.to_string(),
                    });
                }
                self.make_folders_of(to);
                let moves = |path: &FolderPath| path == from || path.is_inside(from);
                let files: Vec<FolderPath> = self
                    .files
                    .keys()
                    .filter(|path| moves(path))
                    .cloned()
                    .collect();
                for path in files {
                    if let Some(bytes) = self.files.remove(&path) {
                        self.files.insert(Self::rebased(&path, from, to), bytes);
                    }
                }
                let folders: Vec<FolderPath> = self
                    .folders
                    .iter()
                    .filter(|path| moves(path))
                    .cloned()
                    .collect();
                for path in folders {
                    self.folders.remove(&path);
                    self.folders.insert(Self::rebased(&path, from, to));
                }
                if let Some(versions) = self.conflicts.remove(from) {
                    self.conflicts.insert(to.clone(), versions);
                }
                Ok(())
            }
            FolderOp::Remove { path, missing_ok } => {
                if let Some(error) = self.planned_failure(Change::Removal, path) {
                    return Err(error);
                }
                if !self.exists(path) {
                    return missing(path, *missing_ok);
                }
                self.files
                    .retain(|file, _| file != path && !file.is_inside(path));
                self.folders
                    .retain(|folder| folder != path && !folder.is_inside(path));
                self.conflicts.remove(path);
                Ok(())
            }
        }
    }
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

/// A gate a test closes to hold the mock's calls of one kind inside the
/// capability – a read still running while the app goes on, a write in
/// flight – and opens to let them return. Cloned handles share the gate.
#[derive(Clone, Default)]
pub struct FolderHold(Arc<(Mutex<Gate>, std::sync::Condvar)>);

/// A gate's state: closed or open, and the calls waiting in it.
#[derive(Default)]
struct Gate {
    held: bool,
    waiting: usize,
}

impl FolderHold {
    /// From now on the calls wait inside the mock.
    pub fn hold(&self) {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner).held = true;
    }

    /// The waiting calls, and every later one, return.
    pub fn release(&self) {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner).held = false;
        self.0.1.notify_all();
    }

    /// How many calls wait in the gate right now.
    pub fn waiting(&self) -> usize {
        self.0
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .waiting
    }

    /// Waits until a call waits in the gate, at most `timeout`; whether one
    /// does. A test holds the gate, lets the app go on, and asks this
    /// before it looks at the app – instead of sleeping and hoping.
    pub fn wait_for_call(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut gate = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        while gate.waiting == 0 {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            gate = self
                .0
                .1
                .wait_timeout(gate, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    fn wait(&self) {
        let mut gate = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !gate.held {
            return;
        }
        gate.waiting += 1;
        self.0.1.notify_all();
        while gate.held {
            gate = self.0.1.wait(gate).unwrap_or_else(PoisonError::into_inner);
        }
        gate.waiting -= 1;
        self.0.1.notify_all();
    }
}

pub struct MockDocumentFolder {
    files: Mutex<Files>,
    /// The gates of the reads (`list`, `read`, `conflict_versions`) and of
    /// the writes (every method that changes the folder).
    reads: FolderHold,
    writes: FolderHold,
    report: EventReporter,
    /// Where `open` says the folder lies: a folder of this device unless a
    /// test names another ([`MockDocumentFolder::located`]).
    location: FolderLocation,
}

impl Default for MockDocumentFolder {
    fn default() -> Self {
        Self::reporting_to(Arc::new(crate::platform_events::report))
    }
}

impl std::fmt::Debug for MockDocumentFolder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MockDocumentFolder")
    }
}

impl MockDocumentFolder {
    /// A mock whose platform events go to `report` instead of the process
    /// registry.
    pub fn reporting_to(report: EventReporter) -> Self {
        Self {
            files: Mutex::new(Files::default()),
            reads: FolderHold::default(),
            writes: FolderHold::default(),
            report,
            location: FolderLocation::Local,
        }
    }

    /// The mock opens as lying at `location` – a picked folder, iCloud – for
    /// a test of what the app does there.
    pub fn located(self, location: FolderLocation) -> Self {
        Self { location, ..self }
    }

    /// The gate of the reads: closed, a `list`, `read` or
    /// `conflict_versions` waits inside the mock – a read still running.
    pub fn reads(&self) -> FolderHold {
        self.reads.clone()
    }

    /// The gate of the writes: closed, a write, checked write, removal,
    /// `apply` or `resolve_conflicts` waits inside the mock before it
    /// touches the folder – a write in flight.
    pub fn writes(&self) -> FolderHold {
        self.writes.clone()
    }

    fn with_files<T>(&self, use_files: impl FnOnce(&mut Files) -> T) -> T {
        use_files(&mut self.files.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Another device wrote `bytes` to `path` (iCloud brought them): the
    /// file holds them now, and the change is reported as the watcher would.
    pub fn another_device_wrote(&self, path: FolderPath, bytes: Vec<u8>) {
        self.with_files(|files| {
            files.make_folders_of(&path);
            files.files.insert(path.clone(), bytes);
        });
        (self.report)(DocumentFolderEvent::Changed(path));
    }

    /// Another device's write crossed this one's: iCloud keeps it beside
    /// the file as a conflict version, and reports the file gained one.
    pub fn add_conflict_version(&self, path: FolderPath, version: ConflictVersion) {
        self.with_files(|files| {
            files
                .conflicts
                .entry(path.clone())
                .or_default()
                .push(version)
        });
        (self.report)(DocumentFolderEvent::Changed(path));
    }

    /// iCloud puts `bytes` on the device at `path` the moment the conflict
    /// versions of `path` are asked for – after a read, before the next
    /// write. Unreported, as iCloud's landing would be until the watcher
    /// caught up.
    pub fn land_on_next_conflict_versions(&self, path: FolderPath, bytes: Vec<u8>) {
        self.with_files(|files| files.landing = Some((path, bytes)));
    }

    /// Another device writes `bytes` to `path` the moment this app's next
    /// write or checked removal of it begins – after the app read the file,
    /// before it writes or removes.
    /// Unreported, as a change the watcher has not caught up with; once.
    pub fn land_on_next_write(&self, path: FolderPath, bytes: Vec<u8>) {
        self.with_files(|files| files.landing_on_write.insert(path, bytes));
    }

    /// The next write of `path` (`write`, `write_if_unchanged`) fails with
    /// `error`, once; nothing is written. A test of a job whose run
    /// fails: `DocumentFolderError::Io` for one that may pass,
    /// `DocumentFolderError::Lasting` for storage full or a grant revoked.
    pub fn fail_next_write(&self, path: FolderPath, error: DocumentFolderError) {
        self.plan_failure(Change::Write, path, error, true);
    }

    /// Every write of `path` fails with `error` until
    /// [`Self::clear_failures`]: the disk stays full, the grant stays gone.
    pub fn fail_writes(&self, path: FolderPath, error: DocumentFolderError) {
        self.plan_failure(Change::Write, path, error, false);
    }

    /// The next move from `from` (an [`DocumentFolderEffects::apply`]'s
    /// [`FolderOp::Move`]) fails with `error`, once; the run stops there, as
    /// a real folder's: `DocumentFolderError::Stopped` with the moves done
    /// before it.
    pub fn fail_next_move(&self, from: FolderPath, error: DocumentFolderError) {
        self.plan_failure(Change::Move, from, error, true);
    }

    /// The next removal of `path` (`remove_if_unchanged`, an `apply`'s
    /// [`FolderOp::Remove`]) fails with `error`, once; nothing is removed.
    pub fn fail_next_removal(&self, path: FolderPath, error: DocumentFolderError) {
        self.plan_failure(Change::Removal, path, error, true);
    }

    /// No planned failure is left: the folder works again.
    pub fn clear_failures(&self) {
        self.with_files(|files| files.failing.clear());
    }

    fn plan_failure(
        &self,
        change: Change,
        path: FolderPath,
        error: DocumentFolderError,
        once: bool,
    ) {
        self.with_files(|files| {
            files.failing.push(PlannedFailure {
                change,
                path,
                error,
                once,
            })
        });
    }

    /// Every [`DocumentFolderEffects::write_if_unchanged`] so far, in order:
    /// its path and its answer.
    pub fn writes_if_unchanged(&self) -> Vec<(FolderPath, CheckedWrite)> {
        self.with_files(|files| files.checked.clone())
    }

    /// Every [`DocumentFolderEffects::remove_if_unchanged`] so far, in
    /// order: its path and its answer.
    pub fn removals_if_unchanged(&self) -> Vec<(FolderPath, CheckedRemoval)> {
        self.with_files(|files| files.checked_removals.clone())
    }

    /// The bytes at `path`, for a scenario's assert.
    pub fn bytes_of(&self, path: &FolderPath) -> Option<Vec<u8>> {
        self.with_files(|files| files.files.get(path).cloned())
    }

    /// Every file's path, in order.
    pub fn paths(&self) -> Vec<FolderPath> {
        self.with_files(|files| files.files.keys().cloned().collect())
    }
}

impl DocumentFolderEffects for MockDocumentFolder {
    fn open(&self) -> Result<FolderInfo, DocumentFolderError> {
        Ok(FolderInfo {
            location: self.location,
        })
    }

    fn list(&self, folder: FolderPath) -> Result<Vec<FolderEntry>, DocumentFolderError> {
        self.reads.wait();
        self.with_files(|files| {
            if !files.is_folder(&folder) {
                return Err(DocumentFolderError::NotFound {
                    path: folder.to_string(),
                });
            }
            let child = |path: &FolderPath| -> Option<FolderPath> {
                let rest = if folder.is_root() {
                    path.as_str()
                } else {
                    path.as_str()
                        .strip_prefix(folder.as_str())?
                        .strip_prefix('/')?
                };
                let name = rest
                    .split('/')
                    .next()
                    .filter(|name| !name.is_empty() && !name.starts_with('.'))?;
                folder.join(name).ok()
            };
            let mut entries: BTreeMap<FolderPath, FolderEntry> = BTreeMap::new();
            for path in files.files.keys().chain(files.folders.iter()) {
                if let Some(path) = child(path) {
                    let kind = if files.files.contains_key(&path) {
                        EntryKind::File
                    } else {
                        EntryKind::Folder
                    };
                    let has_unresolved_conflicts = files
                        .conflicts
                        .get(&path)
                        .is_some_and(|versions| !versions.is_empty());
                    entries.insert(
                        path.clone(),
                        FolderEntry {
                            path,
                            kind,
                            is_downloaded: true,
                            has_unresolved_conflicts,
                        },
                    );
                }
            }
            Ok(entries.into_values().collect())
        })
    }

    fn read(&self, path: FolderPath) -> Result<Vec<u8>, DocumentFolderError> {
        self.reads.wait();
        self.with_files(|files| {
            files
                .files
                .get(&path)
                .cloned()
                .ok_or(DocumentFolderError::NotFound {
                    path: path.to_string(),
                })
        })
    }

    fn write(
        &self,
        path: FolderPath,
        bytes: Vec<u8>,
        mode: WriteMode,
    ) -> Result<(), DocumentFolderError> {
        self.writes.wait();
        self.with_files(|files| {
            if let Some(error) = files.planned_failure(Change::Write, &path) {
                return Err(error);
            }
            if path.is_root() || files.is_folder(&path) {
                return Err(DocumentFolderError::InvalidPath {
                    reason: format!("'{path}' is a folder"),
                });
            }
            files.land_before_write(&path);
            if mode == WriteMode::CreateNew && files.files.contains_key(&path) {
                return Err(DocumentFolderError::Exists {
                    path: path.to_string(),
                });
            }
            files.make_folders_of(&path);
            files.files.insert(path, bytes);
            Ok(())
        })
    }

    fn write_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
        bytes: Vec<u8>,
    ) -> Result<CheckedWrite, DocumentFolderError> {
        self.writes.wait();
        self.with_files(|files| {
            if let Some(error) = files.planned_failure(Change::Write, &path) {
                return Err(error);
            }
            files.land_before_write(&path);
            let Some(current) = files.files.get(&path) else {
                return Err(DocumentFolderError::NotFound {
                    path: path.to_string(),
                });
            };
            let checked = if *current == expected {
                files.files.insert(path.clone(), bytes);
                CheckedWrite::Written
            } else {
                CheckedWrite::Changed(current.clone())
            };
            files.checked.push((path, checked.clone()));
            Ok(checked)
        })
    }

    fn remove_if_unchanged(
        &self,
        path: FolderPath,
        expected: Vec<u8>,
    ) -> Result<CheckedRemoval, DocumentFolderError> {
        self.writes.wait();
        self.with_files(|files| {
            if let Some(error) = files.planned_failure(Change::Removal, &path) {
                return Err(error);
            }
            files.land_before_write(&path);
            let Some(current) = files.files.get(&path) else {
                return Err(DocumentFolderError::NotFound {
                    path: path.to_string(),
                });
            };
            let checked = if *current == expected {
                files.files.remove(&path);
                files.conflicts.remove(&path);
                CheckedRemoval::Removed
            } else {
                CheckedRemoval::Changed(current.clone())
            };
            files.checked_removals.push((path, checked.clone()));
            Ok(checked)
        })
    }

    fn apply(&self, ops: Vec<FolderOp>) -> Result<(), DocumentFolderError> {
        self.writes.wait();
        self.with_files(|files| apply_in_order(&ops, |op| files.run(op)))
    }

    fn conflict_versions(
        &self,
        path: FolderPath,
    ) -> Result<Vec<ConflictVersion>, DocumentFolderError> {
        self.reads.wait();
        self.with_files(|files| {
            if let Some((landing, bytes)) = files.landing.take() {
                if landing == path {
                    files.files.insert(landing, bytes);
                } else {
                    files.landing = Some((landing, bytes));
                }
            }
            Ok(files.conflicts.get(&path).cloned().unwrap_or_default())
        })
    }

    fn resolve_conflicts(&self, path: FolderPath) -> Result<(), DocumentFolderError> {
        self.writes.wait();
        self.with_files(|files| files.conflicts.remove(&path));
        Ok(())
    }

    fn folder_path(&self) -> Result<String, DocumentFolderError> {
        Ok(MOCK_FOLDER.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::std_folder::tests::path;

    fn quiet() -> (MockDocumentFolder, Arc<Mutex<Vec<DocumentFolderEvent>>>) {
        let reported = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&reported);
        let mock = MockDocumentFolder::reporting_to(Arc::new(move |event| {
            into.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(event);
        }));
        (mock, reported)
    }

    // Scenario: the mock opens as a folder of this device, or where the test
    // says it lies.
    #[test]
    fn the_mock_opens_where_the_test_says() {
        let (mock, _) = quiet();
        assert_eq!(
            mock.open().map(|info| info.location),
            Ok(FolderLocation::Local)
        );
        let picked = quiet().0.located(FolderLocation::Picked);
        assert_eq!(
            picked.open().map(|info| info.location),
            Ok(FolderLocation::Picked)
        );
    }

    // Scenario: another device's write lands and is reported; a crossing
    // write is kept as a conflict version, flagged in the listing, reported,
    // and gone once resolved.
    #[test]
    fn another_devices_write_and_conflict_are_reported() {
        let (mock, reported) = quiet();
        let ideas = path("Ideas.md");
        mock.another_device_wrote(ideas.clone(), b"theirs".to_vec());
        assert_eq!(mock.read(ideas.clone()), Ok(b"theirs".to_vec()));
        let version = ConflictVersion {
            bytes: b"crossing".to_vec(),
            modified_ms: Some(5),
            saving_device: Some("iPad".to_string()),
        };
        mock.add_conflict_version(ideas.clone(), version.clone());
        assert_eq!(
            mock.list(FolderPath::root()).map(|entries| entries
                .iter()
                .map(|entry| entry.has_unresolved_conflicts)
                .collect::<Vec<_>>()),
            Ok(vec![true])
        );
        assert_eq!(mock.conflict_versions(ideas.clone()), Ok(vec![version]));
        assert_eq!(mock.resolve_conflicts(ideas.clone()), Ok(()));
        assert_eq!(mock.conflict_versions(ideas.clone()), Ok(vec![]));
        assert_eq!(
            *reported.lock().unwrap_or_else(PoisonError::into_inner),
            vec![
                DocumentFolderEvent::Changed(ideas.clone()),
                DocumentFolderEvent::Changed(ideas),
            ]
        );
    }

    // Scenario: bytes set to land arrive the moment the conflict versions of
    // their path are asked for, once – after a read, before the next write.
    #[test]
    fn landing_bytes_arrive_with_the_next_conflict_versions() {
        let (mock, _) = quiet();
        let ideas = path("Ideas.md");
        assert_eq!(
            mock.write(ideas.clone(), b"mine".to_vec(), WriteMode::Replace),
            Ok(())
        );
        mock.land_on_next_conflict_versions(ideas.clone(), b"theirs".to_vec());
        assert_eq!(mock.conflict_versions(path("Other.md")), Ok(vec![]));
        assert_eq!(mock.read(ideas.clone()), Ok(b"mine".to_vec()));
        assert_eq!(mock.conflict_versions(ideas.clone()), Ok(vec![]));
        assert_eq!(mock.read(ideas), Ok(b"theirs".to_vec()));
    }

    // Scenario: a write if unchanged replaces a file that holds what the
    // caller expected; bytes set to land on the next write arrive first, once
    // (another device's write between the caller's read and its write): the
    // write answers them, the file keeps them. A missing file is not found.
    // Every call is recorded with its answer.
    #[test]
    fn a_write_if_unchanged_finds_what_landed_before_it() {
        let (mock, reported) = quiet();
        let ideas = path("Ideas.md");
        assert_eq!(
            mock.write(ideas.clone(), b"read".to_vec(), WriteMode::Replace),
            Ok(())
        );
        assert_eq!(
            mock.write_if_unchanged(ideas.clone(), b"read".to_vec(), b"mine".to_vec()),
            Ok(CheckedWrite::Written)
        );
        assert_eq!(mock.read(ideas.clone()), Ok(b"mine".to_vec()));

        mock.land_on_next_write(ideas.clone(), b"theirs".to_vec());
        assert_eq!(
            mock.write_if_unchanged(ideas.clone(), b"mine".to_vec(), b"mine again".to_vec()),
            Ok(CheckedWrite::Changed(b"theirs".to_vec()))
        );
        assert_eq!(mock.read(ideas.clone()), Ok(b"theirs".to_vec()));
        assert_eq!(
            mock.write_if_unchanged(ideas.clone(), b"theirs".to_vec(), b"merged".to_vec()),
            Ok(CheckedWrite::Written),
            "landed once"
        );
        assert_eq!(
            mock.write_if_unchanged(path("Gone.md"), vec![], vec![]),
            Err(DocumentFolderError::NotFound {
                path: "Gone.md".to_string()
            })
        );
        assert_eq!(
            mock.writes_if_unchanged(),
            vec![
                (ideas.clone(), CheckedWrite::Written),
                (ideas.clone(), CheckedWrite::Changed(b"theirs".to_vec())),
                (ideas.clone(), CheckedWrite::Written),
            ]
        );
        assert!(
            reported
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty(),
            "a landing is not reported"
        );

        mock.land_on_next_write(ideas.clone(), b"lost".to_vec());
        assert_eq!(
            mock.write(ideas.clone(), b"plain".to_vec(), WriteMode::Replace),
            Ok(())
        );
        assert_eq!(
            mock.read(ideas),
            Ok(b"plain".to_vec()),
            "a plain write covers it"
        );
    }

    // Scenario: a removal if unchanged removes a file that holds what the
    // caller expected; bytes set to land on the next write arrive before a
    // removal too, once (another device's write between the caller's read
    // and its removal): the removal answers them, the file keeps them. A
    // missing file is not found, a folder is no file and stays. Every call
    // is recorded with its answer.
    #[test]
    fn a_removal_if_unchanged_finds_what_landed_before_it() {
        let (mock, reported) = quiet();
        let drawing = path("Ideas.art/kq3fx2ab.svg");
        assert_eq!(
            mock.write(drawing.clone(), b"read".to_vec(), WriteMode::Replace),
            Ok(())
        );
        mock.land_on_next_write(drawing.clone(), b"theirs".to_vec());
        assert_eq!(
            mock.remove_if_unchanged(drawing.clone(), b"read".to_vec()),
            Ok(CheckedRemoval::Changed(b"theirs".to_vec()))
        );
        assert_eq!(mock.read(drawing.clone()), Ok(b"theirs".to_vec()));
        assert_eq!(
            mock.remove_if_unchanged(path("Ideas.art"), vec![]),
            Err(DocumentFolderError::NotFound {
                path: "Ideas.art".to_string()
            })
        );
        assert_eq!(mock.read(drawing.clone()), Ok(b"theirs".to_vec()));

        assert_eq!(
            mock.remove_if_unchanged(drawing.clone(), b"theirs".to_vec()),
            Ok(CheckedRemoval::Removed),
            "landed once"
        );
        assert_eq!(mock.bytes_of(&drawing), None);
        assert_eq!(
            mock.remove_if_unchanged(drawing.clone(), b"theirs".to_vec()),
            Err(DocumentFolderError::NotFound {
                path: "Ideas.art/kq3fx2ab.svg".to_string()
            })
        );
        assert_eq!(
            mock.removals_if_unchanged(),
            vec![
                (drawing.clone(), CheckedRemoval::Changed(b"theirs".to_vec())),
                (drawing, CheckedRemoval::Removed),
            ]
        );
        assert!(
            reported
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty(),
            "neither a landing nor a removal is reported"
        );
    }

    // Scenario: the mock keeps the contract a real folder keeps: a new file
    // never replaces one, a move never replaces, a folder moves and goes
    // with what it holds, the listing shows the folder's own entries.
    #[test]
    fn the_mock_keeps_the_folders_contract() {
        let (mock, _) = quiet();
        for file in ["Ideas.md", "Ideas.art/1.svg", "Ideas.art/2.svg", "Plans.md"] {
            assert_eq!(
                mock.write(path(file), file.as_bytes().to_vec(), WriteMode::CreateNew),
                Ok(())
            );
        }
        assert!(matches!(
            mock.write(path("Plans.md"), vec![], WriteMode::CreateNew),
            Err(DocumentFolderError::Exists { .. })
        ));
        assert_eq!(
            mock.apply(vec![
                FolderOp::Move {
                    from: path("Ideas.md"),
                    to: path("Deleted/Ideas.md"),
                    missing_ok: false
                },
                FolderOp::Move {
                    from: path("Ideas.art"),
                    to: path("Deleted/Ideas.art"),
                    missing_ok: true
                },
                FolderOp::Remove {
                    path: path("Plans.art"),
                    missing_ok: true
                },
            ]),
            Ok(())
        );
        assert_eq!(
            mock.read(path("Deleted/Ideas.art/2.svg")),
            Ok(b"Ideas.art/2.svg".to_vec())
        );
        assert!(matches!(
            mock.apply(vec![FolderOp::Move {
                from: path("Plans.md"),
                to: path("Deleted/Ideas.md"),
                missing_ok: false
            }]),
            Err(DocumentFolderError::Stopped { done: 0, .. })
        ));
        let listed = |folder: &str| -> Vec<(String, EntryKind)> {
            mock.list(path(folder))
                .unwrap_or_default()
                .into_iter()
                .map(|entry| (entry.path.to_string(), entry.kind))
                .collect()
        };
        assert_eq!(
            listed(""),
            vec![
                ("Deleted".to_string(), EntryKind::Folder),
                ("Plans.md".to_string(), EntryKind::File)
            ]
        );
        assert_eq!(
            listed("Deleted"),
            vec![
                ("Deleted/Ideas.art".to_string(), EntryKind::Folder),
                ("Deleted/Ideas.md".to_string(), EntryKind::File)
            ]
        );
        assert_eq!(
            mock.apply(vec![FolderOp::Remove {
                path: path("Deleted"),
                missing_ok: false
            }]),
            Ok(())
        );
        assert_eq!(mock.paths(), vec![path("Plans.md")]);
        assert!(matches!(
            mock.list(path("Deleted")),
            Err(DocumentFolderError::NotFound { .. })
        ));
    }

    // Scenario: a test makes the folder's changes fail. The next write of
    // a file fails as storage full – nothing written, the file as it
    // was – and the one after it lands; a checked write fails the same way.
    // Writes failing until cleared: every write and checked write of that
    // file fails, another file's write lands; cleared, it lands again. A
    // move planned to fail stops the run there, after the moves before it,
    // once. A removal planned to fail removes nothing, once.
    #[test]
    fn a_planned_failure_fails_the_change_and_leaves_the_folder() {
        let (mock, _) = quiet();
        let ideas = path("Ideas.md");
        let full = || DocumentFolderError::Lasting {
            path: "Ideas.md".to_string(),
            cause: crate::LastingCause::NoSpace,
            reason: "the disk is full".to_string(),
        };
        let busy = || DocumentFolderError::Io {
            path: "Ideas.md".to_string(),
            reason: "busy".to_string(),
        };
        assert_eq!(
            mock.write(ideas.clone(), b"one".to_vec(), WriteMode::Replace),
            Ok(())
        );
        mock.fail_next_write(ideas.clone(), full());
        assert_eq!(
            mock.write(ideas.clone(), b"two".to_vec(), WriteMode::Replace),
            Err(full())
        );
        assert_eq!(mock.bytes_of(&ideas), Some(b"one".to_vec()));
        assert_eq!(
            mock.write(ideas.clone(), b"two".to_vec(), WriteMode::Replace),
            Ok(())
        );
        mock.fail_next_write(ideas.clone(), busy());
        assert_eq!(
            mock.write_if_unchanged(ideas.clone(), b"two".to_vec(), b"three".to_vec()),
            Err(busy())
        );
        assert_eq!(mock.bytes_of(&ideas), Some(b"two".to_vec()));

        mock.fail_writes(ideas.clone(), full());
        for _ in 0..2 {
            assert_eq!(
                mock.write(ideas.clone(), b"three".to_vec(), WriteMode::Replace),
                Err(full())
            );
        }
        assert_eq!(
            mock.write_if_unchanged(ideas.clone(), b"two".to_vec(), b"three".to_vec()),
            Err(full())
        );
        assert_eq!(
            mock.write(path("Plans.md"), vec![1], WriteMode::Replace),
            Ok(())
        );
        mock.clear_failures();
        assert_eq!(
            mock.write_if_unchanged(ideas.clone(), b"two".to_vec(), b"three".to_vec()),
            Ok(CheckedWrite::Written)
        );

        let moved = |from: &str, to: &str| FolderOp::Move {
            from: path(from),
            to: path(to),
            missing_ok: false,
        };
        mock.fail_next_move(path("Plans.md"), busy());
        assert_eq!(
            mock.apply(vec![
                moved("Ideas.md", "Deleted/Ideas.md"),
                moved("Plans.md", "Deleted/Plans.md"),
            ]),
            Err(DocumentFolderError::Stopped {
                done: 1,
                error: Box::new(busy())
            })
        );
        assert_eq!(
            mock.paths(),
            vec![path("Deleted/Ideas.md"), path("Plans.md")]
        );
        assert_eq!(
            mock.apply(vec![moved("Plans.md", "Deleted/Plans.md")]),
            Ok(())
        );

        let plans = path("Deleted/Plans.md");
        mock.fail_next_removal(plans.clone(), full());
        assert_eq!(
            mock.remove_if_unchanged(plans.clone(), vec![1]),
            Err(full())
        );
        assert_eq!(mock.bytes_of(&plans), Some(vec![1]));
        assert_eq!(
            mock.remove_if_unchanged(plans, vec![1]),
            Ok(CheckedRemoval::Removed)
        );
    }

    // Scenario: a test closes the reads' gate: a read waits inside the
    // folder – the test sees it waiting, no sleep – while a write goes
    // through; the gate opened, the read returns what the folder holds then,
    // and nothing waits any more. An open gate holds no call.
    #[test]
    fn a_held_read_waits_inside_the_folder_while_a_write_goes_through() {
        let folder = Arc::new(MockDocumentFolder::reporting_to(Arc::new(|_| {})));
        let path = FolderPath::try_new("held.md").expect("a path");
        folder
            .write(path.clone(), b"first".to_vec(), WriteMode::Replace)
            .expect("written");
        folder.reads().hold();
        let (reading, read_path) = (Arc::clone(&folder), path.clone());
        assert_eq!(folder.reads().waiting(), 0);
        let read = std::thread::spawn(move || reading.read(read_path));
        assert!(
            folder
                .reads()
                .wait_for_call(std::time::Duration::from_secs(1))
        );
        assert_eq!(folder.reads().waiting(), 1);
        assert!(!read.is_finished(), "the read is held");
        folder
            .write(path, b"second".to_vec(), WriteMode::Replace)
            .expect("a write is not held by the reads' gate");
        folder.reads().release();
        assert_eq!(
            read.join().expect("no panic").expect("read"),
            b"second".to_vec()
        );
        assert_eq!(folder.reads().waiting(), 0);
        assert!(
            !folder
                .writes()
                .wait_for_call(std::time::Duration::from_millis(20))
        );
    }
}
