//! The values kept in files (`FileBytes`), run on a fixture app generated
//! like any app: one model (`AlbumModel`) whose photos keep their
//! thumbnails in files beside the store – in a variant's struct and in a
//! named variant's field –, the persistence contract, the failing store's
//! in-memory SQLite and files.

pub mod album_model;

pub mod domain {
    pub use super::album_model;
}

use std::sync::Mutex;
use std::time::{Duration, Instant};

use amboss_capabilities::persistence::{
    FailingPersistence, FailureKind, FileKey, PersistenceEffects,
};
use amboss_core::JobKey;
use amboss_generator::generate_core_api;
use amboss_runtime::{
    LoadedRuntime, MigrationFailure, ModelUpdatePublisher, NoPublisher, Runtime, RuntimeConfig,
    SaveStanding, block_on,
};
use serde::{Deserialize, Serialize};

#[generate_core_api(
    scan: ["tests/album_model"],
    effects: ["amboss_capabilities::persistence"],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum FilesApi {}

type AlbumRuntime = Runtime<AppCore, AppCapabilitiesImpl<FailingPersistence>>;

/// The schema, once: a second runtime on the same store opens it as it is.
fn migrate(connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    let tables: i64 = connection
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
        .map_err(MigrationFailure::from)?;
    if tables > 0 {
        return Ok(());
    }
    connection
        .execute_batch(&declared_schema())
        .map_err(MigrationFailure::from)
}

/// A runtime on `store` – a start of the app.
fn started(store: &FailingPersistence) -> AlbumRuntime {
    let capabilities = AppCapabilitiesImpl::new(store.clone());
    let (runtime, _start) = LoadedRuntime::new(RuntimeConfig::new(migrate), capabilities)
        .expect("the fixture migrates and loads")
        .activate();
    runtime
}

fn run(runtime: &AlbumRuntime, command: AlbumModelCommand) {
    block_on(runtime.process_event(command, &NoPublisher)).expect("the step runs");
}

fn thumbnail(runtime: &AlbumRuntime, id: u64) -> Thumbnail {
    runtime
        .process_query(AlbumModelQuery::Thumbnail(id))
        .expect("the query runs")
        .expect_album_model_thumbnail()
        .expect("a thumbnail")
}

fn missing(runtime: &AlbumRuntime) -> Vec<u64> {
    runtime
        .process_query(AlbumModelQuery::Missing)
        .expect("the query runs")
        .expect_album_model_missing()
        .expect("the missing")
}

fn saved(runtime: &AlbumRuntime) {
    runtime.flush_persistence_now().expect("the save lands");
}

fn files(store: &FailingPersistence) -> Vec<FileKey> {
    let mut keys = store.file_keys().expect("the files listed");
    keys.sort();
    keys
}

fn key_of(bytes: &[u8]) -> FileKey {
    FileKey::of(bytes)
}

/// Remembers every published step's flags.
#[derive(Default)]
struct Told(Mutex<Vec<String>>);

impl ModelUpdatePublisher<AppCore> for Told {
    fn publish(
        &self,
        flags: &[UpdatedModelsFlag],
    ) -> impl std::future::Future<Output = Result<(), ProcessingError>> + Send {
        self.0
            .lock()
            .expect("told lock")
            .extend(flags.iter().map(|flag| format!("{flag:?}")));
        std::future::ready(Ok(()))
    }
}

// Scenario: a photo arrives with its thumbnail and is saved: the thumbnail
// lies in a file of its own, named by its content. The app starts again:
// the photo is there at once, its thumbnail waiting for its file – the
// start reads no file –, and not missing. The runtime's run of the files
// reads it, the album's views are told, and the thumbnail is here.
#[test]
fn a_thumbnail_lies_in_its_file_and_lands_after_the_start() {
    let store = FailingPersistence::new();
    let first = started(&store);
    run(&first, AlbumModelCommand::Receive(1, b"thumb".to_vec()));
    saved(&first);
    drop(first);
    assert_eq!(files(&store), [key_of(b"thumb")]);

    let runtime = started(&store);
    assert_eq!(thumbnail(&runtime, 1), Thumbnail::Loading);
    assert_eq!(
        missing(&runtime),
        Vec::<u64>::new(),
        "waiting is not missing"
    );

    let told = Told::default();
    let ran = runtime.run_due_jobs(0, &told);

    assert_eq!(ran.runs, [JobKey::app_files()], "{ran:?}");
    assert!(ran.failed.is_empty(), "{ran:?}");
    assert_eq!(thumbnail(&runtime, 1), Thumbnail::Here(b"thumb".to_vec()));
    assert_eq!(
        *told.0.lock().expect("told lock"),
        ["AlbumModel".to_string()]
    );
    assert!(!runtime.app_state_save().unsaved, "landing changes no row");
    assert!(runtime.run_due_jobs(0, &told).runs.is_empty(), "read once");
}

