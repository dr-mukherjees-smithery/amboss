//! Bytes to the shells, run on a fixture app generated like any app: one
//! model (`CountsModel`) with counts per key, two views – `counted` without
//! arguments, `count_of` pulled with a key –, the persistence contract, an
//! in-memory SQLite. What a shell emits, pulls and asks crosses as
//! FlatBuffers; what the runtime hands it is a `ShellBytes`, given back by
//! `amboss_bytes_free`. A pull hands a view's bytes with their digest, which
//! the shell holds and sends with its next pull.

pub mod counts_model;
pub mod counts_views;

pub mod domain {
    pub use super::counts_model;
}

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use amboss_capabilities::persistence::FailingPersistence;
use amboss_core::CoreFlat;
use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_core::flat::{FlatBuffer, TableOffset, UnionOffset, finish};
use amboss_generator::generate_core_api;
// `OpenFailure` comes with the generated API's re-exports.
use amboss_runtime::{
    LoadedRuntime, MigrationFailure, ModelUpdatePublisher, NoPublisher, OpenFailed, Pulled,
    Runtime, RuntimeConfig, ShellBytes, ViewDigest, amboss_bytes_free, block_on,
    failed_open_answer,
};
use serde::{Deserialize, Serialize};

#[generate_core_api(
    scan: ["tests/counts_model", "tests/counts_views"],
    effects: ["amboss_capabilities::persistence"],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum BytesApi {}

type BytesRuntime = Runtime<AppCore, AppCapabilitiesImpl<FailingPersistence>>;

/// The allocator of this test binary: the system's, noting the size freed
/// at the one address a test watches – so a test sees a buffer it was
/// handed given back, whatever the other tests allocate meanwhile.
struct Watching;

/// The address watched (0: none) and the bytes freed there.
static WATCHED: AtomicUsize = AtomicUsize::new(0);
static FREED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is the system allocator's, as asked; the watch only
// reads the address and the layout.
unsafe impl GlobalAlloc for Watching {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract, handed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // The address is watched once: a later allocation at it is another
        // buffer.
        if WATCHED
            .compare_exchange(ptr as usize, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            FREED.store(layout.size(), Ordering::SeqCst);
        }
        // SAFETY: the caller's contract, handed on.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Watching = Watching;

fn migrate(connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    connection
        .execute_batch(&declared_schema())
        .map_err(MigrationFailure::from)
}

fn runtime() -> BytesRuntime {
    let capabilities = AppCapabilitiesImpl::new(FailingPersistence::new());
    let (runtime, _start) = LoadedRuntime::new(RuntimeConfig::new(migrate), capabilities)
        .expect("the fixture migrates and loads")
        .activate();
    runtime
}

fn run(runtime: &BytesRuntime, command: CountsModelCommand) {
    block_on(runtime.process_event(command, &NoPublisher)).expect("the step runs");
}

fn counted_kind() -> u16 {
    ViewKind::Counted as u16
}

fn count_of_kind() -> u16 {
    ViewKind::CountOf as u16
}

/// The arguments of `count_of`: `ViewArgs_CountOf { key: ulong }`.
fn key_args(key: u64) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let start = fbb.start_table();
    fbb.push_slot::<u64>(4, key, 0);
    let root = fbb.end_table(start);
    finish(fbb, root)
}

/// A pull of the view `kind` with `args` by a shell holding `held`, its
/// error unwrapped.
fn pull(runtime: &BytesRuntime, kind: u16, args: &[u8], held: Option<ViewDigest>) -> Pulled {
    runtime
        .pull_view(kind, args, held)
        .unwrap_or_else(|error| panic!("the pull fails: {:?}", error.as_slice()))
}

/// A pull that hands the view: its bytes and their digest.
fn changed(pulled: Pulled) -> (ShellBytes, ViewDigest) {
    match pulled {
        Pulled::Changed { bytes, digest } => (bytes, digest),
        Pulled::Unchanged => panic!("the pull hands nothing"),
    }
}

fn is_unchanged(pulled: &Pulled) -> bool {
    matches!(pulled, Pulled::Unchanged)
}

/// `counted`'s bytes: `View_Counted { value: [ulong] }`.
fn keys_of(bytes: &ShellBytes) -> Vec<u64> {
    let buffer = FlatBuffer::new(bytes.as_slice());
    buffer
        .root()
        .and_then(|root| root.vector(4))
        .and_then(|keys| keys.map_or(Ok(Vec::new()), |keys| keys.scalars::<u64>()))
        .expect("a View_Counted")
}

