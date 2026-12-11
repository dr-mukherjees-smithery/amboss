//! Watching, run on a fixture app generated like any app: one model
//! (`WatchModel`) with two watchers – `note_total` notes the counts' total
//! whenever they changed, `ring_on` rings the bell again whenever it rang,
//! a marked cycle only the runtime's bound ends –, the persistence contract, an
//! in-memory SQLite.

pub mod watch_model;

pub mod domain {
    pub use super::watch_model;
}

use std::time::Duration;

use amboss_capabilities::persistence::FailingPersistence;
use amboss_core::JobKey;
use amboss_generator::generate_core_api;
use amboss_runtime::{
    LoadedRuntime, MigrationFailure, NoPublisher, Runtime, RuntimeConfig, STEPS_A_RUN, block_on,
};
use serde::{Deserialize, Serialize};

#[generate_core_api(
    scan: ["tests/watch_model"],
    effects: ["amboss_capabilities::persistence"],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum WatchingApi {}

type WatchingRuntime = Runtime<AppCore, AppCapabilitiesImpl<FailingPersistence>>;

fn migrate(connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    connection
        .execute_batch(&declared_schema())
        .map_err(MigrationFailure::from)
}

fn runtime() -> WatchingRuntime {
    let capabilities = AppCapabilitiesImpl::new(FailingPersistence::new());
    let (runtime, _start) = LoadedRuntime::new(RuntimeConfig::new(migrate), capabilities)
        .expect("the fixture migrates and loads")
        .activate();
    runtime
}

fn run(runtime: &WatchingRuntime, command: WatchModelCommand) {
    block_on(runtime.process_event(command, &NoPublisher)).expect("the step runs");
}

fn totals(runtime: &WatchingRuntime) -> Vec<u32> {
    runtime
        .process_query(WatchModelQuery::Totals)
        .expect("the query runs")
        .expect_watch_model_totals()
        .expect("the totals")
}

fn rings(runtime: &WatchingRuntime) -> u32 {
    runtime
        .process_query(WatchModelQuery::Rings)
        .expect("the query runs")
        .expect_watch_model_rings()
        .expect("the rings")
}

/// The book's key of a watcher's firings.
fn firing(watcher: &'static str) -> JobKey {
    JobKey::by_id(watcher, &())
}

// Scenario: a key is counted – a change of the counts, which `note_total`
// watches. Nothing fires before a runner runs; then the watcher runs once
// and notes the total, a run of its own in the book.
#[test]
fn a_change_of_what_a_watcher_reads_fires_it() {
    let runtime = runtime();
    run(&runtime, WatchModelCommand::Count(1));
    assert_eq!(totals(&runtime), Vec::<u32>::new());

    let ran = runtime.run_due_jobs(0, &NoPublisher);

    assert_eq!(ran.runs, [firing("WatchModel::note_total")], "{ran:?}");
    assert!(ran.failed.is_empty(), "{ran:?}");
    assert_eq!(totals(&runtime), [1]);
}

// Scenario: a step changes a field no watcher reads (`primed`): no
// firing.
#[test]
fn a_change_of_another_field_fires_nothing() {
    let runtime = runtime();
    run(&runtime, WatchModelCommand::Prime);

    assert!(runtime.run_due_jobs(0, &NoPublisher).runs.is_empty());
    assert_eq!(totals(&runtime), Vec::<u32>::new());
}

// Scenario: three keys counted before a runner runs: the watcher is
// pending once, fired once, and sees all three counts.
#[test]
fn a_burst_of_changes_fires_once() {
    let runtime = runtime();
    for key in 1..=3 {
        run(&runtime, WatchModelCommand::Count(key));
    }

    let ran = runtime.run_due_jobs(0, &NoPublisher);

    assert_eq!(ran.runs, [firing("WatchModel::note_total")], "{ran:?}");
    assert_eq!(totals(&runtime), [3]);
}

// Scenario: the firing changes the totals – which the watcher borrows
// `&mut`, never watches: nothing is pending after it, a later runner a
// second on fires nothing.
#[test]
fn a_firings_own_change_does_not_fire_it() {
    let runtime = runtime();
    run(&runtime, WatchModelCommand::Count(1));
    runtime.run_due_jobs(0, &NoPublisher);

    assert!(runtime.run_due_jobs(2_000, &NoPublisher).runs.is_empty());
    assert_eq!(totals(&runtime), [1]);
}