// Scenario: the app runs its job thread from the start: the thumbnail
// lands without anyone asking, the app usable meanwhile.
#[test]
fn the_job_thread_lands_the_files_by_itself() {
    let store = FailingPersistence::new();
    let first = started(&store);
    run(&first, AlbumModelCommand::Receive(1, b"thumb".to_vec()));
    saved(&first);
    drop(first);

    let runtime = Arc::new(started(&store));
    run(&runtime, AlbumModelCommand::Receive(2, b"two".to_vec()));
    runtime
        .start_jobs(|| 0, NoPublisher, |_, _: &[ProcessingError]| {})
        .expect("the job thread starts");

    let deadline = Instant::now() + Duration::from_secs(5);
    while thumbnail(&runtime, 1) == Thumbnail::Loading && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(thumbnail(&runtime, 1), Thumbnail::Here(b"thumb".to_vec()));
    assert_eq!(thumbnail(&runtime, 2), Thumbnail::Here(b"two".to_vec()));
}

// Scenario: the photo's name changes and the photo is saved again – its
// thumbnail is not written again. The photo is gone, its last thumbnail
// kept in another variant: the file stays, unwritten. The photo is
// forgotten: once saved, its file is removed.
#[test]
fn an_unchanged_thumbnail_is_not_written_again_and_a_forgotten_one_goes() {
    let store = FailingPersistence::new();
    let runtime = started(&store);
    run(&runtime, AlbumModelCommand::Receive(1, b"thumb".to_vec()));
    saved(&runtime);
    assert_eq!(store.file_writes(), 1);

    run(&runtime, AlbumModelCommand::Rename(1, "renamed".into()));
    saved(&runtime);
    run(&runtime, AlbumModelCommand::Lose(1, 7));
    saved(&runtime);

    assert_eq!(store.file_writes(), 1, "neither change writes the file");
    assert_eq!(files(&store), [key_of(b"thumb")]);

    run(&runtime, AlbumModelCommand::Forget(1));
    assert_eq!(files(&store), [key_of(b"thumb")], "kept until saved");
    saved(&runtime);
    assert_eq!(files(&store), Vec::<FileKey>::new());
}

// Scenario: two photos share a thumbnail – one file. One is forgotten and
// saved: the file stays for the other.
#[test]
fn a_file_named_by_another_value_stays() {
    let store = FailingPersistence::new();
    let runtime = started(&store);
    run(&runtime, AlbumModelCommand::Receive(1, b"same".to_vec()));
    run(&runtime, AlbumModelCommand::Receive(2, b"same".to_vec()));
    saved(&runtime);
    assert_eq!(store.file_writes(), 1);

    run(&runtime, AlbumModelCommand::Forget(1));
    saved(&runtime);

    assert_eq!(files(&store), [key_of(b"same")]);
}

// Scenario: the app is killed between a thumbnail's file and the rows
// naming it: the file landed, the rows did not. The next start finds no
// photo; once its files are read, the file no row names is removed.
#[test]
fn a_kill_between_the_file_and_its_rows_leaves_a_file_the_next_start_removes() {
    let store = FailingPersistence::new();
    let first = started(&store);
    run(&first, AlbumModelCommand::Receive(1, b"thumb".to_vec()));
    store.fail_rows(FailureKind::Passing);
    assert!(first.flush_persistence_now().is_err(), "the rows fail");
    drop(first);
    store.let_writes_land();
    assert_eq!(files(&store), [key_of(b"thumb")], "the file landed");

    let runtime = started(&store);
    assert_eq!(thumbnail(&runtime, 1), Thumbnail::NoPhoto);
    let ran = runtime.run_due_jobs(0, &NoPublisher);

    assert_eq!(ran.runs, [JobKey::app_files()], "{ran:?}");
    assert_eq!(files(&store), Vec::<FileKey>::new());
}

