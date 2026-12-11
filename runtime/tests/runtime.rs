//! The runtime, run on a fixture app generated like any app: one model
//! (`TallyModel`), the persistence contract, an in-memory SQLite that
//! fails on request (`FailingPersistence`).

pub mod outside_effects;
pub mod outside_model;
pub mod platform;
pub mod saving_views;
pub mod tally_model;

pub mod domain {
    pub use super::outside_model;
    pub use super::tally_model;
}

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use amboss_capabilities::persistence::{
    FailingPersistence, FailureKind, LastingCause, PersistenceEffects, Reserve,
};
use amboss_generator::generate_core_api;
use amboss_runtime::{
    AppStateSave, LoadedRuntime, MigrationFailure, ModelUpdatePublisher, NoPublisher,
    PERSISTENCE_PACE, RESERVE_PACE, RUN_REST, Runtime, RuntimeConfig, SaveStanding, block_on,
};
use serde::{Deserialize, Serialize};

#[generate_core_api(
    scan: ["tests/tally_model", "tests/outside_model", "tests/saving_views"],
    effects: ["amboss_capabilities::persistence", "tests/outside_effects/mod.rs"],
    order_groups: [tally = 2, rounds = 1, outside = 2],
    jobs: [outside, ledger],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum FixtureApi {}

/// The outside, shared with the test: the counts it holds, every put in
/// order, gates that hold its calls, and what it is made to answer.
#[derive(Clone, Default)]
struct Outside(Arc<OutsideState>);

#[derive(Default)]
struct OutsideState {
    held: Mutex<std::collections::HashMap<u64, u32>>,
    puts: Mutex<Vec<(u64, u32)>>,
    /// The calls held while its flag is set: looks, puts, rings, probes.
    holding: [AtomicBool; 4],
    /// The puts inside the outside right now, and the most there were at
    /// once – of all keys, and of one key.
    putting: Mutex<Vec<u64>>,
    most_putting: AtomicUsize,
    most_putting_one_key: AtomicUsize,
    /// What the next puts answer: `Busy` this many times, `Refused` always.
    busy_puts: AtomicUsize,
    refusing: AtomicBool,
    rings: AtomicUsize,
    looks: AtomicUsize,
    /// The ledger takes no puts while set.
    ledger_closed: AtomicBool,
    /// The probes made, and how many of the next answer `Busy`.
    probes: AtomicUsize,
    busy_probes: AtomicUsize,
}

const LOOKS: usize = 0;
const PUTS: usize = 1;
const RINGS: usize = 2;
const PROBES: usize = 3;

impl Outside {
    /// Holds (`true`) or lets go (`false`) the calls of `kind`.
    fn hold(&self, kind: usize, holding: bool) {
        self.0.holding[kind].store(holding, Ordering::SeqCst);
    }

    fn wait_while_held(&self, kind: usize) {
        while self.0.holding[kind].load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn puts(&self) -> Vec<(u64, u32)> {
        self.0.puts.lock().expect("puts lock").clone()
    }

    fn putting(&self) -> usize {
        self.0.putting.lock().expect("putting lock").len()
    }
}

impl outside_effects::OutsideEffects for Outside {
    fn look(&self, key: u64) -> Result<Option<u32>, outside_effects::OutsideError> {
        self.0.looks.fetch_add(1, Ordering::SeqCst);
        self.wait_while_held(LOOKS);
        Ok(self.0.held.lock().expect("held lock").get(&key).copied())
    }

    fn name_of(&self, key: u64) -> String {
        format!("key {key}")
    }

    fn ledger_open(&self) -> bool {
        !self.0.ledger_closed.load(Ordering::SeqCst)
    }

    fn probe(&self, key: u64) -> Result<u32, outside_effects::OutsideError> {
        self.0.probes.fetch_add(1, Ordering::SeqCst);
        self.wait_while_held(PROBES);
        let busy = self
            .0
            .busy_probes
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if busy {
            return Err(outside_effects::OutsideError::Busy);
        }
        Ok(self
            .0
            .held
            .lock()
            .expect("held lock")
            .get(&key)
            .copied()
            .unwrap_or(0))
    }

    fn put(&self, key: u64, count: u32) -> Result<(), outside_effects::OutsideError> {
        {
            let mut putting = self.0.putting.lock().expect("putting lock");
            putting.push(key);
            self.0
                .most_putting
                .fetch_max(putting.len(), Ordering::SeqCst);
            let of_key = putting.iter().filter(|other| **other == key).count();
            self.0
                .most_putting_one_key
                .fetch_max(of_key, Ordering::SeqCst);
        }
        self.wait_while_held(PUTS);
        let answer = if self.0.refusing.load(Ordering::SeqCst) {
            Err(outside_effects::OutsideError::Refused)
        } else if self
            .0
            .busy_puts
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            Err(outside_effects::OutsideError::Busy)
        } else {
            self.0.held.lock().expect("held lock").insert(key, count);
            Ok(())
        };
        self.0.puts.lock().expect("puts lock").push((key, count));
        let mut putting = self.0.putting.lock().expect("putting lock");
        if let Some(place) = putting.iter().position(|other| *other == key) {
            putting.remove(place);
        }
        answer
    }

    fn ring(&self, key: u64) -> Result<u32, outside_effects::OutsideError> {
        assert!(key != 666, "the bell's planned panic");
        self.wait_while_held(RINGS);
        Ok(u32::try_from(self.0.rings.fetch_add(1, Ordering::SeqCst) + 1).expect("few rings"))
    }

    fn ask(&self, wait_ms: u64) -> Result<(), outside_effects::OutsideError> {
        std::thread::sleep(Duration::from_millis(wait_ms));
        Ok(())
    }
}

fn migrate(connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    connection
        .execute_batch(&declared_schema())
        .map_err(MigrationFailure::from)
}

type FixtureRuntime = Runtime<AppCore, AppCapabilitiesImpl<FailingPersistence, Outside>>;

fn runtime() -> FixtureRuntime {
    runtime_with_store().0
}

fn runtime_with_store() -> (FixtureRuntime, FailingPersistence) {
    let store = FailingPersistence::new();
    (runtime_outside(store.clone(), Outside::default()), store)
}

fn runtime_outside(store: FailingPersistence, outside: Outside) -> FixtureRuntime {
    runtime_configured(RuntimeConfig::new(migrate), store, outside)
}

fn runtime_configured(
    config: RuntimeConfig,
    store: FailingPersistence,
    outside: Outside,
) -> FixtureRuntime {
    let capabilities = AppCapabilitiesImpl::new(store, outside);
    let (runtime, _start) = LoadedRuntime::new(config, capabilities)
        .expect("the fixture migrates and loads")
        .activate();
    runtime
}

/// The runtime's clock in a test's hand ([`RuntimeConfig::with_clock`]):
/// it stands until the test lets time run, so a pace is asserted to the
/// millisecond and no test sleeps one out.
#[derive(Clone)]
struct MovedClock {
    started: Instant,
    passed_ms: Arc<AtomicU64>,
}

impl MovedClock {
    fn standing() -> Self {
        Self {
            started: Instant::now(),
            passed_ms: Arc::default(),
        }
    }

    fn now(&self) -> Instant {
        self.started + Duration::from_millis(self.passed_ms.load(Ordering::SeqCst))
    }

    /// `time` passes on the clock (whole milliseconds).
    fn pass(&self, time: Duration) {
        let ms = u64::try_from(time.as_millis()).expect("a time that fits");
        self.passed_ms.fetch_add(ms, Ordering::SeqCst);
    }

    /// The fixture's config on this clock.
    fn config(&self) -> RuntimeConfig {
        let clock = self.clone();
        RuntimeConfig::new(migrate).with_clock(move || clock.now())
    }
}

/// A runtime on `store` whose saving tells `told` every changed standing.
fn runtime_telling(store: &FailingPersistence) -> (FixtureRuntime, Arc<Mutex<Vec<SaveStanding>>>) {
    let runtime = runtime_outside(store.clone(), Outside::default());
    let told = saving_told(&runtime);
    (runtime, told)
}

/// Every standing the runtime's listener is told from now on, in order.
fn saving_told(runtime: &FixtureRuntime) -> Arc<Mutex<Vec<SaveStanding>>> {
    let told = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&told);
    runtime.on_app_state_save_changed(move |save: AppStateSave| {
        heard.lock().expect("told lock").push(save.standing);
    });
    told
}

fn told(told: &Arc<Mutex<Vec<SaveStanding>>>) -> Vec<SaveStanding> {
    told.lock().expect("told lock").clone()
}

fn count(runtime: &FixtureRuntime, key: u64) {
    block_on(runtime.process_event(TallyModelCommand::Count(key), &NoPublisher))
        .expect("the step does not write");
}

/// Now on the wall clock, epoch milliseconds.
fn wall_ms() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after the epoch");
    i64::try_from(since.as_millis()).expect("a time that fits")
}

const NO_SPACE: FailureKind = FailureKind::Lasting(LastingCause::NoSpace);

/// The app state's quiet time: that long without a change, and it is due.
const QUIET: Duration = PERSISTENCE_PACE.quiet;

/// Longer than the app state's quiet time.
const PAST_DEBOUNCE: Duration = QUIET.saturating_add(Duration::from_millis(300));

/// Whether `condition` holds within `within`, asked every few ms.
fn eventually(condition: impl Fn() -> bool, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while !condition() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// Remembers every step's flags, by name.
#[derive(Default)]
struct RecordingPublisher {
    steps: Mutex<Vec<Vec<String>>>,
}

impl ModelUpdatePublisher<AppCore> for RecordingPublisher {
    fn publish(
        &self,
        updated_models_flag: &[UpdatedModelsFlag],
    ) -> impl std::future::Future<Output = Result<(), ProcessingError>> + Send {
        self.steps.lock().expect("publisher lock").push(
            updated_models_flag
                .iter()
                .map(|flag| format!("{flag:?}"))
                .collect(),
        );
        std::future::ready(Ok(()))
    }
}

fn tally(runtime: &FixtureRuntime, key: u64) -> u32 {
    runtime
        .process_query(TallyModelQuery::Tally(key))
        .expect("the query runs")
        .expect_tally_model_tally()
        .expect("a tally")
}

/// What the database holds for `key`, read past the runtime.
fn stored_tally(store: &FailingPersistence, key: u64) -> Option<u32> {
    store
        .read(AppState::sql_load)
        .expect("the database reads")
        .tally_model
        .read()
        .expect("fresh state")
        .tallies
        .get(&key)
        .map(|tally| tally.count)
}

// Scenario: the shell sets 1 to 10, then to 20 – ordered commands. The
// second's step starts first, on another thread: it waits for the first,
// so 20 is what stays. An unordered count received meanwhile does not wait.
#[test]
fn ordered_events_run_in_the_order_received() {
    let runtime = runtime();
    let first = runtime.receive(TallyModelCommand::Set(1, 10));
    let second = runtime.receive(TallyModelCommand::Set(1, 20));
    let unordered = runtime.receive(TallyModelCommand::Count(2));
    std::thread::scope(|scope| {
        let later = scope.spawn(|| block_on(runtime.call_command(second, &NoPublisher)));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(tally(&runtime, 1), 0, "the second waits for the first");
        block_on(runtime.call_command(unordered, &NoPublisher)).expect("2 is counted");
        assert_eq!(tally(&runtime, 2), 1, "an unordered event does not wait");
        block_on(runtime.call_command(first, &NoPublisher)).expect("the first set runs");
        later
            .join()
            .expect("no panic")
            .expect("the second set runs");
    });
    assert_eq!(tally(&runtime, 1), 20);
}

/// Runs `command` as the shell would: received, its command called.
fn run(runtime: &FixtureRuntime, command: TallyModelCommand) -> Result<(), ProcessingError> {
    block_on(runtime.call_command(runtime.receive(command), &NoPublisher)).map(|_| ())
}

// Scenario (two-phase, `commit!()`): sixteen threads add 1 to one key ten
// times each, at once. Each computes its sum under the read lock – many
// at the same time – and writes only if no other add wrote since; one that
// finds the model changed computes again. No add is lost: 160.
#[test]
fn concurrent_checked_two_phase_adds_lose_none() {
    let runtime = runtime();
    std::thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| {
                for _ in 0..10 {
                    run(&runtime, TallyModelCommand::Add(4, 1)).expect("added");
                }
            });
        }
    });
    assert_eq!(tally(&runtime, 4), 160);
}

// Scenario (two-phase, `commit!()`): one thread adds 1 forty times,
// two-phase, while seven count the key twenty times each with a plain
// command. A plain command's write raises the model's revision too: an
// add computed before it computes again. None is lost: 180.
#[test]
fn a_checked_two_phase_command_sees_a_plain_commands_write() {
    let runtime = runtime();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..40 {
                run(&runtime, TallyModelCommand::Add(8, 1)).expect("added");
            }
        });
        for _ in 0..7 {
            scope.spawn(|| {
                for _ in 0..20 {
                    run(&runtime, TallyModelCommand::Count(8)).expect("counted");
                    std::thread::sleep(Duration::from_micros(300));
                }
            });
        }
    });
    assert_eq!(tally(&runtime, 8), 180);
}

// Scenario (two-phase, `commit!(always)`): the same adds, written without
// the check – the fixture of what `commit!()` prevents: adds computed on
// the same count overwrite one another.
#[test]
fn concurrent_unchecked_two_phase_adds_may_lose_some() {
    let runtime = runtime();
    std::thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| {
                for _ in 0..10 {
                    run(&runtime, TallyModelCommand::AddBlindly(5, 1)).expect("added");
                }
            });
        }
    });
    assert!(tally(&runtime, 5) < 160, "{}", tally(&runtime, 5));
}

// Scenario (two-phase): a command computes for 400 ms. Its computation
// holds the model's read lock only: a query asked meanwhile is answered at
// once, not after the computation – it reads the count as it was: had it
// waited for the command, it would read the 9. The write lands after it.
#[test]
fn a_two_phase_computation_lets_queries_read() {
    let runtime = runtime();
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| run(&runtime, TallyModelCommand::SetSlowly(6, 9, 400)));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            tally(&runtime, 6),
            0,
            "answered, and not written, before the computation ends"
        );
        slow.join().expect("no panic").expect("set");
    });
    assert_eq!(tally(&runtime, 6), 9);
}

// Scenario (two-phase): a computation that fails (`?` above the marker)
// writes nothing and is the caller's error.
#[test]
fn a_failing_two_phase_computation_writes_nothing() {
    let runtime = runtime();
    let refused = run(&runtime, TallyModelCommand::SetSlowly(7, 0, 0));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(tally(&runtime, 7), 0);
}

// Scenario: a programmer looks at the order groups the marks configure:
// `ORDER_GROUPS` lists each group, the type it orders by and its
// commands, a bare mark's group of its own included.
#[test]
fn the_order_groups_are_listed() {
    let listed = ORDER_GROUPS
        .iter()
        .map(ToString::to_string)
        .collect::<String>();
    assert_eq!(
        listed,
        "outside by_id u64\n  OutsideModel::mark by_id key\n  OutsideModel::look_up by_id key\n\
         tally by_id u64\n  TallyModel::set by_id key\n  TallyModel::clear by_id key\n\
         TallyModel::show by_id u64\n  TallyModel::show by_id key, superseded\n\
         rounds by_id (u64, u64)\n  TallyModel::note_round by_id key, round\n"
    );
}

