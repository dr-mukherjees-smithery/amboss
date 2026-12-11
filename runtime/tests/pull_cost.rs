//! What a pull of a big view costs, and how long it holds the read locks
//! of what it borrows – a measurement that prints its numbers, no check:
//! ignored, run with
//! `cargo test --release -p amboss_runtime --test pull_cost -- --ignored --nocapture`.
//! The fixture app: one model held in memory (`ShelfModel`, 50,000 items),
//! one view (`shelf`, a table per item), the persistence contract, an
//! in-memory SQLite.

pub mod shelf_model;
pub mod shelf_views;

pub mod domain {
    pub use super::shelf_model;
}

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use amboss_capabilities::persistence::FailingPersistence;
use amboss_generator::generate_core_api;
use amboss_runtime::{
    LoadedRuntime, MigrationFailure, NoPublisher, Pulled, Runtime, RuntimeConfig, ViewDigest,
    block_on,
};
use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::{Xxh3, xxh3_128};

#[generate_core_api(
    scan: ["tests/shelf_model", "tests/shelf_views"],
    effects: ["amboss_capabilities::persistence"],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum PullCostApi {}

type ShelfRuntime = Runtime<AppCore, AppCapabilitiesImpl<FailingPersistence>>;

/// The items on the shelf: a table each in the view's bytes.
const ITEMS: u64 = 50_000;
/// How often each part is timed; its median is printed.
const ROUNDS: usize = 40;
/// How many changes are timed, with and without pulls beside them.
const CHANGES: u64 = 300;

fn migrate(connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    connection
        .execute_batch(&declared_schema())
        .map_err(MigrationFailure::from)
}

fn runtime() -> ShelfRuntime {
    let capabilities = AppCapabilitiesImpl::new(FailingPersistence::new());
    let (runtime, _start) = LoadedRuntime::new(RuntimeConfig::new(migrate), capabilities)
        .expect("the fixture migrates and loads")
        .activate();
    runtime
}

fn run(runtime: &ShelfRuntime, command: ShelfModelCommand) {
    block_on(runtime.process_event(command, &NoPublisher)).expect("the step runs");
}

fn shelf_kind() -> u16 {
    ViewKind::Shelf as u16
}

/// The median time of `ROUNDS` runs of `work`.
fn median_of(mut work: impl FnMut()) -> Duration {
    let mut samples: Vec<Duration> = (0..ROUNDS)
        .map(|_| {
            let started = Instant::now();
            work();
            started.elapsed()
        })
        .collect();
    samples.sort_unstable();
    samples[ROUNDS / 2]
}

/// XXH3-128 of what is written into it: a digest of the view's value
/// instead of its bytes, streamed – the alternative the measurement prices.
struct Digesting(Xxh3);

impl std::io::Write for Digesting {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// How long the changes took: the median, the 99th percentile, the
/// longest.
struct Latency {
    median: Duration,
    p99: Duration,
    longest: Duration,
}

impl Latency {
    fn of(mut samples: Vec<Duration>) -> Self {
        samples.sort_unstable();
        let at = |share: usize| samples[(samples.len() - 1) * share / 100];
        Self {
            median: at(50),
            p99: at(99),
            longest: at(100),
        }
    }
}

impl std::fmt::Display for Latency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "median {:?}, p99 {:?}, longest {:?}",
            self.median, self.p99, self.longest
        )
    }
}

/// `CHANGES` changes of the shelf one after the other, each timed from
/// its firing to its end – with `pulling` a shell beside them pulling the
/// shelf without a pause, holding `pulling`'s digest; the pulls made.
fn changes_timed(runtime: &ShelfRuntime, pulling: Option<Option<ViewDigest>>) -> (Latency, usize) {
    let stop = AtomicBool::new(false);
    let pulls = AtomicUsize::new(0);
    let (stop, pulls) = (&stop, &pulls);
    let samples = std::thread::scope(|scope| {
        if let Some(held) = pulling {
            scope.spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    drop(runtime.pull_view(shelf_kind(), &[], held));
                    pulls.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        let samples: Vec<Duration> = (0..CHANGES)
            .map(|id| {
                // Each change lands somewhere else in a pull.
                std::thread::sleep(Duration::from_micros(500 + 1_300 * (id % 7)));
                let started = Instant::now();
                run(runtime, ShelfModelCommand::Bump(id));
                started.elapsed()
            })
            .collect();
        stop.store(true, Ordering::Relaxed);
        samples
    });
    (Latency::of(samples), pulls.load(Ordering::Relaxed))
}

// Measurement: a shelf of 50,000 items, pulled whole. Each part of a
// pull timed alone – the view computed under the read lock (the typed
// query), its outcome written as FlatBuffers, the bytes hashed, and the
// value's digest instead (bincode streamed into XXH3-128) –, then a pull
// handing the bytes, one answering "unchanged", and the time a change
// of the shelf takes alone and while a shell pulls the view without a
// pause: its longest wait is how long a pull holds the read lock.
#[test]
#[ignore = "a measurement: run with --release -- --ignored --nocapture"]
fn what_a_pull_of_a_big_view_costs() {
    let runtime = runtime();
    run(&runtime, ShelfModelCommand::Fill(ITEMS));

    let compute = median_of(|| {
        drop(runtime.process_query(ViewsQuery::Shelf).expect("the view"));
    });
    let items = runtime
        .process_query(ViewsQuery::Shelf)
        .expect("the view")
        .expect_views_shelf()
        .expect("the shelf");
    let outcome = ViewsQueryOutcome::Shelf(items);
    let encode = median_of(|| drop(outcome.to_flat()));
    let bytes = outcome.to_flat();
    let hash = median_of(|| {
        std::hint::black_box(xxh3_128(std::hint::black_box(&bytes)));
    });
    let value_digest = median_of(|| {
        let mut digesting = Digesting(Xxh3::new());
        bincode::serde::encode_into_std_write(
            &outcome,
            &mut digesting,
            bincode::config::standard(),
        )
        .expect("the outcome is serialised");
        std::hint::black_box(digesting.0.digest128());
    });

    let digest = match runtime.pull_view(shelf_kind(), &[], None) {
        Ok(Pulled::Changed { digest, .. }) => digest,
        other => panic!("the first pull hands the view: {other:?}"),
    };
    let pull_changed = median_of(|| drop(runtime.pull_view(shelf_kind(), &[], None)));
    let pull_unchanged = median_of(|| drop(runtime.pull_view(shelf_kind(), &[], Some(digest))));

    let (alone, _) = changes_timed(&runtime, None);
    let (beside_unchanged, unchanged_pulls) = changes_timed(&runtime, Some(Some(digest)));
    let (beside_changed, changed_pulls) = changes_timed(&runtime, Some(None));

    println!(
        "shelf of {ITEMS} items: {} bytes, {} tables",
        bytes.len(),
        ITEMS + 1
    );
    println!("  view computed (typed query, under the read lock): {compute:?}");
    println!("  written as FlatBuffers:                           {encode:?}");
    println!("  hashed (XXH3-128):                                {hash:?}");
    println!("  the value's digest instead (bincode into XXH3):   {value_digest:?}");
    println!("  pull_view handing the bytes:                      {pull_changed:?}");
    println!("  pull_view answering unchanged:                    {pull_unchanged:?}");
    println!("  a change alone:                                   {alone}");
    println!("  a change beside unchanged pulls ({unchanged_pulls} pulls): {beside_unchanged}");
    println!("  a change beside handing pulls ({changed_pulls} pulls):   {beside_changed}");
}