/// `count_of`'s bytes: `View_CountOf { value: uint }`.
fn count_in(bytes: &ShellBytes) -> u32 {
    let buffer = FlatBuffer::new(bytes.as_slice());
    buffer
        .root()
        .and_then(|root| root.scalar::<u32>(4, 0))
        .expect("a View_CountOf")
}

/// A table whose only field, at slots 0 and 1, is the union `value`.
fn holding_union(fbb: &mut FlatBufferBuilder<'_>, value: UnionOffset) -> TableOffset {
    let start = fbb.start_table();
    fbb.push_slot::<u8>(4, value.tag, 0);
    fbb.push_slot_always(6, value.value);
    fbb.end_table(start)
}

/// An `EventMessage` (a `QueryMessage`) of the one model (tag 1) around
/// the call `call_tag`, whose table holds `key` at slot 0 – none: a call
/// without parameters.
fn message(call_tag: u8, key: Option<u64>) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let start = fbb.start_table();
    if let Some(key) = key {
        fbb.push_slot::<u64>(4, key, 0);
    }
    let call = fbb.end_table(start);
    let model = holding_union(&mut fbb, UnionOffset::new(call_tag, call));
    let root = holding_union(&mut fbb, UnionOffset::new(1, model));
    finish(fbb, root)
}

/// The tags of `union CountsModelCommand { …_Count, …_Note, …_Refuse,
/// …_Tally }`: the schema's variants by name, from 1.
const COUNT: u8 = 1;
const REFUSE: u8 = 3;
const TALLY: u8 = 4;

/// The tag of `union CountsModelQuery { Total }`.
const TOTAL: u8 = 1;

// Scenario: a key is counted; the first pull of `counted` hands its bytes
// and their digest; a pull of the unchanged view with that digest held
// hands nothing – the shell keeps what it holds.
#[test]
fn a_pull_of_unchanged_content_with_its_digest_held_is_unchanged() {
    let runtime = runtime();
    run(&runtime, CountsModelCommand::Count(1));

    let (first, digest) = changed(pull(&runtime, counted_kind(), &[], None));
    assert_eq!(keys_of(&first), [1]);
    assert!(is_unchanged(&pull(
        &runtime,
        counted_kind(),
        &[],
        Some(digest)
    )));
    assert!(is_unchanged(&pull(
        &runtime,
        counted_kind(),
        &[],
        Some(digest)
    )));
}

// Scenario: a viewer pulled `counted` and holds its digest; a new viewer
// holds none – its pull hands the view, the same bytes and digest, however
// often a viewer pulled before: the runtime remembers no pull.
#[test]
fn a_pull_without_a_held_digest_hands_the_view() {
    let runtime = runtime();
    run(&runtime, CountsModelCommand::Count(1));
    let (first, digest) = changed(pull(&runtime, counted_kind(), &[], None));
    assert!(is_unchanged(&pull(
        &runtime,
        counted_kind(),
        &[],
        Some(digest)
    )));

    let (again, again_digest) = changed(pull(&runtime, counted_kind(), &[], None));
    assert_eq!(again.as_slice(), first.as_slice());
    assert_eq!(again_digest, digest);
}

// Scenario: after a pull, another key is counted – the next pull with the
// held digest hands the changed view and a new digest. The same key
// counted again changes the counts but not the keys: the pull with the new
// digest hands nothing, as does one after a change of what no view reads.
#[test]
fn a_change_hands_the_bytes_with_a_new_digest() {
    let runtime = runtime();
    run(&runtime, CountsModelCommand::Count(1));
    let (_, first) = changed(pull(&runtime, counted_kind(), &[], None));

    run(&runtime, CountsModelCommand::Count(2));
    let (bytes, second) = changed(pull(&runtime, counted_kind(), &[], Some(first)));
    assert_eq!(keys_of(&bytes), [1, 2]);
    assert_ne!(second, first);

    run(&runtime, CountsModelCommand::Count(2));
    assert!(is_unchanged(&pull(
        &runtime,
        counted_kind(),
        &[],
        Some(second)
    )));
    run(&runtime, CountsModelCommand::Note);
    assert!(is_unchanged(&pull(
        &runtime,
        counted_kind(),
        &[],
        Some(second)
    )));
}