// Scenario: two commands of one order group (`set` and `clear`, by key)
// keep the order received on a key – clear after set, run in reverse, still
// clears –, while the group's events on another key never wait for them.
#[test]
fn an_order_group_orders_its_commands_per_key() {
    let runtime = runtime();
    let set = runtime.receive(TallyModelCommand::Set(7, 10));
    let clear = runtime.receive(TallyModelCommand::Clear(7));
    let other_key = runtime.receive(TallyModelCommand::Set(8, 30));
    std::thread::scope(|scope| {
        let later = scope.spawn(|| block_on(runtime.call_command(clear, &NoPublisher)));
        std::thread::sleep(Duration::from_millis(50));
        block_on(runtime.call_command(other_key, &NoPublisher)).expect("8 is set");
        assert_eq!(tally(&runtime, 8), 30, "another key does not wait");
        block_on(runtime.call_command(set, &NoPublisher)).expect("7 is set");
        later.join().expect("no panic").expect("7 is cleared");
    });
    assert_eq!(tally(&runtime, 7), 0, "the clear came last");
}

// Scenario: an order by a composite id (key and round): two notes of one
// key and round keep the order received though run in reverse, while the
// same key's other round never waits for them.
#[test]
fn a_composite_id_orders_per_all_its_parts() {
    let runtime = runtime();
    let first = runtime.receive(TallyModelCommand::NoteRound(7, 10, 1));
    let second = runtime.receive(TallyModelCommand::NoteRound(7, 20, 1));
    let other_round = runtime.receive(TallyModelCommand::NoteRound(7, 30, 2));
    std::thread::scope(|scope| {
        let later = scope.spawn(|| block_on(runtime.call_command(second, &NoPublisher)));
        std::thread::sleep(Duration::from_millis(50));
        block_on(runtime.call_command(other_round, &NoPublisher)).expect("round 2 noted");
        assert_eq!(tally(&runtime, 7002), 30, "another round does not wait");
        assert_eq!(tally(&runtime, 7001), 0, "the second waits for the first");
        block_on(runtime.call_command(first, &NoPublisher)).expect("the first noted");
        later.join().expect("no panic").expect("the second noted");
    });
    assert_eq!(tally(&runtime, 7001), 20, "the second came last");
}

// Scenario: a slider dragged – three shows of one key received in a row, the
// command marked superseded: the first two are superseded by the show
// after them and answer without a step; only the last runs and publishes.
#[test]
fn a_burst_of_one_supersedable_command_runs_only_its_last() {
    let runtime = runtime();
    let publisher = RecordingPublisher::default();
    let shows: Vec<_> = (1..=3)
        .map(|count| runtime.receive(TallyModelCommand::Show(9, count)))
        .collect();
    for show in shows {
        block_on(runtime.call_command(show, &publisher)).expect("answered");
    }
    assert_eq!(tally(&runtime, 9), 3);
    assert_eq!(publisher.steps.lock().expect("publisher lock").len(), 1);
}

// Scenario: an ordered event received but never run – the shell dropped it –
// holds no later one up.
#[test]
fn an_ordered_event_dropped_unrun_holds_none_up() {
    let runtime = runtime();
    let dropped = runtime.receive(TallyModelCommand::Set(3, 1));
    let next = runtime.receive(TallyModelCommand::Set(3, 2));
    drop(dropped);
    block_on(runtime.call_command(next, &NoPublisher)).expect("the next runs");
    assert_eq!(tally(&runtime, 3), 2);
}

// Scenario: a command counts 1, then 2 and 3 as in-sequence follow-ups.
// All three run; the command and each follow-up is its own published step.
#[test]
fn a_command_and_its_follow_ups_run_and_publish_step_by_step() {
    let runtime = runtime();
    let publisher = RecordingPublisher::default();
    block_on(runtime.process_event(TallyModelCommand::CountThen(1, vec![2, 3]), &publisher))
        .expect("the command and its follow-ups run");
    assert_eq!(
        (tally(&runtime, 1), tally(&runtime, 2), tally(&runtime, 3)),
        (1, 1, 1)
    );
    assert_eq!(publisher.steps.lock().expect("publisher lock").len(), 3);
}

// Scenario: three follow-ups declared to run at once all run.
#[test]
fn an_in_parallel_group_runs_every_event() {
    let runtime = runtime();
    block_on(runtime.process_event(TallyModelCommand::CountAtOnce(vec![4, 4, 4]), &NoPublisher))
        .expect("the group runs");
    assert_eq!(tally(&runtime, 4), 3);
}

// Scenario: a command's change answers its caller; what it asked for –
// here a follow-up – waits for the caller to run it.
#[test]
fn the_change_hands_back_what_is_still_to_run() {
    let runtime = runtime();
    let changed = block_on(runtime.change(TallyModelCommand::CountThen(5, vec![6]), &NoPublisher))
        .expect("the change is made");
    assert_eq!((tally(&runtime, 5), tally(&runtime, 6)), (1, 0));
    let (_, errors) = runtime.process_outcome(changed, &NoPublisher);
    assert!(errors.is_empty());
    assert_eq!(tally(&runtime, 6), 1);
}

// Scenario: a refused command is an error for its caller and changes
// nothing.
#[test]
fn a_refused_command_is_the_callers_error() {
    let runtime = runtime();
    let refused = block_on(runtime.process_event(TallyModelCommand::Refuse(7), &NoPublisher));
    assert!(matches!(
        refused,
        Err(ProcessingError::TallyModelProcessingError(
            TallyModelProcessingError::Refused(7)
        ))
    ));
}

// Scenario: a change is written debounced — not by the step itself;
// flushing now writes it; a second flush finds nothing to write.
#[test]
fn a_change_is_written_debounced_and_only_once() {
    let (runtime, store) = runtime_with_store();
    block_on(runtime.process_event(TallyModelCommand::Count(8), &NoPublisher)).expect("counted");
    assert_eq!(stored_tally(&store, 8), None, "debounced: not written yet");
    assert!(runtime.flush_persistence_now().expect("the flush runs"));
    assert_eq!(stored_tally(&store, 8), Some(1));
    assert!(
        !runtime.flush_persistence_now().expect("the flush runs"),
        "clean: nothing written"
    );
}

// Scenario: the runtime's clock is the config's – here one the test moves,
// no real time is waited. A change, then 999 ms on that clock: the app
// state is not due. One more: its quiet time of a second is over, its run
// runs and writes. Then a change every 900 ms – never a quiet second: the
// app state is written 3 s after the first unwritten one, not before.
#[test]
fn the_app_state_is_due_by_its_pace_on_the_configs_clock() {
    let (clock, store) = (MovedClock::standing(), FailingPersistence::new());
    let runtime = runtime_configured(clock.config(), store.clone(), Outside::default());
    let due = || runtime.run_due_jobs(0, &NoPublisher).runs;
    count(&runtime, 19);
    clock.pass(Duration::from_millis(999));
    assert!(due().is_empty(), "not before its quiet time");
    assert_eq!(stored_tally(&store, 19), None);
    clock.pass(Duration::from_millis(1));
    assert_eq!(due(), [amboss_core::JobKey::app_state()]);
    assert_eq!(stored_tally(&store, 19), Some(1));

    for _ in 0..3 {
        count(&runtime, 19);
        clock.pass(Duration::from_millis(900));
    }
    count(&runtime, 19);
    clock.pass(Duration::from_millis(299));
    assert!(due().is_empty(), "changes keep coming: not before 3 s");
    clock.pass(Duration::from_millis(1));
    assert_eq!(due(), [amboss_core::JobKey::app_state()]);
    assert_eq!(stored_tally(&store, 19), Some(5));
    assert!(due().is_empty(), "clean");
}

// Scenario: a burst of five counts, each its own step, well inside the
// app state's quiet time. Nothing is written while the burst runs; once it
// is quiet – a second on the runtime's clock, which the test moves – the
// job thread writes all five in one transaction — the app state's run —
// without a further step or a flush asking for it.
#[test]
fn the_app_state_is_written_once_after_a_burst() {
    let jobs = Jobs::start();
    let (runtime, store) = (&jobs.runtime, &jobs.store);
    let before = store.transactions();
    for _ in 0..5 {
        block_on(runtime.process_event(TallyModelCommand::Count(20), &NoPublisher))
            .expect("counted");
    }
    assert_eq!(
        stored_tally(store, 20),
        None,
        "debounced: not written during the burst"
    );
    jobs.pass(QUIET);
    assert!(
        eventually(
            || stored_tally(store, 20) == Some(5),
            Duration::from_secs(5)
        ),
        "written once it was quiet, with nobody asking"
    );
    jobs.pass(PAST_DEBOUNCE);
    assert!(!runtime.app_state_save().unsaved, "nothing left to write");
    assert_eq!(store.transactions() - before, 1, "one write for the burst");
}

// Scenario: the database is busy (another writer holds the persistence
// lock) when the app state is due. Its run waits for it; a step that
// comes meanwhile does not — it returns with its change in memory while
// the database is still held, and the change is written once the database
// is free.
//
// Two threads in real time, so two real waits: 200 ms for the job thread
// to be at the store's lock (nothing tells that it waits), and a bound on
// the step. The run waits for the store as long as it is held, up to 5 s;
// a step that waited with it would not end while the test holds the store
// – the bound of 3 s only turns that hang into a failure, it is no pace.
#[test]
fn a_step_does_not_wait_for_the_write() {
    let jobs = Jobs::start();
    let (runtime, store) = (&jobs.runtime, &jobs.store);
    count(runtime, 21);
    let busy = runtime.capabilities.persistence_effects.write();
    jobs.pass(QUIET);
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    count(runtime, 21);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the step waited {:?} for the database",
        started.elapsed()
    );
    assert_eq!(tally(runtime, 21), 2);
    drop(busy);
    jobs.pass(QUIET);
    assert!(eventually(
        || stored_tally(store, 21) == Some(2),
        Duration::from_secs(10)
    ));
}

// Scenario: the app goes to the background right after a burst. Flushing
// now writes every pending change at once, whatever the pace; the job
// thread then finds nothing left to write.
#[test]
fn flushing_now_writes_everything_pending() {
    let jobs = Jobs::start();
    let (runtime, store) = (&jobs.runtime, &jobs.store);
    block_on(runtime.process_event(TallyModelCommand::CountThen(22, vec![23, 22]), &NoPublisher))
        .expect("counted");
    assert!(runtime.flush_persistence_now().expect("the flush runs"));
    assert_eq!(
        (stored_tally(store, 22), stored_tally(store, 23)),
        (Some(2), Some(1))
    );
    let written = store.transactions();
    jobs.pass(PAST_DEBOUNCE);
    assert!(!runtime.app_state_save().unsaved);
    assert_eq!(
        store.transactions(),
        written,
        "nothing left for the app state's next run"
    );
}

// Scenario: the app is closed — shutdown writes what is pending before it
// returns. The app comes back after it: the app state is still written.
// The runtime dropped after the shutdown leaves nothing unwritten. A
// runtime dropped without a shutdown is a kill: the drop writes nothing,
// what was not written yet is lost as on a process kill.
#[test]
fn shutdown_leaves_nothing_unwritten() {
    let jobs = Jobs::start();
    let (runtime, store) = (&jobs.runtime, jobs.store.clone());
    block_on(runtime.process_event(TallyModelCommand::Count(24), &NoPublisher)).expect("counted");
    runtime.shutdown().expect("shut down");
    assert_eq!(stored_tally(&store, 24), Some(1), "written by the shutdown");
    block_on(runtime.process_event(TallyModelCommand::Count(24), &NoPublisher))
        .expect("counted after the app came back");
    jobs.pass(QUIET);
    assert!(
        eventually(
            || stored_tally(&store, 24) == Some(2),
            Duration::from_secs(5)
        ),
        "the app state is still written after a shutdown"
    );
    block_on(runtime.process_event(TallyModelCommand::Count(24), &NoPublisher)).expect("counted");
    runtime.shutdown().expect("shut down");
    drop(jobs);
    assert_eq!(stored_tally(&store, 24), Some(3));

    let (killed, store) = runtime_with_store();
    block_on(killed.process_event(TallyModelCommand::Count(25), &NoPublisher)).expect("counted");
    drop(killed);
    assert_eq!(
        stored_tally(&store, 25),
        None,
        "a kill loses what was not written yet"
    );
}

// Scenario: the disk fails. A step still succeeds — it does not write.
// Flushing now reports the failure to its caller as before and marks
// nothing written; the change stays pending, and once the disk works
// again the app state's next run writes it — no change is lost.
#[test]
fn a_write_failure_is_reported_and_the_change_kept() {
    let jobs = Jobs::start();
    let (runtime, store) = (&jobs.runtime, &jobs.store);
    store.fail_writes(FailureKind::Passing);
    block_on(runtime.process_event(TallyModelCommand::Count(26), &NoPublisher))
        .expect("the step does not write");
    let flushed = runtime.flush_persistence_now();
    assert!(
        matches!(flushed, Err(ProcessingError::NotPersisted { .. })),
        "{flushed:?}"
    );
    assert_eq!(stored_tally(store, 26), None, "nothing was written");
    let save = runtime.app_state_save();
    assert!(save.unsaved);
    assert_eq!(
        save.failure(),
        Some(FailureKind::Passing),
        "the shell reads what the failure means"
    );
    store.let_writes_land();
    jobs.pass(RUN_REST);
    assert!(
        eventually(
            || stored_tally(store, 26) == Some(1),
            Duration::from_secs(10)
        ),
        "written once the disk works again, a rest after the failed try"
    );
    let save = runtime.app_state_save();
    assert!(!save.unsaved);
    assert_eq!(
        save.standing,
        SaveStanding::Sound,
        "a write that landed ends the failure"
    );
}

// Scenario: the storage is full, the user changes something, the app
// leaves the foreground. The write is refused; the runtime gives the
// store's reserve up and writes again, in the same run: the one flush
// answers written, the change is stored. The shell is told once: the
// storage is full, everything is saved.
#[test]
fn a_write_the_full_storage_refused_lands_on_the_reserve() {
    let store = FailingPersistence::with_reserve();
    let (runtime, heard) = runtime_telling(&store);
    assert_eq!(runtime.app_state_save().standing, SaveStanding::Sound);
    store.fill();
    count(&runtime, 40);
    let before = store.transactions();
    assert!(
        runtime.flush_persistence_now().expect("the flush lands"),
        "written on the reserve's space"
    );
    assert_eq!(store.transactions() - before, 2, "refused, then written");
    assert_eq!(stored_tally(&store, 40), Some(1));
    assert_eq!(store.give_ups(), 1);
    let save = runtime.app_state_save();
    assert!(!save.unsaved);
    assert_eq!(save.standing, SaveStanding::StorageFull);
    assert_eq!(told(&heard), [SaveStanding::StorageFull]);

    count(&runtime, 40);
    assert!(runtime.flush_persistence_now().expect("the flush lands"));
    assert_eq!(told(&heard).len(), 1, "nothing new to tell");
    assert_eq!(store.restores(), 0, "a flush writes, it makes no reserve");
}