// Scenario: a key counted again and again, a runner after each, all in
// the same millisecond: three firings, then the floor – the fourth waits
// until a second passed on the runner's clock, then fires with all the
// counts.
#[test]
fn a_watcher_fires_three_times_a_second() {
    let runtime = runtime();
    for _ in 0..4 {
        run(&runtime, WatchModelCommand::Count(1));
        runtime.run_due_jobs(0, &NoPublisher);
    }
    assert_eq!(totals(&runtime), [1, 2, 3]);

    run(&runtime, WatchModelCommand::Count(1));
    runtime.run_due_jobs(1_000, &NoPublisher);

    assert_eq!(totals(&runtime), [1, 2, 3, 5]);
}

// Scenario: the bell rings once. `ring_on` watches the rings and rings
// again – a declared follow-up, the cycle's end marked
// (`#[cycle_ends]`), so the generator accepts it; the end never comes.
// Each firing is one deeper than the one whose chain fired
// it: the runtime fires it `STEPS_A_RUN` times, then refuses the next
// (`RunWithoutEnd`, the watcher's name as the job) – and the cycle is
// over: nothing pending, later runners fire nothing.
#[test]
fn a_cycle_of_firings_is_cut_at_the_bound() {
    let runtime = runtime();
    run(&runtime, WatchModelCommand::Ring);

    let failed: Vec<_> = (0..20)
        .flat_map(|second| runtime.run_due_jobs(second * 1_000, &NoPublisher).failed)
        .collect();

    let steps = u32::try_from(STEPS_A_RUN).expect("a small bound");
    assert_eq!(rings(&runtime), steps + 1);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].0, firing("WatchModel::ring_on"));
    assert!(
        matches!(
            failed[0].1.as_slice(),
            [ProcessingError::RunWithoutEnd { job, steps: bound }]
                if job == "WatchModel::ring_on" && *bound == steps
        ),
        "{failed:?}"
    );
    assert!(runtime.run_due_jobs(100_000, &NoPublisher).runs.is_empty());
}

// Scenario: a count is saved, then a step panics holding the model: the
// model is reloaded – the totals (ephemeral) gone, the counts as saved.
// The reload is no step: no watcher fires.
#[test]
fn a_reload_fires_nothing() {
    let runtime = runtime();
    run(&runtime, WatchModelCommand::Count(1));
    runtime.run_due_jobs(0, &NoPublisher);
    runtime.flush_persistence_now().expect("written");

    let panicked =
        block_on(runtime.process_event(WatchModelCommand::CountAndPanic(2), &NoPublisher));

    assert!(
        matches!(panicked, Err(ProcessingError::StepPanicked { .. })),
        "{panicked:?}"
    );
    assert!(runtime.run_due_jobs(2_000, &NoPublisher).runs.is_empty());
    assert_eq!(totals(&runtime), Vec::<u32>::new());
}

// Scenario: while the jobs are paused a change fires nothing; at the
// resume the waiting firing runs. A flush fires what is pending, paused
// or not.
#[test]
fn paused_jobs_fire_nothing_a_flush_fires_all() {
    let runtime = runtime();
    runtime.pause_jobs();
    run(&runtime, WatchModelCommand::Count(1));
    assert!(runtime.run_due_jobs(0, &NoPublisher).runs.is_empty());

    runtime.resume_jobs();
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(totals(&runtime), [1]);

    run(&runtime, WatchModelCommand::Count(2));
    runtime.pause_jobs();
    assert!(runtime.flush_jobs(&NoPublisher).is_empty());
    assert_eq!(totals(&runtime), [1, 2]);
}

// Scenario: the job thread runs: a count fires the watcher without any
// call – as a job is run when due.
#[test]
fn the_job_thread_fires_a_watcher() {
    let runtime = Arc::new(runtime());
    runtime
        .start_jobs(|| 0, NoPublisher, |_, _| {})
        .expect("the job thread starts");
    run(&runtime, WatchModelCommand::Count(1));

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while totals(&runtime).is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(totals(&runtime), [1]);
}
