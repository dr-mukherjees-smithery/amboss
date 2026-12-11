//! What the runtime logs of an event whose values are never printed
//! (`#[amboss::withheld]`), on a fixture app generated like any app: one
//! model (`SafeModel`), the persistence contract, an in-memory SQLite. The
//! process's log is this file's own.

pub mod safe_model;

pub mod domain {
    pub use super::safe_model;
}

use std::sync::{Mutex, MutexGuard, PoisonError};

use amboss_capabilities::persistence::FailingPersistence;
use amboss_generator::generate_core_api;
use amboss_runtime::{
    LoadedRuntime, MigrationFailure, NoPublisher, Runtime, RuntimeConfig, block_on,
};
use serde::{Deserialize, Serialize};

#[generate_core_api(
    scan: ["tests/safe_model"],
    effects: ["amboss_capabilities::persistence"],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum SafeApi {}

/// Every line logged by this process, whatever its level.
struct Lines(Mutex<Vec<String>>);

static LINES: Lines = Lines(Mutex::new(Vec::new()));

impl Lines {
    fn lock(&self) -> MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl log::Log for Lines {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.lock().push(record.args().to_string());
    }

    fn flush(&self) {}
}

fn migrate(connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    connection
        .execute_batch(&declared_schema())
        .map_err(MigrationFailure::from)
}

/// The store's tables are there already: the app was opened over it.
fn migrated(_: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    Ok(())
}

/// The app over `store`, as the store holds it.
fn runtime_over(
    store: &FailingPersistence,
    migrate: fn(&mut rusqlite::Connection) -> Result<(), MigrationFailure>,
) -> Runtime<AppCore, AppCapabilitiesImpl<FailingPersistence>> {
    let capabilities = AppCapabilitiesImpl::new(store.clone());
    let (runtime, _start) = LoadedRuntime::new(RuntimeConfig::new(migrate), capabilities)
        .expect("the fixture migrates and loads")
        .activate();
    runtime
}

/// The bytes of a key, and how `Debug` would print them.
const KEY: [u8; 3] = [171, 205, 239];
const PRINTED_KEY: &str = "171, 205, 239";
const SPOKEN: &str = "open sesame";

fn key() -> SafeKey {
    SafeKey(KEY.to_vec())
}

fn line_with(lines: &[String], part: &str) -> String {
    lines
        .iter()
        .find(|line| line.contains(part))
        .cloned()
        .unwrap_or_else(|| panic!("no line says `{part}`: {lines:#?}"))
}

// Scenario: a shell's command carries a key and a word – in fields of its
// own, in a union's payload, a list, an option –; its follow-up carries the
// key in a result and fails, the key in its error; and a command marked
// superseded, carrying a key, is superseded by the next. The runtime logs
// each – the change, the follow-up's failure, the superseded event –, every
// key and word as its type's name and "withheld"; no line of any level
// holds a value. The model keeps the keys whole, and so does the store: the
// app opened again over it holds the last key tried.
#[test]
fn no_line_of_the_log_holds_a_withheld_value() {
    log::set_logger(&LINES).expect("the process's one logger");
    log::set_max_level(log::LevelFilter::Trace);
    let store = FailingPersistence::new();
    let runtime = runtime_over(&store, migrate);

    let kept = block_on(runtime.process_event(
        SafeModelCommand::Keep(
            key(),
            Answer::Sealed(key()),
            vec![key(), key()],
            Some(Word::Spoken {
                word: SPOKEN.to_string(),
            }),
        ),
        &NoPublisher,
    ));
    let superseded = runtime.receive(SafeModelCommand::TryKey(1, key()));
    let last = runtime.receive(SafeModelCommand::TryKey(1, key()));
    for received in [superseded, last] {
        block_on(runtime.call_command(received, &NoPublisher)).expect("answered");
    }

    assert!(runtime.flush_persistence_now().expect("the save lands"));
    let opened_again = runtime_over(&store, migrated);

    let lines = LINES.lock().clone();
    for line in &lines {
        assert!(
            !line.contains(PRINTED_KEY) && !line.contains(SPOKEN) && !line.contains("Spoken"),
            "a value is logged: {line}"
        );
    }
    let change = line_with(&lines, "[change] SafeModelCommand(Keep(");
    assert!(
        change.contains(
            "Keep(SafeKey(withheld), Sealed(SafeKey(withheld)), \
             [SafeKey(withheld), SafeKey(withheld)], Some(Word(withheld)))"
        ),
        "{change}"
    );
    line_with(
        &lines,
        "Opened(Ok(SafeKey(withheld)), Some(SafeKey(withheld)))",
    );
    line_with(&lines, "DoesNotFit(SafeKey(withheld))");
    let superseded = line_with(&lines, "[superseded]");
    assert!(
        superseded.contains("TryKey(1, SafeKey(withheld))"),
        "{superseded}"
    );

    assert!(
        format!("{kept:?}").contains("DoesNotFit(SafeKey(withheld))"),
        "the follow-up's failure is the caller's: {kept:?}"
    );
    let kept = runtime
        .process_query(SafeModelQuery::Kept)
        .expect("the query runs");
    let saved = opened_again
        .process_query(SafeModelQuery::KeyOf(1))
        .expect("the query runs");
    for answer in [&kept, &saved] {
        assert!(!format!("{answer:?}").contains(PRINTED_KEY), "{answer:?}");
    }
    let kept = kept.expect_safe_model_kept().expect("the kept keys");
    assert!(kept == [key(), key(), key()], "the keys kept are others");
    let saved = saved.expect_safe_model_key_of().expect("the saved key");
    assert!(saved == Some(key()), "the lock's key is another");
}