// Scenario: a store without a reserve on a full storage: the write fails
// as before – not saved, for lack of space, since now, one try; the
// change stays pending and is written once there is space.
#[test]
fn without_a_reserve_a_full_storage_fails_the_write_as_before() {
    let store = FailingPersistence::new();
    let (runtime, heard) = runtime_telling(&store);
    store.fill();
    count(&runtime, 41);
    let before = wall_ms();
    let flushed = runtime.flush_persistence_now();
    assert!(
        matches!(flushed, Err(ProcessingError::NotPersisted { .. })),
        "{flushed:?}"
    );
    let save = runtime.app_state_save();
    assert!(save.unsaved);
    let SaveStanding::NotSaved(failed) = save.standing else {
        panic!("not saved: {:?}", save.standing);
    };
    assert_eq!((failed.kind, failed.tries.get()), (NO_SPACE, 1));
    assert!(
        (before..=wall_ms()).contains(&failed.since_ms),
        "since the first failed write, on the wall clock"
    );
    assert_eq!(store.give_ups(), 0, "no reserve is asked for where none is");
    store.let_writes_land();
    assert!(runtime.flush_persistence_now().expect("the flush lands"));
    assert_eq!(stored_tally(&store, 41), Some(1));
    assert_eq!(
        told(&heard),
        [SaveStanding::NotSaved(failed), SaveStanding::Sound]
    );
}

// Scenario: the reserve is given up and the storage is still full – the
// write needs more than it freed, or another took the space: not saved,
// as without a reserve. The next try does not ask for the reserve again.
#[test]
fn a_spent_reserve_and_a_storage_still_full_is_not_saved() {
    let store = FailingPersistence::with_reserve();
    let (runtime, _heard) = runtime_telling(&store);
    store.fill_beyond_the_reserve();
    count(&runtime, 42);
    assert!(runtime.flush_persistence_now().is_err());
    assert_eq!(runtime.app_state_save().failure(), Some(NO_SPACE));
    assert_eq!(store.give_ups(), 1);
    assert!(runtime.flush_persistence_now().is_err());
    assert_eq!(store.give_ups(), 1, "spent: not asked for again");
    assert_eq!(stored_tally(&store, 42), None);
}

// Scenario: the write fails for another reason than space – the store is
// busy. The reserve is left whole.
#[test]
fn another_failure_leaves_the_reserve() {
    let store = FailingPersistence::with_reserve();
    let (runtime, _heard) = runtime_telling(&store);
    store.fail_writes(FailureKind::Passing);
    count(&runtime, 43);
    assert!(runtime.flush_persistence_now().is_err());
    assert_eq!(
        runtime.app_state_save().failure(),
        Some(FailureKind::Passing)
    );
    assert_eq!(store.give_ups(), 0);
    assert_eq!(store.reserve(), Reserve::Kept);
}

// Scenario: the reserve was spent for a write; the storage has no room
// for a new one. The app state's runs try to make it again by the
// reserve's pace – not in the run that spent it, not before the pace –
// and find no room: still "storage full". The user frees space: the next
// try makes it, the shell is told that all is sound, and nothing is
// tried after that.
#[test]
fn the_reserve_is_made_again_once_there_is_space() {
    let pace = Duration::from_millis(200);
    let nearly = pace - Duration::from_millis(1);
    let (clock, store) = (MovedClock::standing(), FailingPersistence::with_reserve());
    let runtime = runtime_configured(
        clock.config().with_reserve_pace(pace),
        store.clone(),
        Outside::default(),
    );
    let heard = saving_told(&runtime);
    store.fill();
    count(&runtime, 44);
    assert!(runtime.flush_persistence_now().expect("the flush lands"));
    assert!(runtime.run_due_jobs(0, &NoPublisher).runs.is_empty());
    clock.pass(nearly);
    assert!(runtime.run_due_jobs(0, &NoPublisher).runs.is_empty());
    assert_eq!(store.restores(), 0, "not before its pace");

    clock.pass(Duration::from_millis(1));
    let run = runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(run.runs, [amboss_core::JobKey::app_state()]);
    assert!(run.failed.is_empty());
    assert_eq!(store.restores(), 1, "tried once, then its pace again");
    assert_eq!(
        runtime.app_state_save().standing,
        SaveStanding::StorageFull,
        "no room yet"
    );

    store.let_writes_land();
    clock.pass(nearly);
    assert!(runtime.run_due_jobs(0, &NoPublisher).runs.is_empty());
    assert_eq!(store.restores(), 1, "not before its pace again");
    clock.pass(Duration::from_millis(1));
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(store.restores(), 2);
    assert_eq!(runtime.app_state_save().standing, SaveStanding::Sound);
    assert_eq!(
        told(&heard),
        [SaveStanding::StorageFull, SaveStanding::Sound]
    );

    clock.pass(pace * 2);
    assert!(runtime.run_due_jobs(0, &NoPublisher).runs.is_empty());
    assert_eq!(store.restores(), 2, "whole: nothing left to make");
}

// Scenario: the bar says "storage full" – the reserve was spent for a
// write, everything is saved. The user frees nothing and presses "solved":
// the reserve is tried at once, outside its pace, and the answer is still
// "storage full"; the next try by itself comes a pace after that one, not
// before. The user frees space and presses again: sound at once, told
// once, and nothing is tried after it.
#[test]
fn a_check_on_request_tries_the_reserve_now_and_keeps_its_pace() {
    let nearly = RESERVE_PACE - Duration::from_millis(1);
    let (clock, store) = (MovedClock::standing(), FailingPersistence::with_reserve());
    let runtime = runtime_configured(clock.config(), store.clone(), Outside::default());
    let heard = saving_told(&runtime);
    let due = || runtime.run_due_jobs(0, &NoPublisher).runs;
    store.fill();
    count(&runtime, 47);
    assert!(runtime.flush_persistence_now().expect("the flush lands"));
    clock.pass(Duration::from_secs(5));

    let checked = runtime.check_app_state_saving();
    assert_eq!(checked.standing, SaveStanding::StorageFull, "no room yet");
    assert!(!checked.unsaved);
    assert_eq!(store.restores(), 1, "tried now, before its pace");
    clock.pass(nearly);
    assert!(due().is_empty(), "the pace counts from the try on request");
    clock.pass(Duration::from_millis(1));
    assert_eq!(due(), [amboss_core::JobKey::app_state()]);
    assert_eq!(store.restores(), 2);

    store.let_writes_land();
    assert_eq!(
        runtime.check_app_state_saving().standing,
        SaveStanding::Sound
    );
    assert_eq!(store.restores(), 3);
    assert_eq!(
        told(&heard),
        [SaveStanding::StorageFull, SaveStanding::Sound]
    );
    clock.pass(RESERVE_PACE * 2);
    assert!(due().is_empty(), "whole: nothing left to make");
    assert_eq!(store.restores(), 3);
}

// Scenario: not saved, for lack of space – no reserve to give. "Solved"
// with the storage still full: the write is tried now, before its next try
// is due, and fails – counted, dated by the first; the try after it waits
// its pace from this one. Space freed, "solved": written at once, sound.
#[test]
fn a_check_on_request_tries_a_failing_save_now() {
    let nearly = RESERVE_PACE - Duration::from_millis(1);
    let (clock, store) = (MovedClock::standing(), FailingPersistence::new());
    let runtime = runtime_configured(clock.config(), store.clone(), Outside::default());
    let due = || runtime.run_due_jobs(0, &NoPublisher).runs;
    let tries = || {
        let failed = runtime.app_state_save().standing.failed();
        failed.map(|failed| (failed.kind, failed.tries.get()))
    };
    store.fill();
    count(&runtime, 48);
    assert!(runtime.flush_persistence_now().is_err());
    assert_eq!(tries(), Some((NO_SPACE, 1)));
    clock.pass(Duration::from_secs(5));

    let checked = runtime.check_app_state_saving();
    assert!(checked.unsaved);
    assert_eq!(tries(), Some((NO_SPACE, 2)), "tried now, and counted");
    assert_eq!(stored_tally(&store, 48), None);
    clock.pass(nearly);
    assert!(
        due().is_empty(),
        "the next try waits its pace from this one"
    );
    clock.pass(Duration::from_millis(1));
    assert_eq!(due(), [amboss_core::JobKey::app_state()]);
    assert_eq!(tries(), Some((NO_SPACE, 3)));

    store.let_writes_land();
    let checked = runtime.check_app_state_saving();
    assert_eq!(checked.standing, SaveStanding::Sound);
    assert!(!checked.unsaved);
    assert_eq!(stored_tally(&store, 48), Some(1));
}

// Scenario: the write needed more than the reserve freed: not saved, the
// reserve spent. The user frees space and presses "solved": the write
// lands and the reserve is made again in the one check – sound.
#[test]
fn a_check_on_request_writes_and_then_makes_the_reserve_again() {
    let (clock, store) = (MovedClock::standing(), FailingPersistence::with_reserve());
    let runtime = runtime_configured(clock.config(), store.clone(), Outside::default());
    store.fill_beyond_the_reserve();
    count(&runtime, 49);
    assert!(runtime.flush_persistence_now().is_err());
    assert_eq!(store.reserve(), Reserve::Spent);

    store.let_writes_land();
    let checked = runtime.check_app_state_saving();
    assert_eq!(checked.standing, SaveStanding::Sound);
    assert!(!checked.unsaved);
    assert_eq!(stored_tally(&store, 49), Some(1));
    assert_eq!(store.reserve(), Reserve::Kept);
}

// Scenario: a check where there is nothing to check. All sound, a change
// waiting for its quiet time: nothing is written, nothing tried – the
// change keeps its pace. The saving paused over a failure: paused means
// paused, no write is tried though there is space again.
#[test]
fn a_check_on_request_leaves_a_sound_and_a_paused_saving() {
    let (clock, store) = (MovedClock::standing(), FailingPersistence::with_reserve());
    let runtime = runtime_configured(clock.config(), store.clone(), Outside::default());
    count(&runtime, 50);
    let before = store.transactions();
    let checked = runtime.check_app_state_saving();
    assert_eq!(checked.standing, SaveStanding::Sound);
    assert!(checked.unsaved, "the change waits for its pace");
    assert_eq!((store.transactions(), store.restores()), (before, 0));

    store.fail_writes(FailureKind::Passing);
    assert!(runtime.flush_persistence_now().is_err());
    let paused = runtime.pause_app_state_saving();
    assert!(matches!(paused, SaveStanding::Paused(_)));
    store.let_writes_land();
    let before = store.transactions();
    assert_eq!(runtime.check_app_state_saving().standing, paused);
    assert_eq!(store.transactions(), before, "no write was tried");
    assert_eq!(stored_tally(&store, 50), None);
}