// Scenario: two viewers of `counted`, one holding the digest of the view
// before a change, the other the one after it: each is answered by its own
// digest – the stale one is handed the view, the current one nothing –, in
// either order and again: neither viewer's pull changes the other's answer.
#[test]
fn two_viewers_holding_different_digests_do_not_affect_each_other() {
    let runtime = runtime();
    run(&runtime, CountsModelCommand::Count(1));
    let (_, before) = changed(pull(&runtime, counted_kind(), &[], None));
    run(&runtime, CountsModelCommand::Count(2));
    let (_, after) = changed(pull(&runtime, counted_kind(), &[], Some(before)));

    for _ in 0..2 {
        assert!(is_unchanged(&pull(
            &runtime,
            counted_kind(),
            &[],
            Some(after)
        )));
        let (bytes, digest) = changed(pull(&runtime, counted_kind(), &[], Some(before)));
        assert_eq!(keys_of(&bytes), [1, 2]);
        assert_eq!(digest, after);
    }
}

// Scenario: `count_of` pulled for two keys, both never counted – the same
// bytes and so the same digest. Key 1 counted, the pull of key 1 with the
// old digest hands its new count, the pull of key 2 with it hands nothing:
// each pull is of its own arguments, nothing of one is kept for another.
#[test]
fn a_views_arguments_keep_their_pulls_apart() {
    let runtime = runtime();
    let (one, digest) = changed(pull(&runtime, count_of_kind(), &key_args(1), None));
    let (two, digest_two) = changed(pull(&runtime, count_of_kind(), &key_args(2), None));
    assert_eq!(one.as_slice(), two.as_slice());
    assert_eq!(digest, digest_two);

    run(&runtime, CountsModelCommand::Count(1));
    let (one, _) = changed(pull(&runtime, count_of_kind(), &key_args(1), Some(digest)));
    assert_eq!(count_in(&one), 1);
    assert!(is_unchanged(&pull(
        &runtime,
        count_of_kind(),
        &key_args(2),
        Some(digest)
    )));
}

// Scenario: the shell gives back the bytes a pull handed it: the buffer is
// freed, all of it – the size the runtime allocated –, exactly once.
#[test]
fn amboss_bytes_free_gives_back_what_pull_view_handed() {
    let runtime = runtime();
    run(&runtime, CountsModelCommand::Count(7));
    let (bytes, _) = changed(pull(&runtime, counted_kind(), &[], None));
    let handed = bytes.capacity();
    assert!(handed >= bytes.as_slice().len() && handed > 0);
    FREED.store(0, Ordering::SeqCst);
    WATCHED.store(bytes.as_slice().as_ptr() as usize, Ordering::SeqCst);

    amboss_bytes_free(bytes);

    assert_eq!(WATCHED.load(Ordering::SeqCst), 0, "the buffer was freed");
    assert_eq!(FREED.load(Ordering::SeqCst), handed);
}

// Scenario: a shell emits bytes that are no `EventMessage` – three bytes,
// a message cut short –: each is refused with the reader's error, whose
// bytes are its `ErrorMessage`, its display text beside it; nothing is
// received.
#[test]
fn receiving_a_malformed_buffer_returns_the_error() {
    let runtime = runtime();
    let good = message(COUNT, Some(4));
    for bad in [
        &[1, 2, 3][..],
        good.get(..good.len() - 4).expect("a prefix"),
    ] {
        let Err(error) = runtime.receive_event(bad) else {
            panic!("the bytes are no event, yet received");
        };
        assert!(
            matches!(error, ProcessingError::Malformed { .. }),
            "{error:?}"
        );
        let refused = runtime.error_bytes(&error);
        assert_eq!(refused.as_slice(), error.to_flat());
        let text = error_text(refused.as_slice());
        assert_eq!(text, Some(error.to_string()));
        assert!(
            text.is_some_and(|text| text.starts_with("A shell's bytes are no message")),
            "{error}"
        );
    }
    let (keys, _) = changed(pull(&runtime, counted_kind(), &[], None));
    assert!(keys_of(&keys).is_empty());
}