// Scenario: the thumbnail's file is gone – a backup restored without the
// files. The start shows the photo waiting; the read finds no file: the
// thumbnail is absent, missing – to be asked for again –, and the album
// is saved again, so the start after it knows it absent at once.
#[test]
fn a_file_not_there_at_the_start_makes_its_value_absent() {
    let store = FailingPersistence::new();
    let first = started(&store);
    run(&first, AlbumModelCommand::Receive(1, b"thumb".to_vec()));
    saved(&first);
    drop(first);
    store.lose_files();

    let runtime = started(&store);
    assert_eq!(thumbnail(&runtime, 1), Thumbnail::Loading);
    runtime.run_due_jobs(0, &NoPublisher);

    assert_eq!(thumbnail(&runtime, 1), Thumbnail::Absent);
    assert_eq!(missing(&runtime), [1]);
    assert!(runtime.app_state_save().unsaved, "the row is out of date");
    saved(&runtime);
    drop(runtime);
    assert_eq!(thumbnail(&started(&store), 1), Thumbnail::Absent);
}

// Scenario: after a start, before the files are read, the user renames
// the photo and another arrives; the album is saved. The waiting
// thumbnail is saved as its key – its file neither written nor removed –,
// the new one written. The read lands the waiting one.
#[test]
fn a_save_while_the_files_wait_keeps_them() {
    let store = FailingPersistence::new();
    let first = started(&store);
    run(&first, AlbumModelCommand::Receive(1, b"thumb".to_vec()));
    saved(&first);
    drop(first);

    let runtime = started(&store);
    run(&runtime, AlbumModelCommand::Rename(1, "renamed".into()));
    run(&runtime, AlbumModelCommand::Receive(2, b"two".to_vec()));
    saved(&runtime);

    assert_eq!(store.file_writes(), 2, "only the new thumbnail is written");
    let mut expected = vec![key_of(b"thumb"), key_of(b"two")];
    expected.sort();
    assert_eq!(files(&store), expected);
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(thumbnail(&runtime, 1), Thumbnail::Here(b"thumb".to_vec()));
    assert_eq!(files(&store), expected, "the sweep keeps what rows name");
}

// Scenario: before the files are read, the photo arrives again with a new
// thumbnail: the read does not overwrite it. Saved, the old file goes.
#[test]
fn a_value_changed_while_its_file_waits_keeps_its_change() {
    let store = FailingPersistence::new();
    let first = started(&store);
    run(&first, AlbumModelCommand::Receive(1, b"old".to_vec()));
    saved(&first);
    drop(first);

    let runtime = started(&store);
    run(&runtime, AlbumModelCommand::Receive(1, b"new".to_vec()));
    runtime.run_due_jobs(0, &NoPublisher);

    assert_eq!(thumbnail(&runtime, 1), Thumbnail::Here(b"new".to_vec()));
    saved(&runtime);
    assert_eq!(files(&store), [key_of(b"new")]);
}

// Scenario: the storage refuses the thumbnail's file: the save fails as a
// failed transaction does – the standing tells it, the rows are not
// written, so no row names a file that is not there. Once writes land
// again, the next save writes both.
#[test]
fn a_refused_file_fails_the_save() {
    let store = FailingPersistence::new();
    let runtime = started(&store);
    run(&runtime, AlbumModelCommand::Receive(1, b"thumb".to_vec()));
    store.fail_writes(FailureKind::Passing);

    assert!(runtime.flush_persistence_now().is_err());
    assert!(
        matches!(runtime.app_state_save().standing, SaveStanding::NotSaved(_)),
        "{:?}",
        runtime.app_state_save().standing
    );
    assert_eq!(files(&store), Vec::<FileKey>::new());
    store.let_writes_land();
    assert_eq!(
        thumbnail(&started(&store), 1),
        Thumbnail::NoPhoto,
        "no row was written"
    );

    saved(&runtime);
    assert_eq!(files(&store), [key_of(b"thumb")]);
    let again = started(&store);
    again.run_due_jobs(0, &NoPublisher);
    assert_eq!(thumbnail(&again, 1), Thumbnail::Here(b"thumb".to_vec()));
}

// Scenario: a step panics holding the album; the runtime reloads it from
// the store: its thumbnails wait for their files again, and the next run
// of the files lands them.
#[test]
fn a_reloaded_model_reads_its_files_again() {
    let store = FailingPersistence::new();
    let runtime = started(&store);
    run(&runtime, AlbumModelCommand::Receive(1, b"thumb".to_vec()));
    saved(&runtime);
    runtime.run_due_jobs(0, &NoPublisher);

    assert!(block_on(runtime.process_event(AlbumModelCommand::Crash, &NoPublisher)).is_err());
    assert_eq!(thumbnail(&runtime, 1), Thumbnail::Loading);
    let ran = runtime.run_due_jobs(0, &NoPublisher);

    assert_eq!(ran.runs, [JobKey::app_files()], "{ran:?}");
    assert_eq!(thumbnail(&runtime, 1), Thumbnail::Here(b"thumb".to_vec()));
}