// Scenario: the storage is full, without a reserve; the app tries three
// times (the user leaves and comes back). Each failed try is told – its
// count, the same first time; a flush with the saving as it was tells
// nothing new. The write lands: told once, sound.
#[test]
fn every_failed_try_is_told_with_its_count_since_the_first() {
    let store = FailingPersistence::new();
    let (runtime, heard) = runtime_telling(&store);
    store.fill();
    count(&runtime, 45);
    for _ in 0..3 {
        assert!(runtime.flush_persistence_now().is_err());
    }
    let failures: Vec<_> = told(&heard)
        .iter()
        .filter_map(SaveStanding::failed)
        .collect();
    assert_eq!(
        failures
            .iter()
            .map(|failed| failed.tries.get())
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert!(
        failures
            .iter()
            .all(|failed| failures.first().map(|first| first.since_ms) == Some(failed.since_ms)),
        "dated by the first failed write"
    );
    assert!(
        told(&heard)
            .iter()
            .all(|standing| matches!(standing, SaveStanding::NotSaved(_)))
    );

    store.let_writes_land();
    assert!(runtime.flush_persistence_now().expect("the flush lands"));
    assert!(!runtime.flush_persistence_now().expect("clean"));
    assert_eq!(told(&heard).len(), 4);
    assert_eq!(told(&heard).last(), Some(&SaveStanding::Sound));
}

// Scenario: the write fails and the user presses "pause syncing until app
// restart": the shell is told paused, with the failure as counted. No
// write is tried any more – not by the job thread, not by the flush on
// leaving the foreground, though the storage works again. "Resume": not
// saved again, tried at once and written – sound. Pausing a saving that
// is sound pauses nothing.
#[test]
fn a_paused_saving_tries_no_write_until_resumed() {
    let jobs = Jobs::start();
    let (runtime, store) = (&jobs.runtime, &jobs.store);
    let heard = saving_told(runtime);
    assert_eq!(runtime.pause_app_state_saving(), SaveStanding::Sound);
    assert_eq!(runtime.resume_app_state_saving(), SaveStanding::Sound);

    store.fill();
    count(runtime, 46);
    assert!(runtime.flush_persistence_now().is_err());
    let failed = runtime
        .app_state_save()
        .standing
        .failed()
        .expect("not saved");
    assert_eq!(
        runtime.pause_app_state_saving(),
        SaveStanding::Paused(failed)
    );

    store.let_writes_land();
    let before = store.transactions();
    assert!(
        !runtime
            .flush_persistence_now()
            .expect("paused: no write, no failure"),
        "paused means paused"
    );
    assert!(runtime.flush_jobs(&NoPublisher).is_empty());
    jobs.pass(PAST_DEBOUNCE);
    assert!(
        runtime.run_due_jobs(0, &NoPublisher).runs.is_empty(),
        "paused: not due, whatever the time"
    );
    assert_eq!(store.transactions(), before, "no write was tried");
    assert_eq!(stored_tally(store, 46), None);
    assert!(runtime.app_state_save().unsaved);

    assert_eq!(
        runtime.resume_app_state_saving(),
        SaveStanding::NotSaved(failed)
    );
    assert!(
        eventually(
            || stored_tally(store, 46) == Some(1),
            Duration::from_secs(5)
        ),
        "resumed: written at once, not after the lasting failure's minute"
    );
    assert!(eventually(
        || told(&heard)
            == [
                SaveStanding::NotSaved(failed),
                SaveStanding::Paused(failed),
                SaveStanding::NotSaved(failed),
                SaveStanding::Sound,
            ],
        Duration::from_secs(5)
    ));
}

// Scenario: a step panics while holding its model. The model is reloaded
// from the database (its change is gone), the reload is published, the
// step reports the panic, and the runtime goes on.
#[test]
fn a_panicking_step_reloads_its_model() {
    let runtime = runtime();
    block_on(runtime.process_event(TallyModelCommand::Count(9), &NoPublisher)).expect("counted");
    runtime.flush_persistence_now().expect("written");
    let publisher = RecordingPublisher::default();
    let panicked = block_on(runtime.process_event(TallyModelCommand::CountAndPanic(9), &publisher));
    assert!(
        matches!(panicked, Err(ProcessingError::StepPanicked { .. })),
        "{panicked:?}"
    );
    assert_eq!(tally(&runtime, 9), 1, "the panicking step's change is gone");
    assert!(
        publisher
            .steps
            .lock()
            .expect("publisher lock")
            .iter()
            .any(|step| step.iter().any(|flag| flag == "TallyModel")),
        "the reload is published"
    );
    block_on(runtime.process_event(TallyModelCommand::Count(9), &NoPublisher)).expect("counted");
    assert_eq!(tally(&runtime, 9), 2);
}

/// Counts `first` and names each of `then` to arrive once that count is
/// saved.
fn count_once_saved(runtime: &FixtureRuntime, first: u64, then: &[u64]) {
    block_on(runtime.process_event(
        TallyModelCommand::CountOnceSaved(first, then.to_vec()),
        &NoPublisher,
    ))
    .expect("counted");
}

/// The keys that arrived, in the order they did.
fn arrived_keys(runtime: &FixtureRuntime) -> Vec<u64> {
    runtime
        .process_query(TallyModelQuery::Arrived)
        .expect("the query runs")
        .expect_tally_model_arrived()
        .expect("the batches")
        .into_iter()
        .flat_map(|batch| batch.keys)
        .collect()
}

/// A runtime on a clock that stands, with its store and no job thread:
/// the test moves the clock and runs what is due itself.
fn runtime_on_a_standing_clock() -> (FixtureRuntime, FailingPersistence, MovedClock) {
    let (clock, store) = (MovedClock::standing(), FailingPersistence::new());
    let runtime = runtime_configured(clock.config(), store.clone(), Outside::default());
    (runtime, store, clock)
}

// Scenario: a step counts 1 and names 2 to arrive once that count is
// saved – a word that may only be said when the store holds the count.
// Before the write's pace nothing is written and 2 has not arrived,
// however often the due jobs are run; the pace over, the same call writes
// the count and runs the follow-up after it.
#[test]
fn a_follow_up_once_saved_runs_after_its_steps_write_and_not_before() {
    let (runtime, store, clock) = runtime_on_a_standing_clock();
    count_once_saved(&runtime, 1, &[2]);
    runtime.run_due_jobs(0, &NoPublisher);
    clock.pass(QUIET - Duration::from_millis(1));
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(stored_tally(&store, 1), None, "not due yet");
    assert!(arrived_keys(&runtime).is_empty(), "not before the write");

    clock.pass(Duration::from_millis(1));
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(stored_tally(&store, 1), Some(1));
    assert_eq!(arrived_keys(&runtime), [2]);
    assert_eq!(tally(&runtime, 2), 1, "the follow-up ran once");
}

// Scenario: the write fails. The follow-up waits – through the write's
// pace and its failed tries. The store works again and the saving is
// checked on request, on the caller's thread: the write lands, which only
// makes the follow-up ready; the due jobs' next call runs it.
#[test]
fn a_follow_up_once_saved_waits_while_the_write_fails() {
    let (runtime, store, clock) = runtime_on_a_standing_clock();
    store.fail_writes(FailureKind::Passing);
    count_once_saved(&runtime, 1, &[2]);
    for _ in 0..3 {
        clock.pass(RESERVE_PACE);
        runtime.run_due_jobs(0, &NoPublisher);
    }
    assert!(matches!(
        runtime.app_state_save().standing,
        SaveStanding::NotSaved(_)
    ));
    assert!(arrived_keys(&runtime).is_empty(), "no landing, no release");

    store.let_writes_land();
    assert_eq!(
        runtime.check_app_state_saving().standing,
        SaveStanding::Sound
    );
    assert_eq!(stored_tally(&store, 1), Some(1));
    assert!(
        arrived_keys(&runtime).is_empty(),
        "a write on another thread only makes it ready"
    );
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(arrived_keys(&runtime), [2]);
}

// Scenario: the same, the failed write tried again by its own pace: it
// lands in a call of the due jobs, which runs the follow-up after it.
#[test]
fn a_follow_up_once_saved_runs_when_the_failing_write_lands() {
    let (runtime, store, clock) = runtime_on_a_standing_clock();
    store.fail_writes(FailureKind::Passing);
    count_once_saved(&runtime, 1, &[2]);
    clock.pass(QUIET);
    let failed = runtime.run_due_jobs(0, &NoPublisher).failed;
    assert!(
        matches!(failed.as_slice(), [(key, _)] if *key == amboss_core::JobKey::app_state()),
        "{failed:?}"
    );
    assert!(arrived_keys(&runtime).is_empty());
    store.let_writes_land();
    clock.pass(RESERVE_PACE);
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(arrived_keys(&runtime), [2]);
}

// Scenario: the user paused the saving over a failure. The store works
// again and time passes: paused means paused – nothing is written, the
// follow-up waits. Resumed, the write is tried at once and lands: the
// follow-up runs.
#[test]
fn a_follow_up_once_saved_waits_while_the_saving_is_paused() {
    let (runtime, store, clock) = runtime_on_a_standing_clock();
    store.fail_writes(FailureKind::Passing);
    count_once_saved(&runtime, 1, &[2]);
    assert!(runtime.flush_persistence_now().is_err());
    assert!(matches!(
        runtime.pause_app_state_saving(),
        SaveStanding::Paused(_)
    ));
    store.let_writes_land();
    clock.pass(RESERVE_PACE);
    runtime.run_due_jobs(0, &NoPublisher);
    assert!(runtime.flush_jobs(&NoPublisher).is_empty());
    assert_eq!(stored_tally(&store, 1), None, "paused: not written");
    assert!(arrived_keys(&runtime).is_empty(), "paused: not said");

    runtime.resume_app_state_saving();
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(stored_tally(&store, 1), Some(1));
    assert_eq!(arrived_keys(&runtime), [2]);
}

// Scenario: a write is on its way – held open in the store, its number
// noted, its snapshot made – when a step counts 2 and names 3 for once
// that is saved. The open write lands: it does not hold the count of 2,
// so 3 has not arrived, whatever is run. The next write, at its pace,
// holds it: 3 arrives.
#[test]
fn a_step_made_while_a_write_is_open_waits_for_the_next_write() {
    let (runtime, store, clock) = runtime_on_a_standing_clock();
    count(&runtime, 1);
    store.hold_writes();
    std::thread::scope(|scope| {
        let writing = scope.spawn(|| runtime.flush_persistence_now());
        assert!(
            store.wait_for_write(Duration::from_secs(5)),
            "the write waits"
        );
        count_once_saved(&runtime, 2, &[3]);
        store.release_writes();
        assert!(writing.join().expect("no panic").expect("landed"));
    });
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(
        (stored_tally(&store, 1), stored_tally(&store, 2)),
        (Some(1), None)
    );
    assert!(
        arrived_keys(&runtime).is_empty(),
        "that write did not hold it"
    );

    clock.pass(QUIET);
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(stored_tally(&store, 2), Some(1));
    assert_eq!(arrived_keys(&runtime), [3]);
}

// Scenario: nothing is unsaved when a step names its follow-up for once
// its change is saved – a step that changed nothing on a state just
// loaded, and one after everything was written: the follow-up follows the
// step at once, before the call returns; no job has to run.
#[test]
fn a_follow_up_once_saved_follows_at_once_when_nothing_is_unsaved() {
    let (runtime, _store, _clock) = runtime_on_a_standing_clock();
    block_on(runtime.process_event(TallyModelCommand::OnceSaved(vec![4]), &NoPublisher))
        .expect("named");
    assert_eq!(arrived_keys(&runtime), [4]);

    assert!(runtime.flush_persistence_now().expect("written"));
    block_on(runtime.process_event(TallyModelCommand::OnceSaved(vec![5]), &NoPublisher))
        .expect("named");
    assert_eq!(arrived_keys(&runtime), [4, 5]);
}

// Scenario: a step changes only an ephemeral field – it borrows it
// `&mut`, the field's flag reaches the shell –: nothing of the saved state
// changed, so nothing is written, and a follow-up it names for once its
// change is saved follows at once, before the call returns. While an
// earlier step's count waits for its write, the follow-up waits for it –
// what the step read may be that count –, and follows once it is written.
#[test]
fn a_change_of_ephemeral_state_only_leaves_nothing_to_save() {
    let (runtime, store, clock) = runtime_on_a_standing_clock();
    let flags = block_on(
        runtime.process_event(TallyModelCommand::PrimeOnceSaved(Vec::new()), &NoPublisher),
    )
    .expect("primed");
    assert_eq!(flags, [UpdatedModelsFlag::TallyModelPrimed]);
    assert!(
        !runtime.flush_persistence_now().expect("the flush runs"),
        "nothing to write"
    );

    block_on(runtime.process_event(TallyModelCommand::PrimeOnceSaved(vec![6]), &NoPublisher))
        .expect("primed");
    assert_eq!(arrived_keys(&runtime), [6]);
    assert!(runtime.flush_persistence_now().expect("written"));
    assert_eq!(stored_tally(&store, 6), Some(1), "the follow-up's count");

    count(&runtime, 7);
    block_on(runtime.process_event(TallyModelCommand::PrimeOnceSaved(vec![8]), &NoPublisher))
        .expect("primed");
    assert_eq!(arrived_keys(&runtime), [6], "the count is not written yet");
    clock.pass(QUIET);
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(stored_tally(&store, 7), Some(1));
    assert_eq!(arrived_keys(&runtime), [6, 8]);
}

// Scenario: a step counts 1 and names 2 for once that is saved; before
// the write another step panics holding the model. The model is reloaded
// from the store – the count of 1 is lost, as on a kill –, and what waited
// for its save is dropped: 2 never arrives, whatever is written and run
// after. A step after the reload is kept as any.
#[test]
fn a_reloaded_model_drops_the_follow_ups_that_waited_for_its_save() {
    let (runtime, store, clock) = runtime_on_a_standing_clock();
    count_once_saved(&runtime, 1, &[2]);
    let panicked =
        block_on(runtime.process_event(TallyModelCommand::CountAndPanic(9), &NoPublisher));
    assert!(matches!(
        panicked,
        Err(ProcessingError::StepPanicked { .. })
    ));
    assert_eq!(tally(&runtime, 1), 0, "the reload lost the unsaved count");
    clock.pass(RESERVE_PACE);
    runtime.run_due_jobs(0, &NoPublisher);
    assert!(runtime.flush_jobs(&NoPublisher).is_empty());
    assert_eq!(tally(&runtime, 2), 0, "never said: its change was lost");

    count_once_saved(&runtime, 3, &[4]);
    clock.pass(QUIET);
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(stored_tally(&store, 3), Some(1));
    assert_eq!(arrived_keys(&runtime), [4]);
}

// Scenario: the same while the store fails: the recovery can neither
// write nor reload, the model stays poisoned. The store works again and
// the app state's write lands – without the poisoned model, which a write
// leaves out: it drops what waited instead of releasing it. The next that
// meets the model reloads it; 2 never arrives.
#[test]
fn a_write_that_left_a_poisoned_model_out_drops_them_too() {
    let (runtime, store, clock) = runtime_on_a_standing_clock();
    store.fail_writes(FailureKind::Passing);
    count_once_saved(&runtime, 1, &[2]);
    let panicked =
        block_on(runtime.process_event(TallyModelCommand::CountAndPanic(9), &NoPublisher));
    assert!(matches!(
        panicked,
        Err(ProcessingError::StepPanicked { .. })
    ));
    store.let_writes_land();
    clock.pass(RESERVE_PACE);
    let run = runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(run.runs, [amboss_core::JobKey::app_state()], "{run:?}");
    assert!(run.failed.is_empty(), "the write landed: {run:?}");
    let met = runtime.process_query(TallyModelQuery::Tally(2));
    assert!(
        matches!(met, Err(ProcessingError::ModelRecovering { .. })),
        "{met:?}"
    );
    assert_eq!(tally(&runtime, 1), 0, "reloaded: the unsaved count is lost");
    assert!(runtime.flush_jobs(&NoPublisher).is_empty());
    assert_eq!(tally(&runtime, 2), 0, "never said");
}

// Scenario: the app leaves the foreground: the flush writes the app state
// whatever its pace, runs the follow-up that waited for that write, and
// writes what the follow-up changed too – nothing is left unsaved. The
// jobs paused before it do not stop a flush.
#[test]
fn a_flush_of_the_jobs_runs_the_follow_ups_after_its_write() {
    let (runtime, store, _clock) = runtime_on_a_standing_clock();
    count_once_saved(&runtime, 1, &[2]);
    runtime.pause_jobs();
    assert!(runtime.flush_jobs(&NoPublisher).is_empty());
    assert_eq!(arrived_keys(&runtime), [2]);
    assert_eq!(
        (stored_tally(&store, 1), stored_tally(&store, 2)),
        (Some(1), Some(1))
    );
    assert!(!runtime.app_state_save().unsaved);
}

// Scenario: three steps name follow-ups for once their change is saved –
// two events, one, and a step that changed nothing naming one more. One
// write holds them all: they run one after the other, in the order named.
#[test]
fn follow_ups_once_saved_run_in_the_order_named() {
    let (runtime, _store, clock) = runtime_on_a_standing_clock();
    count_once_saved(&runtime, 1, &[10, 11]);
    count_once_saved(&runtime, 2, &[12]);
    block_on(runtime.process_event(TallyModelCommand::OnceSaved(vec![13]), &NoPublisher))
        .expect("named");
    assert!(
        arrived_keys(&runtime).is_empty(),
        "13 too: 1 and 2 are unsaved"
    );
    clock.pass(QUIET);
    runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(arrived_keys(&runtime), [10, 11, 12, 13]);
}

// Scenario: the job thread runs. A step names a follow-up for once its
// change is saved; the write's pace over, the thread writes and the
// follow-up runs, nobody asking. While the jobs are paused a write made on
// request lands, but the follow-up it released waits for the resume.
#[test]
fn the_job_thread_runs_the_follow_ups_a_write_released_unless_paused() {
    let within = Duration::from_secs(5);
    let jobs = Jobs::start();
    count_once_saved(&jobs.runtime, 1, &[2]);
    jobs.pass(QUIET);
    assert!(eventually(|| arrived_keys(&jobs.runtime) == [2], within));

    jobs.runtime.pause_jobs();
    count_once_saved(&jobs.runtime, 3, &[4]);
    assert!(jobs.runtime.flush_persistence_now().expect("written"));
    assert_eq!(stored_tally(&jobs.store, 3), Some(1));
    assert_eq!(arrived_keys(&jobs.runtime), [2], "paused: ready, not run");
    jobs.runtime.resume_jobs();
    assert!(eventually(|| arrived_keys(&jobs.runtime) == [2, 4], within));
}

fn primed(runtime: &FixtureRuntime) -> bool {
    runtime
        .process_query(TallyModelQuery::Primed)
        .expect("the query runs")
        .expect_tally_model_primed()
        .expect("primed or not")
}

// Scenario: the start primes the model's ephemeral state. A step panics
// holding the model: the reload from the database clears the ephemeral
// field (as a start would) – and the app's recovery plan, told which models
// came back, names the reloaded model's command that primes it again, its
// step published. Without a plan the reload is the whole recovery: the
// field stays cleared.
#[test]
fn a_reloaded_model_gets_its_ephemeral_state_back_from_the_apps_plan() {
    let unplanned = runtime();
    block_on(unplanned.process_event(TallyModelCommand::Prime, &NoPublisher)).expect("primed");
    let _ = block_on(unplanned.process_event(TallyModelCommand::CountAndPanic(9), &NoPublisher));
    assert!(
        !primed(&unplanned),
        "the reload cleared the ephemeral field"
    );

    let runtime = Arc::new(runtime());
    let told = Arc::new(Mutex::new(Vec::new()));
    let publisher = Arc::new(RecordingPublisher::default());
    runtime.on_models_recovered(
        {
            let told = told.clone();
            move |reloaded: &[ModelKind]| {
                told.lock().expect("told lock").push(reloaded.to_vec());
                vec![Events::from(TallyModelCommand::Prime)]
            }
        },
        publisher.clone(),
    );
    block_on(runtime.process_event(TallyModelCommand::Prime, &NoPublisher)).expect("primed");
    let panicked =
        block_on(runtime.process_event(TallyModelCommand::CountAndPanic(9), &NoPublisher));
    assert!(matches!(
        panicked,
        Err(ProcessingError::StepPanicked { .. })
    ));
    assert!(
        eventually(|| primed(&runtime), Duration::from_secs(2)),
        "the plan primed the model again"
    );
    assert_eq!(*told.lock().expect("told lock"), [vec![ModelKind::Tally]]);
    assert!(
        eventually(
            || !publisher.steps.lock().expect("publisher lock").is_empty(),
            Duration::from_secs(1)
        ),
        "the plan's step is published"
    );
}

// Scenario: the plan's own command panics the model again: it is reloaded
// once more, but not planned for again – the recovery does not loop; a
// later panic, after the plan ended, is planned for anew.
#[test]
fn a_recovery_plan_that_panics_again_is_not_run_again() {
    let runtime = Arc::new(runtime());
    let plans = Arc::new(AtomicUsize::new(0));
    runtime.on_models_recovered(
        {
            let plans = plans.clone();
            move |_: &[ModelKind]| {
                plans.fetch_add(1, Ordering::SeqCst);
                vec![Events::from(TallyModelCommand::PrimeAndPanic)]
            }
        },
        NoPublisher,
    );
    let _ = block_on(runtime.process_event(TallyModelCommand::CountAndPanic(9), &NoPublisher));
    assert!(eventually(
        || plans.load(Ordering::SeqCst) == 1,
        Duration::from_secs(2)
    ));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(plans.load(Ordering::SeqCst), 1, "planned once");
    assert!(!primed(&runtime), "the plan's panic was reloaded too");

    let _ = block_on(runtime.process_event(TallyModelCommand::CountAndPanic(9), &NoPublisher));
    assert!(
        eventually(|| plans.load(Ordering::SeqCst) == 2, Duration::from_secs(2)),
        "a new panic, a new plan"
    );
}

// Scenario: a recovery names two commands, the first refused: the second
// still runs – an error never stops the plan.
#[test]
fn a_recovery_command_that_fails_does_not_stop_the_next() {
    let runtime = Arc::new(runtime());
    runtime.on_models_recovered(
        |_: &[ModelKind]| {
            vec![
                Events::from(TallyModelCommand::Refuse(9)),
                Events::from(TallyModelCommand::Prime),
            ]
        },
        NoPublisher,
    );
    let _ = block_on(runtime.process_event(TallyModelCommand::CountAndPanic(9), &NoPublisher));
    assert!(
        eventually(|| primed(&runtime), Duration::from_secs(2)),
        "the command after the refused one ran"
    );
}

// Scenario: the start is a command of a model: it runs once – its own step
// and what it leads to, each published.
#[test]
fn the_start_command_runs_with_what_it_leads_to() {
    let capabilities = AppCapabilitiesImpl::new(FailingPersistence::new(), Outside::default());
    let (runtime, start) =
        LoadedRuntime::<AppCore, _>::new(RuntimeConfig::new(migrate), capabilities)
            .expect("loaded")
            .activate();
    let publisher = RecordingPublisher::default();
    block_on(runtime.report_start(
        start,
        TallyModelCommand::CountThen(10, vec![11]),
        &publisher,
    ))
    .expect("the start's command runs");
    assert_eq!((tally(&runtime, 10), tally(&runtime, 11)), (1, 1));
    assert_eq!(publisher.steps.lock().expect("publisher lock").len(), 2);
}

// Scenario: a start whose command is refused is a start all the same: the
// error is the caller's, and the runtime takes the next command.
#[test]
fn a_refused_start_command_is_the_callers_error_and_the_runtime_goes_on() {
    let capabilities = AppCapabilitiesImpl::new(FailingPersistence::new(), Outside::default());
    let (runtime, start) =
        LoadedRuntime::<AppCore, _>::new(RuntimeConfig::new(migrate), capabilities)
            .expect("loaded")
            .activate();
    let refused = block_on(runtime.report_start(start, TallyModelCommand::Refuse(1), &NoPublisher));
    assert!(refused.is_err());
    count(&runtime, 10);
    assert_eq!(tally(&runtime, 10), 1);
}

// Scenario: a fact is a command. Its own change and its follow-ups – 20,
// then 22 – run on the caller, in the order declared; what those
// follow-ups schedule (21, 23) is handed back unrun, in order, for the
// caller to run off its way.
#[test]
fn a_facts_follow_ups_run_and_what_they_schedule_is_handed_back() {
    let runtime = runtime();
    let fact = TallyModelCommand::CountChains(19, vec![vec![20, 21], vec![22, 23]]);
    let (flags, scheduled) = block_on(runtime.run_fact(fact, &NoPublisher)).expect("the fact runs");
    assert_eq!(flags.len(), 3, "the fact's step and its two follow-ups");
    assert_eq!(
        [19, 20, 22].map(|key| tally(&runtime, key)),
        [1, 1, 1],
        "the fact and its own follow-ups ran"
    );
    assert_eq!(
        [21, 23].map(|key| tally(&runtime, key)),
        [0, 0],
        "what the follow-ups scheduled did not"
    );
    assert_eq!(
        format!("{scheduled:?}"),
        format!(
            "{:?}",
            [21, 23].map(|key| amboss_core::FollowUp::InSequence(Events::from(
                TallyModelCommand::Count(key)
            )))
        )
    );
    let (_, errors) = runtime.drain_follow_ups(scheduled, &NoPublisher);
    assert!(errors.is_empty());
    assert_eq!([21, 23].map(|key| tally(&runtime, key)), [1, 1]);
}

// Scenario: a fact whose own command is refused: its error is the
// caller's, nothing ran.
#[test]
fn a_refused_fact_is_the_callers_error() {
    let runtime = runtime();
    let refused = block_on(runtime.run_fact(TallyModelCommand::Refuse(5), &NoPublisher));
    assert!(matches!(
        refused,
        Err(ProcessingError::TallyModelProcessingError(
            TallyModelProcessingError::Refused(5)
        ))
    ));
}

/// The fixture's platform event worker: a platform event below 100 is a key the
/// tally counts, 100 and above a key the outside relays (`key - 100` hops… two)
/// – two models' commands from one batch, the tally's first.
fn platform_event_worker(runtime: &Arc<FixtureRuntime>) -> amboss_runtime::PlatformEventSink<u64> {
    runtime
        .start_platform_event_worker(
            |keys: Vec<u64>| {
                let (tallied, relayed): (Vec<u64>, Vec<u64>) =
                    keys.into_iter().partition(|key| *key < 100);
                let tallies = (!tallied.is_empty())
                    .then(|| Events::from(TallyModelCommand::CountThen(0, tallied)));
                tallies
                    .into_iter()
                    .chain(
                        relayed
                            .into_iter()
                            .map(|key| Events::from(OutsideModelCommand::Relay(key, 2))),
                    )
                    .collect()
            },
            NoPublisher,
            |_| {},
        )
        .expect("the worker starts")
}

// Scenario: the platform event worker takes what arrived as one batch; the
// app's handler names the commands it means – here one of the tally's and one
// of the outside's –, each run as a fact, in order.
#[test]
fn platform_events_become_commands_through_the_apps_handler() {
    let runtime = Arc::new(runtime());
    let sink = platform_event_worker(&runtime);
    sink(12);
    sink(12);
    sink(112);
    assert!(eventually(
        || tally(&runtime, 12) == 2 && ends(&runtime) == ["112 relayed"],
        Duration::from_secs(5)
    ));
}

// Scenario: a platform event's command schedules a step whose own follow-up
// waits on the outside – a look-up, held. That follow-up runs detached:
// the worker takes the next batch and counts it while the look-up still
// waits; released, its answer lands.
#[test]
fn what_a_facts_follow_ups_schedule_does_not_hold_the_next_batch() {
    let outside = Outside::default();
    outside.0.held.lock().expect("held lock").insert(150, 5);
    outside.hold(LOOKS, true);
    let runtime = Arc::new(runtime_outside(FailingPersistence::new(), outside.clone()));
    let sink = platform_event_worker(&runtime);
    sink(150);
    assert!(eventually(
        || ends(&runtime) == ["150 relayed"],
        Duration::from_secs(5)
    ));
    sink(13);
    assert!(
        eventually(|| tally(&runtime, 13) == 1, Duration::from_secs(5)),
        "the next batch ran while the look-up waits"
    );
    assert_eq!(count_of(&runtime, 150), 0, "the look-up still waits");
    outside.hold(LOOKS, false);
    assert!(eventually(
        || count_of(&runtime, 150) == 5,
        Duration::from_secs(5)
    ));
}

/// The batches of keys the tally took, each with what the outside had
/// noted by then.
fn keys_arrived(runtime: &FixtureRuntime) -> Vec<tally_model::KeyBatch> {
    runtime
        .process_query(TallyModelQuery::Arrived)
        .expect("the query runs")
        .expect_tally_model_arrived()
        .expect("the batches")
}

/// Every key the tally took, in order, whatever the batches.
fn keys_taken(runtime: &FixtureRuntime) -> Vec<u64> {
    keys_arrived(runtime)
        .into_iter()
        .flat_map(|batch| batch.keys)
        .collect()
}

/// A batch of both models' platform events, mixed as they came.
fn mixed_batch() -> Vec<PlatformEvent> {
    use outside_model::Seen;
    vec![
        PlatformEvent::OutsideArrived(Seen::Bell(1)),
        PlatformEvent::KeysArrived(7),
        PlatformEvent::OutsideArrived(Seen::Count(2, 5)),
        PlatformEvent::KeysArrived(8),
    ]
}

// Scenario: two commands are marked `#[platform_event(…)]`: the tally's takes
// the keys, the outside's the counts and the bells. A batch mixed of all of
// them is one command each – the outside's first: the marked commands in the
// order of their models' names, as the generated API orders all it lists –,
// each with its platform events in the order they came; an empty batch is no
// command.
#[test]
fn a_batch_is_one_command_per_marked_command_in_the_declared_order() {
    use amboss_core::CorePlatformEvents;
    use outside_model::Seen;
    assert_eq!(
        format!("{:?}", AppCore::commands_of(mixed_batch())),
        format!(
            "{:?}",
            [
                Events::from(OutsideModelCommand::OutsideArrived(vec![
                    Seen::Bell(1),
                    Seen::Count(2, 5)
                ])),
                Events::from(TallyModelCommand::KeysArrived(vec![7, 8])),
            ]
        )
    );
    assert!(AppCore::commands_of(Vec::new()).is_empty());
}

// Scenario: a harness without the worker hands the runtime a batch: the
// marked commands run on the caller, with all they lead to, the outside's
// before the tally's – no registry is touched.
#[test]
fn a_batch_is_delivered_on_the_callers_thread_when_asked() {
    let runtime = runtime();
    block_on(runtime.report_platform_events(mixed_batch(), &NoPublisher))
        .expect("the commands run");
    let noted = vec!["[Bell(1), Count(2, 5)] arrived".to_string()];
    assert_eq!(ends(&runtime), noted);
    assert_eq!(
        keys_arrived(&runtime),
        [tally_model::KeyBatch {
            keys: vec![7, 8],
            noted
        }],
        "the tally's command ran after the outside's"
    );
    assert_eq!((tally(&runtime, 7), tally(&runtime, 8)), (1, 1));
}

// Scenario: the platforms report from the app's start: two keys land before the
// runtime started its platform events. The start installs the sink in each
// marked capability's registry: the two keys reach the tally's command first,
// in order; then a count, a bell and a key land – the outside's command takes
// the count and the bell, two platforms' platform events, in the order they
// came, the tally's the key. (The one test that installs: the registries are
// the process's.)
#[test]
fn the_marked_commands_get_what_their_platforms_report() {
    use outside_model::Seen;
    use platform::{BellEvent, CountEvent};
    platform::keys::platform_events::report(31);
    platform::keys::platform_events::report(32);
    let runtime = Arc::new(runtime());
    runtime
        .start_platform_events(NoPublisher, |_| {})
        .expect("the worker starts");
    assert!(eventually(
        || keys_taken(&runtime) == [31, 32],
        Duration::from_secs(5)
    ));
    platform::counts::platform_events::report(CountEvent { key: 7, count: 3 });
    platform::bells::platform_events::report(BellEvent(7));
    platform::keys::platform_events::report(33);
    assert!(eventually(
        || keys_taken(&runtime) == [31, 32, 33],
        Duration::from_secs(5)
    ));
    let seen = format!("{:?}", [Seen::Count(7, 3), Seen::Bell(7)]);
    assert!(
        eventually(
            || {
                let noted: Vec<String> = ends(&runtime)
                    .iter()
                    .filter_map(|end| end.strip_suffix(" arrived").map(str::to_string))
                    .collect();
                // One batch, or the count and the bell a batch each.
                noted == [seen.clone()]
                    || noted
                        == [
                            format!("{:?}", [Seen::Count(7, 3)]),
                            format!("{:?}", [Seen::Bell(7)]),
                        ]
            },
            Duration::from_secs(5)
        ),
        "{:?}",
        ends(&runtime)
    );
}

fn count_of(runtime: &FixtureRuntime, key: u64) -> u32 {
    runtime
        .process_query(OutsideModelQuery::CountOf(key))
        .expect("the query runs")
        .expect_outside_model_count_of()
        .expect("a count")
}

fn ends(runtime: &FixtureRuntime) -> Vec<String> {
    runtime
        .process_query(OutsideModelQuery::Ends)
        .expect("the query runs")
        .expect_outside_model_ends()
        .expect("the ends")
}

fn unsynced(runtime: &FixtureRuntime) -> Vec<u64> {
    runtime
        .process_query(OutsideModelQuery::UnsyncedKeys)
        .expect("the query runs")
        .expect_outside_model_unsynced_keys()
        .expect("the keys")
}

/// The shell: emits `command`'s event, answers when its change is made,
/// and processes the outcome on a thread of its own.
fn shell_emits(runtime: &Arc<FixtureRuntime>, command: OutsideModelCommand) {
    let changed = block_on(runtime.call_command(runtime.receive(command), &NoPublisher))
        .expect("the change is made");
    let runtime = Arc::clone(runtime);
    std::thread::spawn(move || runtime.process_outcome(changed, &NoPublisher));
}

/// A runtime on `outside` whose jobs run on a clock the test sets; every
/// failed run is noted.
struct Jobs {
    runtime: Arc<FixtureRuntime>,
    outside: Outside,
    store: FailingPersistence,
    now: Arc<std::sync::atomic::AtomicI64>,
    /// The runtime's own clock, which the app state is due on: it stands
    /// until [`Self::pass`].
    runtime_clock: MovedClock,
    failed: Arc<Mutex<Vec<(amboss_core::JobKey, String)>>>,
}

impl Jobs {
    fn start() -> Self {
        let outside = Outside::default();
        let store = FailingPersistence::new();
        let runtime_clock = MovedClock::standing();
        let runtime = Arc::new(runtime_configured(
            runtime_clock.config(),
            store.clone(),
            outside.clone(),
        ));
        let now = Arc::new(std::sync::atomic::AtomicI64::new(0));
        let failed = Arc::new(Mutex::new(Vec::new()));
        let (clock, noted) = (Arc::clone(&now), Arc::clone(&failed));
        runtime
            .start_jobs(
                move || clock.load(Ordering::SeqCst),
                NoPublisher,
                move |key, errors: &[ProcessingError]| {
                    let errors = errors.iter().map(ToString::to_string).collect::<Vec<_>>();
                    noted
                        .lock()
                        .expect("failed lock")
                        .push((key, errors.join("; ")));
                },
            )
            .expect("the job thread starts");
        Self {
            runtime,
            outside,
            store,
            now,
            runtime_clock,
            failed,
        }
    }

    /// `time` passes on the runtime's clock, and the job thread looks at
    /// it: the app state's pace without a sleep.
    fn pass(&self, time: Duration) {
        self.runtime_clock.pass(time);
        self.runtime.wake_jobs();
    }

    /// The clock shows `ms`, and the job thread looks at it.
    fn at(&self, ms: i64) {
        self.now.store(ms, Ordering::SeqCst);
        self.runtime.wake_jobs();
    }

    fn mark(&self, key: u64, count: u32, at_ms: i64) {
        self.now.store(at_ms, Ordering::SeqCst);
        shell_emits(&self.runtime, OutsideModelCommand::Mark(key, count, at_ms));
    }

    /// Whether a failed run of `key` was reported, saying `says`, within
    /// `within`.
    fn reported(&self, key: amboss_core::JobKey, says: &str, within: Duration) -> bool {
        eventually(
            || {
                self.failed
                    .lock()
                    .expect("failed lock")
                    .iter()
                    .any(|(failed, error)| *failed == key && error.contains(says))
            },
            within,
        )
    }

    /// Whether the outside got exactly `puts` within a second.
    fn puts_become(&self, puts: &[(u64, u32)]) -> bool {
        eventually(|| self.outside.puts() == puts, Duration::from_secs(1))
    }

    /// Whether nothing more than `puts` reached the outside for 150 ms.
    fn puts_stay(&self, puts: &[(u64, u32)]) -> bool {
        std::thread::sleep(Duration::from_millis(150));
        self.outside.puts() == puts
    }
}

// Scenario: the shell looks key 1 up – a read, held by the outside – and
// then sets it to 20, both ordered on the key. The set does not wait for
// the read: its turn came when the look-up's change ended, it is made and
// answered while the read still runs. The read's answer (5) lands after
// it, on the model as it is then: 25.
#[test]
fn a_change_is_made_while_the_read_before_it_still_runs() {
    let outside = Outside::default();
    outside.0.held.lock().expect("held lock").insert(1, 5);
    outside.hold(LOOKS, true);
    let runtime = Arc::new(runtime_outside(FailingPersistence::new(), outside.clone()));
    shell_emits(&runtime, OutsideModelCommand::LookUp(1));
    shell_emits(&runtime, OutsideModelCommand::Mark(1, 20, 0));
    assert_eq!(count_of(&runtime, 1), 20, "the later change is made");
    outside.hold(LOOKS, false);
    assert!(
        eventually(|| count_of(&runtime, 1) == 25, Duration::from_secs(1)),
        "the read's answer lands after the later change, merged into it"
    );
}

// Scenario: a bell is ringing – its action held – when the shell rings it
// again: the second ring is not made and ends as already running; another
// bell rings meanwhile. When the first ended, the bell rings again.
#[test]
fn an_action_in_flight_is_not_started_again() {
    let outside = Outside::default();
    outside.hold(RINGS, true);
    let runtime = Arc::new(runtime_outside(FailingPersistence::new(), outside.clone()));
    shell_emits(&runtime, OutsideModelCommand::Ring(1));
    std::thread::sleep(Duration::from_millis(50));
    block_on(runtime.process_event(OutsideModelCommand::Ring(1), &NoPublisher))
        .expect("the second ring ends");
    assert_eq!(ends(&runtime), ["1 already running"]);
    outside.hold(RINGS, false);
    assert!(eventually(
        || ends(&runtime).len() == 2,
        Duration::from_secs(1)
    ));
    block_on(runtime.process_event(OutsideModelCommand::Ring(1), &NoPublisher))
        .expect("the bell is free again");
    assert_eq!(
        ends(&runtime),
        ["1 already running", "1 rang 1", "1 rang 2"]
    );
}

// Scenario: an action always ends: the bell panics – the ring ends as
// panicked; the user does not answer within the question's timeout – it
// ends as timed out, and the app goes on; answered in time, as answered.
#[test]
fn an_action_always_ends() {
    let runtime = runtime();
    block_on(runtime.process_event(OutsideModelCommand::Ring(666), &NoPublisher))
        .expect("the ring ends");
    block_on(runtime.process_event(OutsideModelCommand::Ask(2_000), &NoPublisher))
        .expect("the question ends");
    block_on(runtime.process_event(OutsideModelCommand::Ask(0), &NoPublisher))
        .expect("the question ends");
    assert_eq!(ends(&runtime), ["666 panicked", "timed out", "answered"]);
}

// Scenario: key 1 is set at 0 ms. The job is paced 100 ms quiet: at 50 ms
// nothing is written, at 100 ms it is – no command asked for the write.
#[test]
fn a_thing_is_synced_once_it_was_quiet() {
    let jobs = Jobs::start();
    jobs.mark(1, 10, 0);
    jobs.at(50);
    assert!(jobs.puts_stay(&[]), "not before the quiet time");
    jobs.at(100);
    assert!(jobs.puts_become(&[(1, 10)]));
    assert!(eventually(
        || unsynced(&jobs.runtime).is_empty(),
        Duration::from_secs(1)
    ));
}

// Scenario: key 1 is changed every 90 ms – never quiet for 100. Latest is
// 400 ms: at 399 ms nothing is written, at 400 ms the count as it is then
// is – a thing changed without a pause is still synced.
#[test]
fn a_thing_never_quiet_is_synced_at_its_latest() {
    let jobs = Jobs::start();
    for (count, at_ms) in [(1, 0), (2, 90), (3, 180), (4, 270), (5, 360)] {
        jobs.mark(1, count, at_ms);
    }
    jobs.at(399);
    assert!(jobs.puts_stay(&[]), "not before the latest time");
    jobs.at(400);
    assert!(jobs.puts_become(&[(1, 5)]));
}

// Scenario: key 1's run is writing 10 – held by the outside – when the
// shell sets it to 20, then 30, and its time comes again. No second run
// starts beside the first. When the first ended, exactly one more run
// runs and writes the model as it is: 30. Never 20, never two at once.
#[test]
fn a_change_during_a_run_gives_one_more_run_with_the_latest_state() {
    let jobs = Jobs::start();
    jobs.outside.hold(PUTS, true);
    jobs.mark(1, 10, 0);
    jobs.at(100);
    assert!(eventually(
        || jobs.outside.putting() == 1,
        Duration::from_secs(1)
    ));
    jobs.mark(1, 20, 100);
    jobs.mark(1, 30, 110);
    jobs.at(1_000);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(jobs.outside.putting(), 1, "one run for the key");
    jobs.outside.hold(PUTS, false);
    assert!(jobs.puts_become(&[(1, 10), (1, 30)]));
    assert!(jobs.puts_stay(&[(1, 10), (1, 30)]), "and no further run");
    assert_eq!(
        jobs.outside.0.most_putting_one_key.load(Ordering::SeqCst),
        1
    );
    assert!(unsynced(&jobs.runtime).is_empty());
}

// Scenario: keys 1 and 2 are due together: their runs go on at the same
// time – both writes are inside the outside at once.
#[test]
fn two_things_run_at_the_same_time() {
    let jobs = Jobs::start();
    jobs.outside.hold(PUTS, true);
    jobs.mark(1, 10, 0);
    jobs.mark(2, 20, 0);
    jobs.at(100);
    assert!(
        eventually(|| jobs.outside.putting() == 2, Duration::from_secs(1)),
        "neither run waits for the other"
    );
    jobs.outside.hold(PUTS, false);
    assert!(eventually(
        || jobs.outside.puts().len() == 2,
        Duration::from_secs(1)
    ));
}

// Scenario: the app goes to the background right after two changes: the
// flush runs both now, whatever their time, without the job thread – and
// names nothing as left.
#[test]
fn a_flush_runs_everything_now() {
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    for key in [1, 2] {
        block_on(runtime.process_event(OutsideModelCommand::Mark(key, 7, 0), &NoPublisher))
            .expect("marked");
    }
    assert!(runtime.flush_jobs(&NoPublisher).is_empty());
    let mut puts = outside.puts();
    puts.sort_unstable();
    assert_eq!(puts, [(1, 7), (2, 7)]);
    assert!(unsynced(&runtime).is_empty());
}

// Scenario: while the jobs are paused – the app is in the background –
// a due thing gets no run; resumed, it does.
#[test]
fn paused_jobs_start_no_run() {
    let jobs = Jobs::start();
    jobs.runtime.pause_jobs();
    jobs.mark(1, 10, 0);
    jobs.at(1_000);
    assert!(jobs.puts_stay(&[]));
    jobs.runtime.resume_jobs();
    assert!(jobs.puts_become(&[(1, 10)]));
}

// Scenario: the outside is busy once: the write fails, the key stays due
// and is written by a later run. Then the outside refuses: the model
// names the key no more – it is not tried again.
#[test]
fn a_busy_write_is_tried_again_a_refused_one_is_not() {
    let jobs = Jobs::start();
    jobs.outside.0.busy_puts.store(1, Ordering::SeqCst);
    jobs.mark(1, 10, 0);
    jobs.at(100);
    assert!(
        eventually(
            || jobs.outside.puts() == [(1, 10), (1, 10)],
            Duration::from_secs(3)
        ),
        "tried again after the busy answer"
    );
    assert!(eventually(
        || unsynced(&jobs.runtime).is_empty(),
        Duration::from_secs(1)
    ));

    jobs.outside.0.refusing.store(true, Ordering::SeqCst);
    jobs.mark(2, 20, 200);
    jobs.at(300);
    assert!(eventually(
        || jobs.outside.puts().len() == 3,
        Duration::from_secs(1)
    ));
    jobs.at(5_000);
    std::thread::sleep(Duration::from_millis(1_300));
    assert_eq!(
        jobs.outside.puts().len(),
        3,
        "a refused write is not retried"
    );
}

// Scenario: one key's run fails while another key's run goes on: the failure is
// reported, the other is written. Then a key's run panics: reported too
// (the model it held is as before the step), and a key changed after it
// gets its run – the jobs go on.
#[test]
fn a_failed_or_panicked_run_is_reported() {
    let jobs = Jobs::start();
    let reported = |key: u64, says: &str| {
        let key = amboss_core::JobKey::by_id("outside", &key);
        eventually(
            || {
                jobs.failed
                    .lock()
                    .expect("failed lock")
                    .iter()
                    .any(|(failed, error)| *failed == key && error.contains(says))
            },
            Duration::from_secs(1),
        )
    };
    jobs.mark(outside_model::FAILING, 1, 0);
    jobs.mark(3, 30, 0);
    jobs.at(100);
    assert!(jobs.puts_become(&[(3, 30)]));
    assert!(reported(outside_model::FAILING, "no run for 13"));

    jobs.mark(outside_model::PANICKING, 1, 200);
    jobs.at(300);
    assert!(reported(outside_model::PANICKING, "planned panic in a run"));
    jobs.mark(4, 40, 400);
    jobs.at(500);
    assert!(jobs.puts_become(&[(3, 30), (4, 40)]));
}

// Scenario: a command changes what is due and reports no model changed –
// what is due is read from state no view shows (a read stamped for a file
// that changed). The job thread, waiting with nothing due, is asked again
// all the same: the key gets its run, without another change and without
// the clock being told.
#[test]
fn a_change_without_a_flag_gets_its_run() {
    let jobs = Jobs::start();
    // The thread asked once and waits: nothing is due.
    std::thread::sleep(Duration::from_millis(100));
    block_on(
        jobs.runtime
            .process_event(OutsideModelCommand::OweQuietly(1, 1), &NoPublisher),
    )
    .expect("owed");
    assert!(
        jobs.puts_become(&[(1, 1)]),
        "the ledger's run ran: {:?}",
        jobs.outside.puts()
    );
}

// Scenario: a key's run fails. The thing is free again: after a rest of
// a second on the app's clock the job thread starts its run once more –
// as long as the model names it. The clock standing at 1 099 ms, it rests;
// at 1 100 it is tried again, without the test sleeping out a second.
#[test]
fn a_failed_run_is_tried_again_after_a_rest() {
    let jobs = Jobs::start();
    jobs.mark(outside_model::FAILING, 1, 0);
    jobs.at(100);
    let tries = || jobs.failed.lock().expect("failed lock").len();
    assert!(eventually(|| tries() == 1, Duration::from_secs(1)));
    jobs.at(1_099);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(tries(), 1, "not at once: the thing rests");
    jobs.at(1_100);
    assert!(eventually(|| tries() == 2, Duration::from_secs(5)));
}

// Scenario: a run's command – the one that writes – is fired outside a
// run: it is refused, the outside is neither looked at nor written.
#[test]
fn a_runs_command_is_refused_outside_a_run() {
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    block_on(runtime.process_event(OutsideModelCommand::Mark(1, 10, 0), &NoPublisher))
        .expect("marked");
    let refused = block_on(runtime.process_event(OutsideModelCommand::RunOutside(1), &NoPublisher));
    assert!(matches!(refused, Err(ProcessingError::OutsideJobRun)));
    assert_eq!(outside.0.looks.load(Ordering::SeqCst), 0);
    assert!(outside.puts().is_empty());
}

/// The job key of the outside's `key`.
fn outside_key(key: u64) -> amboss_core::JobKey {
    amboss_core::JobKey::by_id("outside", &key)
}

/// The outside's runs of a run of the due jobs – without the app
/// state's, whose pace runs on the runtime's own clock.
fn outside_runs(run: &amboss_runtime::JobsRan<AppCore>) -> Vec<amboss_core::JobKey> {
    run.runs
        .iter()
        .copied()
        .filter(|key| key.job() == "outside")
        .collect()
}

fn marked(runtime: &FixtureRuntime, key: u64, count: u32, at_ms: i64) {
    block_on(runtime.process_event(OutsideModelCommand::Mark(key, count, at_ms), &NoPublisher))
        .expect("marked");
}

// Scenario: a shell without the job thread – a test's harness, a CLI –
// asks for what is due on its own clock. Key 1 is set at 0 ms, key 2 at
// 80. At 99 ms nothing is due and nothing runs; at 100 only key 1 gets its
// run, on the caller's thread – written when the call returns; at 180
// key 2; at 180 again nothing is left.
#[test]
fn the_due_jobs_run_on_the_callers_thread_when_asked() {
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    marked(&runtime, 1, 7, 0);
    marked(&runtime, 2, 8, 80);
    assert_eq!(outside_runs(&runtime.run_due_jobs(99, &NoPublisher)), []);
    let run = runtime.run_due_jobs(100, &NoPublisher);
    assert_eq!(outside_runs(&run), [outside_key(1)]);
    assert!(run.failed.is_empty(), "{run:?}");
    assert_eq!(outside.puts(), [(1, 7)]);
    assert_eq!(
        outside_runs(&runtime.run_due_jobs(180, &NoPublisher)),
        [outside_key(2)]
    );
    assert_eq!(outside_runs(&runtime.run_due_jobs(180, &NoPublisher)), []);
    assert_eq!(outside.puts(), [(1, 7), (2, 8)]);
    assert!(unsynced(&runtime).is_empty());
}

// Scenario: a key whose every run leaves it due at once (a model that
// names the thing again right away: a rename first, then the delete). It
// never spins: one call of the due jobs gives it three runs and
// returns; a second call within the second of the caller's clock gives it
// none – at 1 099 ms neither –, a call at 1 100 three more, without
// sleeping. With the job thread it gets three runs while the app's
// clock stands, and three more once the clock moved a second on.
#[test]
fn a_thing_due_again_at_once_does_not_spin() {
    let restless = outside_key(outside_model::RESTLESS);
    let runtime = runtime_outside(FailingPersistence::new(), Outside::default());
    marked(&runtime, outside_model::RESTLESS, 1, 0);
    let three = [restless; amboss_runtime::RUNS_A_SECOND];
    assert_eq!(
        outside_runs(&runtime.run_due_jobs(100, &NoPublisher)),
        three
    );
    assert_eq!(outside_runs(&runtime.run_due_jobs(100, &NoPublisher)), []);
    assert_eq!(outside_runs(&runtime.run_due_jobs(1_099, &NoPublisher)), []);
    assert_eq!(
        outside_runs(&runtime.run_due_jobs(1_100, &NoPublisher)),
        three
    );

    let jobs = Jobs::start();
    jobs.mark(outside_model::RESTLESS, 1, 0);
    jobs.at(100);
    let runs = || {
        ends(&jobs.runtime)
            .iter()
            .filter(|end| *end == "a restless run")
            .count()
    };
    assert!(eventually(
        || runs() == amboss_runtime::RUNS_A_SECOND,
        Duration::from_secs(1)
    ));
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        runs(),
        amboss_runtime::RUNS_A_SECOND,
        "three while the clock stands"
    );
    jobs.at(1_100);
    assert!(
        eventually(
            || runs() == 2 * amboss_runtime::RUNS_A_SECOND,
            Duration::from_secs(1)
        ),
        "three more a second on"
    );
}