// Scenario: a shell emits `count(4)` as bytes: it is received as the typed
// `receive` receives it, and its command's change counts the key. A
// received `refuse` runs its change, which fails: its error's bytes are what
// the shell is handed.
#[test]
fn receiving_a_good_one_calls_the_command() {
    let runtime = runtime();
    let received = runtime
        .receive_event(&message(COUNT, Some(4)))
        .unwrap_or_else(|error| panic!("refused: {error:?}"));
    block_on(runtime.call_command(received, &NoPublisher)).expect("the change runs");
    let (keys, _) = changed(pull(&runtime, counted_kind(), &[], None));
    assert_eq!(keys_of(&keys), [4]);

    let received = runtime
        .receive_event(&message(REFUSE, Some(5)))
        .unwrap_or_else(|error| panic!("refused: {error:?}"));
    let Err(error) = block_on(runtime.call_command(received, &NoPublisher)) else {
        panic!("the refusing change ran");
    };
    assert_eq!(runtime.error_bytes(&error).as_slice(), error.to_flat());
    assert_eq!(
        error_text(runtime.error_bytes(&error).as_slice()),
        Some(error.to_string())
    );
}

// Scenario: a shell emits `tally(120)`, a key above the most its type's
// validating function takes: the reader refuses the argument, and the
// error the bridge is handed holds the function's own error – read back by
// its type, so the app words it as it words its commands' refusals –,
// named by the parameter, its text the reason. Nothing is received; the same
// key below the most is counted.
#[test]
fn receiving_a_refused_argument_returns_the_validating_function_s_error() {
    let runtime = runtime();
    let Err(error) = runtime.receive_event(&message(TALLY, Some(120))) else {
        panic!("a key above the most is received");
    };
    let ProcessingError::RefusedArgument {
        field,
        reason,
        refusal,
    } = &error
    else {
        panic!("not a refused argument: {error:?}");
    };
    assert_eq!(field, "CountsModel::tally.key (SmallKey)");
    assert_eq!(reason, "a key is at most 99");
    assert_eq!(
        refusal.error::<counts_model::KeyTooLarge>(),
        Some(&counts_model::KeyTooLarge { most: 99 })
    );
    assert_eq!(
        error_text(runtime.error_bytes(&error).as_slice()),
        Some(error.to_string())
    );
    let (keys, _) = changed(pull(&runtime, counted_kind(), &[], None));
    assert!(keys_of(&keys).is_empty());

    let received = runtime
        .receive_event(&message(TALLY, Some(12)))
        .unwrap_or_else(|error| panic!("refused: {error:?}"));
    block_on(runtime.call_command(received, &NoPublisher)).expect("the change runs");
    let (keys, _) = changed(pull(&runtime, counted_kind(), &[], None));
    assert_eq!(keys_of(&keys), [12]);
}

/// The display text of an `ErrorMessage`: its `message`, after the
/// union's two slots.
fn error_text(bytes: &[u8]) -> Option<String> {
    FlatBuffer::new(bytes)
        .root()
        .and_then(|message| message.string(8))
        .ok()
        .flatten()
        .map(str::to_string)
}

// Scenario: a shell asks `total` as bytes twice: both times its result's
// bytes (`CountsModelQueryOutcome_Total { value }`) – a query keeps no
// digest. A query message that is none is refused with the error's bytes.
#[test]
fn query_bytes_answers_every_time() {
    let runtime = runtime();
    run(&runtime, CountsModelCommand::Count(1));
    run(&runtime, CountsModelCommand::Count(1));
    let total = |bytes: ShellBytes| {
        FlatBuffer::new(bytes.as_slice())
            .root()
            .and_then(|root| root.scalar::<u32>(4, 0))
            .expect("a total")
    };
    for _ in 0..2 {
        let answer = runtime
            .query_bytes(&message(TOTAL, None))
            .unwrap_or_else(|error| panic!("refused: {:?}", error.as_slice()));
        assert_eq!(total(answer), 2);
    }
    let refused = runtime.query_bytes(&[9]).expect_err("no query");
    let error = Queries::from_flat(&[9]).expect_err("the reader refuses it");
    assert_eq!(refused.as_slice(), error.to_flat());
}

// Scenario: a pull of a kind no view has, or of `counted` with arguments it
// does not take, is refused with the error's bytes.
#[test]
fn a_pull_of_no_view_is_refused() {
    let runtime = runtime();
    let unknown = u16::try_from(ViewKind::ALL.len()).expect("a few views");
    for (kind, args) in [(unknown, Vec::new()), (counted_kind(), key_args(1))] {
        let refused = runtime
            .pull_view(kind, &args, None)
            .expect_err("no such pull");
        let error = ViewsQuery::from_flat(kind, &args).expect_err("the reader refuses it");
        assert_eq!(refused.as_slice(), error.to_flat());
    }
}