// Scenario: a harness without the job thread, on a clock of its own: a
// key's run fails at 100 ms. A call at 1 099 leaves it at rest; a call at
// 1 100 – a second on the caller's clock – tries it again, without the
// test sleeping.
#[test]
fn a_failed_run_rests_a_second_of_the_callers_clock() {
    let failing = outside_key(outside_model::FAILING);
    let runtime = runtime_outside(FailingPersistence::new(), Outside::default());
    marked(&runtime, outside_model::FAILING, 1, 0);
    let run = runtime.run_due_jobs(100, &NoPublisher);
    assert_eq!(outside_runs(&run), [failing]);
    assert_eq!(run.failed.len(), 1, "{run:?}");
    assert_eq!(outside_runs(&runtime.run_due_jobs(1_099, &NoPublisher)), []);
    assert_eq!(
        outside_runs(&runtime.run_due_jobs(1_100, &NoPublisher)),
        [failing]
    );
}

/// The job key of the ledger's `key`.
fn ledger_key(key: u64) -> amboss_core::JobKey {
    amboss_core::JobKey::by_id("ledger", &key)
}

/// The ledger's runs of a run of the due jobs.
fn ledger_runs(run: &amboss_runtime::JobsRan<AppCore>) -> Vec<amboss_core::JobKey> {
    run.runs
        .iter()
        .copied()
        .filter(|key| key.job() == "ledger")
        .collect()
}