/// `OpenViews { views: [OpenView { kind: ushort, args: [ubyte] }] }`, as a
/// typed layer's `ShellOpen.views` writes it.
fn open_views(views: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let tables: Vec<_> = views
        .iter()
        .map(|(kind, args)| {
            let args = fbb.create_vector(args);
            let start = fbb.start_table();
            fbb.push_slot::<u16>(4, *kind, 0);
            fbb.push_slot_always(6, args);
            fbb.end_table(start)
        })
        .collect();
    let views = fbb.create_vector(&tables);
    let start = fbb.start_table();
    fbb.push_slot_always(4, views);
    let root = fbb.end_table(start);
    finish(fbb, root)
}

/// One view of an open's answer: its kind, its arguments' digest, its
/// bytes and their digest.
type Opened = (u16, Option<Vec<u8>>, Vec<u8>, Vec<u8>);

/// The tags of `union OpenOutcome { Opened, Failed }`.
const OPENED: u8 = 1;
const FAILED: u8 = 2;

/// An `OpenAnswer` of an app without constants – `outcome` its only
/// field –: the views of an open, or why it failed (`OpenFailure`'s value)
/// and the text of the error it failed with.
fn answer_in(bytes: &[u8]) -> Result<Vec<Opened>, (u8, String)> {
    let buffer = FlatBuffer::new(bytes);
    let outcome = buffer
        .root()
        .and_then(|root| root.union(4, 6))
        .expect("an OpenAnswer")
        .expect("an outcome");
    match outcome.tag {
        OPENED => Ok(outcome
            .table
            .vector(4)
            .and_then(|views| views.map_or(Ok(Vec::new()), |views| views.tables()))
            .expect("the views")
            .into_iter()
            .map(|view| {
                let bytes = |at| view.bytes(at).expect("bytes").map(<[u8]>::to_vec);
                (
                    view.scalar::<u16>(4, 0).expect("a kind"),
                    bytes(6),
                    bytes(8).expect("the view's bytes"),
                    bytes(10).expect("their digest"),
                )
            })
            .collect()),
        FAILED => Err((
            outcome.table.scalar::<u8>(10, 0).expect("a reason"),
            outcome
                .table
                .string(8)
                .expect("a message")
                .expect("the error's text")
                .to_string(),
        )),
        tag => panic!("no outcome is tagged {tag}"),
    }
}

// Scenario: two keys are counted; a shell opens naming `counted` and
// `count_of` with a key: the answer holds both, in the order named, each
// with the bytes and the digest a first pull hands – a pull holding that
// digest is unchanged –, the arguments' digest only for the view that has
// arguments. An open naming no views – no bytes, or none in them – is
// answered with none.
#[test]
fn the_open_answer_holds_the_views_named_as_a_first_pull_hands_them() {
    let runtime = runtime();
    run(&runtime, CountsModelCommand::Count(1));
    run(&runtime, CountsModelCommand::Count(2));
    let named = open_views(&[(counted_kind(), Vec::new()), (count_of_kind(), key_args(2))]);
    let answer = runtime
        .open_answer(&named)
        .unwrap_or_else(|failed| panic!("the open failed: {:?}", answer_in(&failed)));
    let opened = answer_in(&answer).expect("the views");
    assert_eq!(opened.len(), 2);

    let (counted, counted_digest) = changed(pull(&runtime, counted_kind(), &[], None));
    assert_eq!(opened[0].0, counted_kind());
    assert_eq!(opened[0].1, None, "a view without arguments");
    assert_eq!(opened[0].2, counted.as_slice());
    assert_eq!(opened[0].3, counted_digest);
    let held: ViewDigest = opened[0].3.as_slice().try_into().expect("16 bytes");
    assert!(is_unchanged(&pull(
        &runtime,
        counted_kind(),
        &[],
        Some(held)
    )));

    let (count, count_digest) = changed(pull(&runtime, count_of_kind(), &key_args(2), None));
    assert_eq!(count_in(&count), 1);
    assert_eq!(opened[1].0, count_of_kind());
    assert_eq!(opened[1].1.as_ref().map(Vec::len), Some(16));
    assert_eq!(opened[1].2, count.as_slice());
    assert_eq!(opened[1].3, count_digest);

    for none in [Vec::new(), open_views(&[])] {
        let answer = runtime.open_answer(&none).expect("an open of no views");
        assert_eq!(answer_in(&answer), Ok(Vec::new()));
    }
}