fn owed(runtime: &FixtureRuntime, key: u64, puts: u32) {
    block_on(runtime.process_event(OutsideModelCommand::Owe(key, puts), &NoPublisher))
        .expect("owed");
}

fn owed_by(runtime: &FixtureRuntime, key: u64) -> u32 {
    runtime
        .process_query(OutsideModelQuery::OwedBy(key))
        .expect("the query runs")
        .expect_outside_model_owed_by()
        .expect("the puts owed")
}

fn ledger_asked(runtime: &FixtureRuntime, key: u64) -> u32 {
    runtime
        .process_query(OutsideModelQuery::LedgerAsked(key))
        .expect("the query runs")
        .expect_outside_model_ledger_asked()
        .expect("the askings")
}

// Scenario: key 1 owes the outside five puts. Its run is asked again: the
// command names one put, the put's result is recorded, the command is
// asked again. One call of the due jobs, the clock standing: one run,
// five puts – a run a put would meet the floor at three.
#[test]
fn a_run_runs_its_steps_in_one_run() {
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    owed(&runtime, 1, 5);
    let run = runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(ledger_runs(&run), [ledger_key(1)]);
    assert!(run.failed.is_empty(), "{run:?}");
    assert_eq!(outside.puts(), [(1, 5), (1, 4), (1, 3), (1, 2), (1, 1)]);
    assert_eq!(owed_by(&runtime, 1), 0);
}