// Scenario: a shell names a view the runtime cannot pull – a kind no view
// has, `counted` with arguments it does not take – or bytes that are no
// `OpenViews`: the open fails as the shell's mistake, its answer the
// reason and the error's text, as the answer of a failed open is written
// for that error.
#[test]
fn a_view_the_open_cannot_pull_fails_the_open() {
    let runtime = runtime();
    let unknown = u16::try_from(ViewKind::ALL.len()).expect("a few views");
    for (kind, args) in [(unknown, Vec::new()), (counted_kind(), key_args(1))] {
        let failed = runtime
            .open_answer(&open_views(&[
                (counted_kind(), Vec::new()),
                (kind, args.clone()),
            ]))
            .expect_err("no such view");
        let error = ViewsQuery::from_flat(kind, &args).expect_err("the reader refuses it");
        assert_eq!(
            answer_in(&failed),
            Err((OpenFailure::ShellMistake as u8, error.to_string()))
        );
        assert_eq!(
            failed,
            failed_open_answer::<AppCore>(OpenFailed::shell_mistake(error))
        );
    }
    let failed = runtime.open_answer(&[1, 2, 3]).expect_err("no OpenViews");
    let (reason, text) = answer_in(&failed).expect_err("the reason and the error's text");
    assert_eq!(reason, OpenFailure::ShellMistake as u8);
    assert!(
        text.starts_with("A shell's bytes are no message of the schema"),
        "{text}"
    );
}

// Scenario: the storage is full as the app opens – a phone out of space –:
// the state does not load, and the failed open's answer says the storage
// is full, beside the store's text; opening again may work once there is
// space.
#[test]
fn a_full_storage_fails_the_open_as_full() {
    let store = FailingPersistence::new();
    store.fill();
    let failed = LoadedRuntime::<AppCore, _>::new(
        RuntimeConfig::new(migrate),
        AppCapabilitiesImpl::new(store),
    )
    .err()
    .expect("the state does not load");
    assert_eq!(failed.reason, OpenFailure::StorageFull);
    assert!(failed.reason.may_open_again());
    let (reason, text) =
        answer_in(&failed_open_answer::<AppCore>(failed)).expect_err("a failed open");
    assert_eq!(reason, OpenFailure::StorageFull as u8);
    assert!(text.contains("database is full"), "{text}");
}

// Scenario: the app's migrations refuse the state – they do not apply to
// it –: the open fails as unreadable, with the migrations' own text, not
// the store's.
#[test]
fn migrations_that_do_not_apply_fail_the_open_as_unreadable() {
    fn refuse(_connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
        Err(MigrationFailure::not_applicable("V3 was never applied"))
    }
    let failed = LoadedRuntime::<AppCore, _>::new(
        RuntimeConfig::new(refuse),
        AppCapabilitiesImpl::new(FailingPersistence::new()),
    )
    .err()
    .expect("not migrated");
    assert_eq!(failed.reason, OpenFailure::Unreadable);
    assert!(failed.error.to_string().contains("V3 was never applied"));
}

/// A shell's stale stream: the kinds each step made stale, as `u16`.
#[derive(Default)]
struct StaleStream(Mutex<Vec<Vec<u16>>>);

impl ModelUpdatePublisher<AppCore> for StaleStream {
    fn publish(
        &self,
        updated_models_flag: &[UpdatedModelsFlag],
    ) -> impl std::future::Future<Output = Result<(), ProcessingError>> + Send {
        self.0
            .lock()
            .expect("stream lock")
            .push(AppCore::stale_views(updated_models_flag));
        std::future::ready(Ok(()))
    }
}

// Scenario: a step counts a key – both views read the counts, so its stale
// notice sends both kinds, as the `u16` a pull names them by, in the kinds'
// order; a step changing what no view reads sends none.
#[test]
fn the_stale_stream_sends_view_kinds_as_u16() {
    let runtime = runtime();
    let stream = StaleStream::default();
    block_on(runtime.process_event(CountsModelCommand::Count(3), &stream)).expect("counted");
    block_on(runtime.process_event(CountsModelCommand::Note, &stream)).expect("noted");

    let sent = stream.0.lock().expect("stream lock").clone();
    let mut both = vec![counted_kind(), count_of_kind()];
    both.sort_unstable();
    assert_eq!(sent, [both, Vec::new()]);
}