// Scenario: the ledger's check asks the outside whether it takes
// puts – an inline call, as a check reads the clock. Closed: key 1
// owes a put and nothing is due; open again, the same question names it
// and its run starts.
#[test]
fn a_check_reads_a_capabilitys_inline_view() {
    let outside = Outside::default();
    outside.0.ledger_closed.store(true, Ordering::SeqCst);
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    owed(&runtime, 1, 1);
    assert!(ledger_runs(&runtime.run_due_jobs(0, &NoPublisher)).is_empty());
    outside.0.ledger_closed.store(false, Ordering::SeqCst);
    assert_eq!(
        ledger_runs(&runtime.run_due_jobs(0, &NoPublisher)),
        [ledger_key(1)]
    );
    assert_eq!(outside.puts(), [(1, 1)]);
}

// Scenario: key 1 owes five puts. The run's command runs six times: five
// name a put, the sixth names no step – that ends the run. The key is
// named no more: the next call gives it no run.
#[test]
fn a_run_ends_when_its_command_names_no_step() {
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    owed(&runtime, 1, 5);
    let run = runtime.run_due_jobs(0, &NoPublisher);
    assert!(run.failed.is_empty(), "{run:?}");
    assert_eq!(ledger_asked(&runtime, 1), 6);
    assert_eq!(outside.puts().len(), 5);
    assert_eq!(ledger_runs(&runtime.run_due_jobs(0, &NoPublisher)), []);
    assert_eq!(ledger_asked(&runtime, 1), 6);
}

// Scenario: a key whose command names a put every time it is asked – its
// puts never get fewer. The run stops at its bound: `STEPS_A_RUN` puts,
// then the run failed, saying so. The key rests: no run within the
// second of the caller's clock; a second on it is tried again.
#[test]
fn a_run_that_never_ends_stops_at_its_bound_and_rests() {
    let endless = ledger_key(outside_model::ENDLESS);
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    owed(&runtime, outside_model::ENDLESS, 1);
    let run = runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(ledger_runs(&run), [endless]);
    assert!(
        matches!(
            run.failed.as_slice(),
            [(key, errors)] if *key == endless && matches!(
                errors.as_slice(),
                [ProcessingError::RunWithoutEnd { job, steps }]
                    if job == "ledger" && *steps as usize == amboss_runtime::STEPS_A_RUN
            )
        ),
        "{run:?}"
    );
    assert_eq!(outside.puts().len(), amboss_runtime::STEPS_A_RUN);
    assert_eq!(ledger_runs(&runtime.run_due_jobs(999, &NoPublisher)), []);
    assert_eq!(outside.puts().len(), amboss_runtime::STEPS_A_RUN);
    assert_eq!(
        ledger_runs(&runtime.run_due_jobs(1_000, &NoPublisher)),
        [endless]
    );
    assert_eq!(outside.puts().len(), 2 * amboss_runtime::STEPS_A_RUN);
}

// Scenario: a key owes three puts; the second put's result is not recorded
// – its step fails. That ends the run: failed, with the step's error, the
// command not asked a third time, no third put. The key rests.
#[test]
fn a_failed_step_ends_a_run() {
    let unrecorded = ledger_key(outside_model::UNRECORDED);
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    owed(&runtime, outside_model::UNRECORDED, 3);
    let run = runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(ledger_runs(&run), [unrecorded]);
    assert!(
        matches!(
            run.failed.as_slice(),
            [(key, errors)] if *key == unrecorded
                && errors.len() == 1
                && errors[0].to_string().contains("is not recorded")
        ),
        "{run:?}"
    );
    assert_eq!(outside.puts().len(), 2);
    assert_eq!(ledger_asked(&runtime, outside_model::UNRECORDED), 2);
    assert_eq!(owed_by(&runtime, outside_model::UNRECORDED), 2);
    assert_eq!(ledger_runs(&runtime.run_due_jobs(0, &NoPublisher)), []);
}

// Scenario: a key owes three puts; asked the second time its command
// clears the ledger and every unsynced key – key 2's too – and panics.
// That ends the run: failed, reported, no further put. The model is as
// before that step: the first put recorded, two still owed, key 2 still
// unsynced.
#[test]
fn a_panicking_step_ends_a_run_and_keeps_the_model() {
    let panicking = ledger_key(outside_model::PANICKING_AGAIN);
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    marked(&runtime, 2, 20, 0);
    owed(&runtime, outside_model::PANICKING_AGAIN, 3);
    let run = runtime.run_due_jobs(0, &NoPublisher);
    assert_eq!(ledger_runs(&run), [panicking]);
    assert!(
        matches!(
            run.failed.as_slice(),
            [(key, errors)] if *key == panicking
                && matches!(errors.as_slice(), [ProcessingError::StepPanicked { message }]
                    if message.contains("planned panic at a run's second asking"))
        ),
        "{run:?}"
    );
    assert_eq!(outside.puts(), [(outside_model::PANICKING_AGAIN, 3)]);
    assert_eq!(owed_by(&runtime, outside_model::PANICKING_AGAIN), 2);
    assert_eq!(ledger_asked(&runtime, outside_model::PANICKING_AGAIN), 1);
    assert_eq!(unsynced(&runtime), [2]);
}

// Scenario: key 1 owes one put; while it is written – held by the outside
// – the shell makes it owe one more. The change is in the model when the
// command is asked again: the same run writes the second put too. One
// run, both written, nothing owed.
#[test]
fn a_change_during_a_run_is_in_its_next_step() {
    let outside = Outside::default();
    let runtime = Arc::new(runtime_outside(FailingPersistence::new(), outside.clone()));
    outside.hold(PUTS, true);
    owed(&runtime, 1, 1);
    let running = {
        let runtime = Arc::clone(&runtime);
        std::thread::spawn(move || runtime.run_due_jobs(0, &NoPublisher))
    };
    assert!(eventually(
        || outside.putting() == 1,
        Duration::from_secs(1)
    ));
    owed(&runtime, 1, 1);
    outside.hold(PUTS, false);
    let run = running.join().expect("the run does not panic");
    assert_eq!(ledger_runs(&run), [ledger_key(1)]);
    assert!(run.failed.is_empty(), "{run:?}");
    assert_eq!(outside.puts(), [(1, 1), (1, 1)]);
    assert_eq!(owed_by(&runtime, 1), 0);
}

// Scenario: the app goes to the background while key 1 owes five puts:
// the flush runs its run to the end – five puts, more than the three
// runs a flush gives a thing – and names nothing as left.
#[test]
fn a_flush_runs_a_run_to_its_end() {
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    owed(&runtime, 1, 5);
    assert!(runtime.flush_jobs(&NoPublisher).is_empty());
    assert_eq!(outside.puts().len(), 5);
    assert_eq!(owed_by(&runtime, 1), 0);
    assert_eq!(ledger_asked(&runtime, 1), 6);
}

// Scenario: key 1 owes three puts; its run is at the first – held by the
// outside – when the jobs are paused. A run in flight ends: asked again
// it writes all three, the pause is not looked at between two askings. A
// put owed after that starts no run while paused; resumed, it is written.
#[test]
fn a_pause_lets_a_run_end() {
    let jobs = Jobs::start();
    jobs.outside.hold(PUTS, true);
    owed(&jobs.runtime, 1, 3);
    jobs.at(0);
    assert!(eventually(
        || jobs.outside.putting() == 1,
        Duration::from_secs(1)
    ));
    jobs.runtime.pause_jobs();
    jobs.outside.hold(PUTS, false);
    assert!(jobs.puts_become(&[(1, 3), (1, 2), (1, 1)]));
    assert!(eventually(
        || owed_by(&jobs.runtime, 1) == 0,
        Duration::from_secs(1)
    ));
    owed(&jobs.runtime, 1, 1);
    jobs.at(0);
    assert!(
        jobs.puts_stay(&[(1, 3), (1, 2), (1, 1)]),
        "paused: no run starts"
    );
    jobs.runtime.resume_jobs();
    assert!(jobs.puts_become(&[(1, 3), (1, 2), (1, 1), (1, 1)]));
}

// Scenario: key 1's run reads, then writes: its command, asked again,
// chooses each step from what the last one recorded – one look at the
// outside, one put of the model's count, then none: one run. Key 2 is set
// to what the outside holds already: its run looks once and writes
// nothing. Neither is named any more.
#[test]
fn a_runs_command_chooses_each_step_from_what_the_last_recorded() {
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    marked(&runtime, 1, 7, 0);
    let run = runtime.run_due_jobs(100, &NoPublisher);
    assert_eq!(outside_runs(&run), [outside_key(1)]);
    assert!(run.failed.is_empty(), "{run:?}");
    assert_eq!(outside.0.looks.load(Ordering::SeqCst), 1);
    assert_eq!(outside.puts(), [(1, 7)]);
    assert!(unsynced(&runtime).is_empty());

    outside.0.held.lock().expect("held lock").insert(2, 8);
    marked(&runtime, 2, 8, 100);
    let run = runtime.run_due_jobs(200, &NoPublisher);
    assert_eq!(outside_runs(&run), [outside_key(2)]);
    assert!(run.failed.is_empty(), "{run:?}");
    assert_eq!(outside.0.looks.load(Ordering::SeqCst), 2);
    assert_eq!(outside.puts(), [(1, 7)], "nothing to write for key 2");
    assert!(unsynced(&runtime).is_empty());
}

// Scenario: the panicking key's run clears every unsynced key – key 2's
// too, changed but not due yet – and then panics. The run is reported and
// its key is free; the model is as before the step, not reloaded from the
// store (which would drop what is not synced): key 2 is still named, with
// its count, and synced at its time. The panicking key rests meanwhile.
#[test]
fn a_panicking_run_loses_no_other_things_unsynced_state() {
    let outside = Outside::default();
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    marked(&runtime, outside_model::PANICKING, 1, 0);
    marked(&runtime, 2, 20, 50);
    let run = runtime.run_due_jobs(100, &NoPublisher);
    assert!(
        run.failed.iter().any(|(key, errors)| {
            *key == outside_key(outside_model::PANICKING)
                && errors
                    .iter()
                    .any(|error| error.to_string().contains("planned panic"))
        }),
        "{run:?}"
    );
    assert_eq!(unsynced(&runtime), [2, outside_model::PANICKING]);
    assert_eq!(count_of(&runtime, 2), 20);
    let run = runtime.run_due_jobs(150, &NoPublisher);
    assert_eq!(
        outside_runs(&run),
        [outside_key(2)],
        "the panicking key rests"
    );
    assert_eq!(outside.puts(), [(2, 20)]);
}

// Scenario: the app state is a thing of the job book. The disk fails: its
// write is reported as the app state's failed run, and the change is kept.
// While the jobs are paused – the app in the background – nothing is
// written even once the disk works; resumed, the change is written.
#[test]
fn the_app_state_is_a_job_paused_and_reported_as_the_others() {
    let jobs = Jobs::start();
    jobs.store.fail_writes(FailureKind::Passing);
    block_on(
        jobs.runtime
            .process_event(TallyModelCommand::Count(30), &NoPublisher),
    )
    .expect("counted");
    jobs.pass(QUIET);
    assert!(jobs.reported(amboss_core::JobKey::app_state(), "", Duration::from_secs(5)));
    jobs.runtime.pause_jobs();
    jobs.store.let_writes_land();
    jobs.pass(PAST_DEBOUNCE * 2);
    assert_eq!(stored_tally(&jobs.store, 30), None, "paused: not written");
    jobs.runtime.resume_jobs();
    assert!(
        eventually(
            || stored_tally(&jobs.store, 30) == Some(1),
            Duration::from_secs(5)
        ),
        "written once resumed"
    );
}

// Scenario: without the job thread nothing writes the app state by
// itself, though its quiet time is over; the shell's flush of the jobs
// writes it, whatever its pace.
#[test]
fn a_flush_of_the_jobs_writes_the_app_state() {
    let (clock, store) = (MovedClock::standing(), FailingPersistence::new());
    let runtime = runtime_configured(clock.config(), store.clone(), Outside::default());
    count(&runtime, 31);
    clock.pass(PAST_DEBOUNCE);
    assert_eq!(stored_tally(&store, 31), None, "no thread wrote it");
    count(&runtime, 31);
    assert_eq!(stored_tally(&store, 31), None, "nor a step");
    assert!(runtime.flush_jobs(&NoPublisher).is_empty());
    assert_eq!(stored_tally(&store, 31), Some(2));
}

// Scenario: key 1 is probed – a read with two retries, 300 ms in all. The
// outside is busy twice: it is asked three times and its answer taken.
// Busy five times: the third answer, busy, is the result. Held past the
// 300 ms: the probe ends as timed out then, and the answer that comes
// after is dropped – one end per probe, always.
#[test]
fn a_read_is_retried_and_given_up_as_declared() {
    let outside = Outside::default();
    outside.0.held.lock().expect("held lock").insert(1, 5);
    let runtime = runtime_outside(FailingPersistence::new(), outside.clone());
    let probe = || {
        block_on(runtime.process_event(OutsideModelCommand::Probe(1), &NoPublisher))
            .expect("probed");
    };
    outside.0.busy_probes.store(2, Ordering::SeqCst);
    probe();
    assert_eq!(outside.0.probes.load(Ordering::SeqCst), 3);
    outside.0.busy_probes.store(5, Ordering::SeqCst);
    probe();
    assert_eq!(outside.0.probes.load(Ordering::SeqCst), 6);
    outside.0.busy_probes.store(0, Ordering::SeqCst);
    outside.hold(PROBES, true);
    let started = Instant::now();
    probe();
    let waited = started.elapsed();
    // The outside is held for as long as the test holds it: a probe not
    // given up would never end. The upper bound only says "ended by
    // itself", generous for a loaded machine; the lower one is the pace.
    assert!(
        waited >= Duration::from_millis(300) && waited < Duration::from_secs(10),
        "given up at its timeout: {waited:?}"
    );
    outside.hold(PROBES, false);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        ends(&runtime),
        [
            "probe 1 found 5",
            "probe 1 failed Busy",
            "probe 1 timed out"
        ]
    );
}

// Scenario: the user is asked and answers only after the question's
// 100 ms timeout: the action ends as timed out, and the answer that comes
// later is dropped – no second end.
#[test]
fn an_action_answered_late_ends_once_timed_out() {
    let runtime = runtime();
    block_on(runtime.process_event(OutsideModelCommand::Ask(300), &NoPublisher))
        .expect("the question ends");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(ends(&runtime), ["timed out"]);
}

// Scenario: a command calls the outside's inline method under the model's
// lock, through the capability's inline view – the fixture's capability,
// its reads, writes and actions not reachable there.
#[test]
fn a_command_calls_a_capability_through_its_inline_view() {
    let runtime = runtime();
    block_on(runtime.process_event(OutsideModelCommand::Label(3), &NoPublisher)).expect("labelled");
    assert_eq!(ends(&runtime), ["3 is key 3"]);
    // A glob import of the contract does not bring the view beside the
    // trait: a call on the concrete capability finds its method once.
    use outside_effects::*;
    assert_eq!(Outside::default().name_of(3), "key 3");
}

// ---------------------------------------------------------------------------
// The core reaches the saving: a view borrows its standing, a command's
// outcome pauses and resumes it.

/// The saving's line, pulled through bytes as a shell pulls it:
/// `View_SavingLine { value: SavingLine }`, the enum's byte at slot 0.
fn saving_line_pulled(runtime: &FixtureRuntime) -> saving_views::SavingLine {
    let pulled = runtime
        .pull_view(ViewKind::SavingLine.to_u16(), &[], None)
        .expect("the view is pulled");
    let amboss_runtime::Pulled::Changed { bytes, .. } = pulled else {
        panic!("a pull without a digest hands the view");
    };
    let value = amboss_core::flat::FlatBuffer::new(bytes.as_slice())
        .root()
        .and_then(|root| root.scalar::<u8>(4, 0))
        .expect("a View_SavingLine");
    match value {
        0 => saving_views::SavingLine::Hidden,
        1 => saving_views::SavingLine::StorageFull,
        2 => saving_views::SavingLine::Failing,
        3 => saving_views::SavingLine::Paused,
        other => panic!("no SavingLine {other}"),
    }
}

/// The saving's unsound spell, pulled through bytes:
/// `View_SavingSpell { value: u32 }`, the serial at slot 0.
fn saving_spell_pulled(runtime: &FixtureRuntime) -> u32 {
    let pulled = runtime
        .pull_view(ViewKind::SavingSpell.to_u16(), &[], None)
        .expect("the view is pulled");
    let amboss_runtime::Pulled::Changed { bytes, .. } = pulled else {
        panic!("a pull without a digest hands the view");
    };
    amboss_core::flat::FlatBuffer::new(bytes.as_slice())
        .root()
        .and_then(|root| root.scalar::<u32>(4, 0))
        .expect("a View_SavingSpell")
}

fn steps(publisher: &RecordingPublisher) -> Vec<Vec<String>> {
    std::mem::take(&mut *publisher.steps.lock().expect("publisher lock"))
}

// Scenario: the problem bar's line of the saving is a view that borrows
// the runtime's standing. It is made stale by exactly the flag of the
// standing, which no model's change reaches. The saving fails: the next
// step publishes its model's flags and then the standing's – the line,
// pulled through bytes, shows "failing". A further step with the standing
// as it was publishes no standing; a second failed try changes the count
// – stale again. The write lands: stale once more, the line hidden.
#[test]
fn a_view_of_the_saving_goes_stale_on_each_change_of_its_standing_and_not_otherwise() {
    assert!(dirty_views(&[UpdatedModelsFlag::SaveStanding]).contains(&ViewKind::SavingLine));
    assert!(!dirty_views(&[UpdatedModelsFlag::TallyModel]).contains(&ViewKind::SavingLine));
    assert_eq!(UpdatedModelsFlag::SaveStanding.containing_model(), None);
    assert_eq!(UpdatedModelsFlag::SaveStanding.persisted_model(), None);

    let store = FailingPersistence::new();
    let runtime = runtime_outside(store.clone(), Outside::default());
    let publisher = RecordingPublisher::default();
    assert_eq!(
        saving_line_pulled(&runtime),
        saving_views::SavingLine::Hidden
    );
    block_on(runtime.process_event(TallyModelCommand::Count(60), &publisher)).expect("counted");
    assert_eq!(steps(&publisher), [vec!["TallyModel".to_string()]]);

    store.fail_writes(FailureKind::Passing);
    assert!(runtime.flush_persistence_now().is_err());
    assert_eq!(
        saving_line_pulled(&runtime),
        saving_views::SavingLine::Failing
    );
    block_on(runtime.process_event(TallyModelCommand::Count(61), &publisher)).expect("counted");
    assert_eq!(
        steps(&publisher),
        [
            vec!["TallyModel".to_string()],
            vec!["SaveStanding".to_string()]
        ]
    );
    block_on(runtime.process_event(TallyModelCommand::Count(62), &publisher)).expect("counted");
    assert_eq!(steps(&publisher), [vec!["TallyModel".to_string()]]);

    assert!(runtime.flush_persistence_now().is_err());
    let ran = runtime.run_due_jobs(0, &publisher);
    assert!(ran.runs.is_empty(), "nothing due: {:?}", ran.runs);
    assert_eq!(steps(&publisher), [vec!["SaveStanding".to_string()]]);

    store.let_writes_land();
    assert!(runtime.flush_persistence_now().is_ok());
    assert_eq!(
        saving_line_pulled(&runtime),
        saving_views::SavingLine::Hidden
    );
    block_on(runtime.process_event(TallyModelCommand::Count(63), &publisher)).expect("counted");
    assert_eq!(
        steps(&publisher),
        [
            vec!["TallyModel".to_string()],
            vec!["SaveStanding".to_string()]
        ]
    );
}

// Scenario: the user presses "Pause" on the failing saving's line, and
// the app's command asks it in its outcome: the runtime pauses after the
// step – told to the listener, the line stale and "paused" in the same
// step. Paused means paused: with space again, a flush tries no write. The
// command asking "Resume" ends it: the write is tried, lands, sound.
#[test]
fn a_command_s_outcome_pauses_and_resumes_the_saving() {
    let store = FailingPersistence::new();
    let (runtime, heard) = runtime_telling(&store);
    let publisher = RecordingPublisher::default();
    count(&runtime, 64);
    store.fail_writes(FailureKind::Passing);
    assert!(runtime.flush_persistence_now().is_err());
    assert!(matches!(
        runtime.app_state_save().standing,
        SaveStanding::NotSaved(_)
    ));

    block_on(runtime.process_event(TallyModelCommand::PauseSaving, &publisher))
        .expect("asked to pause");
    assert!(matches!(
        runtime.app_state_save().standing,
        SaveStanding::Paused(_)
    ));
    assert!(matches!(told(&heard).last(), Some(SaveStanding::Paused(_))));
    assert_eq!(
        steps(&publisher),
        [Vec::<String>::new(), vec!["SaveStanding".to_string()]]
    );
    assert_eq!(
        saving_line_pulled(&runtime),
        saving_views::SavingLine::Paused
    );

    store.let_writes_land();
    let before = store.transactions();
    assert!(runtime.flush_persistence_now().is_ok());
    assert_eq!(store.transactions(), before, "no write was tried");

    block_on(runtime.process_event(TallyModelCommand::ResumeSaving, &publisher))
        .expect("asked to resume");
    assert!(runtime.flush_persistence_now().is_ok());
    assert_eq!(runtime.app_state_save().standing, SaveStanding::Sound);
    assert_eq!(told(&heard).last(), Some(&SaveStanding::Sound));
    assert_eq!(stored_tally(&store, 64), Some(1));
    assert_eq!(
        saving_line_pulled(&runtime),
        saving_views::SavingLine::Hidden
    );
}

// Scenario: the user presses "Solved" on the failing saving's line, and
// the app's command asks it in its outcome: the runtime checks the saving
// after the step, as `check_app_state_saving` does. The storage still
// full: the write is tried now, before its next try is due, and fails
// again – counted, told to the listener, the line stale in the same step
// and failing still. Space freed, "Solved" again: written at once, sound –
// told, the line stale and hidden in the same step. The saving paused,
// "Solved": paused means paused – no write is tried, the standing stays,
// no view is stale.
#[test]
fn a_command_s_outcome_checks_the_saving_now() {
    let (clock, store) = (MovedClock::standing(), FailingPersistence::new());
    let runtime = runtime_configured(clock.config(), store.clone(), Outside::default());
    let heard = saving_told(&runtime);
    let publisher = RecordingPublisher::default();
    let tries = || {
        let failed = runtime.app_state_save().standing.failed();
        failed.map(|failed| failed.tries.get())
    };
    let check = || {
        block_on(runtime.process_event(TallyModelCommand::CheckSaving, &publisher))
            .expect("asked to check");
    };
    store.fill();
    count(&runtime, 65);
    assert!(runtime.flush_persistence_now().is_err());
    assert_eq!(tries(), Some(1));

    check();
    assert_eq!(tries(), Some(2), "tried now, before its pace, and counted");
    assert!(matches!(
        told(&heard).last(),
        Some(SaveStanding::NotSaved(failed)) if failed.tries.get() == 2
    ));
    assert_eq!(
        steps(&publisher),
        [Vec::<String>::new(), vec!["SaveStanding".to_string()]]
    );
    assert_eq!(
        saving_line_pulled(&runtime),
        saving_views::SavingLine::Failing
    );

    store.let_writes_land();
    check();
    assert_eq!(runtime.app_state_save().standing, SaveStanding::Sound);
    assert!(!runtime.app_state_save().unsaved);
    assert_eq!(stored_tally(&store, 65), Some(1));
    assert_eq!(told(&heard).last(), Some(&SaveStanding::Sound));
    assert_eq!(
        steps(&publisher),
        [Vec::<String>::new(), vec!["SaveStanding".to_string()]]
    );
    assert_eq!(
        saving_line_pulled(&runtime),
        saving_views::SavingLine::Hidden
    );

    store.fail_writes(FailureKind::Passing);
    count(&runtime, 66);
    assert!(runtime.flush_persistence_now().is_err());
    block_on(runtime.process_event(TallyModelCommand::PauseSaving, &publisher))
        .expect("asked to pause");
    let paused = runtime.app_state_save().standing;
    assert!(matches!(paused, SaveStanding::Paused(_)));
    steps(&publisher);
    let told_before = told(&heard).len();
    store.let_writes_land();
    let before = store.transactions();
    check();
    assert_eq!(store.transactions(), before, "no write was tried");
    assert_eq!(runtime.app_state_save().standing, paused);
    assert_eq!(told(&heard).len(), told_before, "nothing changed to tell");
    assert_eq!(steps(&publisher), [Vec::<String>::new()]);
    assert_eq!(stored_tally(&store, 66), None);
}

// Scenario: the problem bar's line shows which unsound spell the saving is
// in, and the user's "Solved" carries it back – a claim of that spell.
// The storage fills: the write lands on the reserve, everything saved, the
// storage full – the first spell. A write fails: not saved, the same
// spell; it lands again: full, the same spell still. "Solved" makes the
// reserve again: sound – the spell shown is the last one, the standing
// says it is over. A write fails again: a new spell, and the views that
// borrow it are stale with it. Paused, it stays that spell.
#[test]
fn the_saving_s_unsound_spell_is_counted_where_the_views_read_it() {
    assert!(dirty_views(&[UpdatedModelsFlag::SaveStanding]).contains(&ViewKind::SavingSpell));
    let store = FailingPersistence::with_reserve();
    let runtime = runtime_outside(store.clone(), Outside::default());
    let publisher = RecordingPublisher::default();
    let line_and_spell = || (saving_line_pulled(&runtime), saving_spell_pulled(&runtime));
    assert_eq!(line_and_spell(), (saving_views::SavingLine::Hidden, 0));

    store.fill();
    count(&runtime, 70);
    assert!(runtime.flush_persistence_now().is_ok());
    assert_eq!(line_and_spell(), (saving_views::SavingLine::StorageFull, 1));

    store.fail_writes(FailureKind::Passing);
    count(&runtime, 71);
    assert!(runtime.flush_persistence_now().is_err());
    assert_eq!(line_and_spell(), (saving_views::SavingLine::Failing, 1));

    store.let_writes_land();
    assert!(runtime.flush_persistence_now().is_ok());
    assert_eq!(line_and_spell(), (saving_views::SavingLine::StorageFull, 1));

    assert_eq!(
        runtime.check_app_state_saving().standing,
        SaveStanding::Sound
    );
    assert_eq!(line_and_spell(), (saving_views::SavingLine::Hidden, 1));

    store.fail_writes(FailureKind::Passing);
    count(&runtime, 72);
    assert!(runtime.flush_persistence_now().is_err());
    block_on(runtime.process_event(TallyModelCommand::Count(73), &publisher)).expect("counted");
    assert_eq!(
        steps(&publisher),
        [
            vec!["TallyModel".to_string()],
            vec!["SaveStanding".to_string()]
        ]
    );
    assert_eq!(line_and_spell(), (saving_views::SavingLine::Failing, 2));
    runtime.pause_app_state_saving();
    assert_eq!(line_and_spell(), (saving_views::SavingLine::Paused, 2));
}
