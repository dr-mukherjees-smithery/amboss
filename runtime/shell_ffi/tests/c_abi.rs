//! The C ABI, driven as a shell drives it – through the exported
//! `amboss_shell_*` functions and their callbacks only – on a fixture app
//! generated like any app (the runtime's byte fixture: counts per key, a
//! view without arguments, one pulled with a key and one holding a worded
//! value – written with the phrasing the bridge hands –, opened with a message
//! of its own, its constants the flat fixture's – a model-free sub-crate's,
//! `shelf_geometry::constants`). Its
//! `BytesRuntime` is what an app's bridge writes over its shell runtime:
//! the open answers with the views the shell names, an emitted event's
//! change runs on a thread of its own and answers through a waker.

pub mod counts_model;
pub mod counts_open;
pub mod counts_views;
pub mod photo_effects;
pub mod photo_views;

pub mod domain {
    pub use super::counts_model;
}

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::c_void;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
// `Arc` comes with the generated API's imports, `OpenFailure` with its
// re-exports.
use std::sync::{Mutex, mpsc};
use std::task::{Poll, Waker};
use std::time::Duration;

use amboss_capabilities::persistence::SqlitePersistence;
use amboss_core::CoreFlat;
use amboss_core::flat::flatbuffers::FlatBufferBuilder;
use amboss_core::flat::{FlatBuffer, TableOffset, UnionOffset, finish};
use amboss_generator::generate_core_api;
use amboss_runtime::{
    LoadedRuntime, Migrate, MigrationFailure, ModelUpdatePublisher, OpenFailed, Pulled, Runtime,
    RuntimeConfig, ShellBytes, ViewDigest, block_on, failed_open_answer, panicked, run_refinery,
    store_failed,
};
use amboss_shell_ffi::c_abi::{
    AmbossShell, HandedBytes, amboss_shell_delete_at_next_open, amboss_shell_set_aside,
};
use amboss_shell_ffi::{
    BytesRuntime, EmitRefusal, RuntimeListener, ShellOpening, amboss_shell_bytes_free, status,
};
use serde::{Deserialize, Serialize};

#[generate_core_api(
    scan: [
        "tests/counts_model",
        "tests/counts_open",
        "tests/counts_views",
        "tests/photo_views",
        "../../generator/flat_fixture/shelf_geometry/src/constants.rs",
    ],
    effects: ["amboss_capabilities::persistence", "tests/photo_effects/mod.rs"],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum ShellApi {}

type FixtureCapabilities = AppCapabilitiesImpl<SqlitePersistence, Photos>;
type FixtureCore = Runtime<AppCore, FixtureCapabilities>;

// ---------------------------------------------------------------------------
// The allocator: the system's, noting when the one address a test watches
// is freed – so a test sees the bytes it was handed given back.

struct Watching;

static WATCHED: AtomicUsize = AtomicUsize::new(0);
static WATCH: Mutex<()> = Mutex::new(());
/// The allocations of a megabyte or more, and their bytes: what a large
/// pull costs (read by the measurement, which runs alone).
static LARGE: AtomicUsize = AtomicUsize::new(0);
static LARGE_BYTES: AtomicUsize = AtomicUsize::new(0);
const A_MEGABYTE: usize = 1 << 20;

// SAFETY: every call is the system allocator's, as asked; the watch only
// reads the address, the count only the size.
unsafe impl GlobalAlloc for Watching {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() >= A_MEGABYTE {
            LARGE.fetch_add(1, Ordering::SeqCst);
            LARGE_BYTES.fetch_add(layout.size(), Ordering::SeqCst);
        }
        // SAFETY: the caller's contract, handed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if layout.size() >= A_MEGABYTE {
            LARGE.fetch_add(1, Ordering::SeqCst);
            LARGE_BYTES.fetch_add(layout.size(), Ordering::SeqCst);
        }
        // SAFETY: the caller's contract, handed on.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size >= A_MEGABYTE {
            LARGE.fetch_add(1, Ordering::SeqCst);
            LARGE_BYTES.fetch_add(new_size, Ordering::SeqCst);
        }
        freed(ptr, layout.size());
        // SAFETY: the caller's contract, handed on.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // Watched once: a later allocation at the address is another one.
        freed(ptr, layout.size());
        // SAFETY: the caller's contract, handed on.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// The buffer of `size` bytes at `ptr` given back: the watch ends when the
/// address watched lies in it – bytes handed from within a buffer (a
/// pulled view's, at its builder's head) are freed with their buffer.
fn freed(ptr: *mut u8, size: usize) {
    let start = ptr as usize;
    let _ = WATCHED.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |watched| {
        (watched != 0 && (start..start + size.max(1)).contains(&watched)).then_some(0)
    });
}

#[global_allocator]
static ALLOCATOR: Watching = Watching;

// ---------------------------------------------------------------------------
// The fixture's bridge: what an app writes over its shell runtime.

/// The fixture app's runtime as the transport reaches it.
pub struct FixtureRuntime {
    core: Arc<FixtureCore>,
    listener: Arc<Mutex<Option<Arc<dyn RuntimeListener>>>>,
}

/// Every step's stale views to the listener, as their kinds.
#[derive(Clone)]
struct Publisher(Arc<Mutex<Option<Arc<dyn RuntimeListener>>>>);

impl ModelUpdatePublisher<AppCore> for Publisher {
    fn publish(
        &self,
        flags: &[UpdatedModelsFlag],
    ) -> impl Future<Output = Result<(), ProcessingError>> + Send {
        let kinds = AppCore::stale_views(flags);
        let listener = self.0.lock().expect("listener").clone();
        if let Some(listener) = listener
            && !kinds.is_empty()
        {
            listener.views_stale(&kinds);
        }
        std::future::ready(Ok(()))
    }
}

/// An emitted event's answer, set by the thread that made it, and the waker
/// of the future that waits for it.
#[derive(Clone, Default)]
struct Answer(Arc<Mutex<AnswerState>>);

type AnswerState = (Option<Result<(), EmitRefusal>>, Option<Waker>);

impl Answer {
    fn answer(&self, answer: Result<(), EmitRefusal>) {
        let waker = {
            let mut state = self.0.lock().expect("answer");
            state.0 = Some(answer);
            state.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    async fn answered(self) -> Result<(), EmitRefusal> {
        std::future::poll_fn(|context| {
            let mut state = self.0.lock().expect("answer");
            match state.0.take() {
                Some(answer) => Poll::Ready(answer),
                None => {
                    state.1 = Some(context.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await
    }
}

/// A refused count is a refusal the user can answer: its bytes stand for
/// the phrase.
fn refusal_of(error: &ProcessingError) -> EmitRefusal {
    match error {
        ProcessingError::CountsModelProcessingError(CountsModelProcessingError::Refused(_)) => {
            EmitRefusal::Refused(error.to_flat())
        }
        _ => EmitRefusal::Failed(error.to_flat()),
    }
}

/// The fixture's migrations as refinery's runner runs them, as an app's
/// embedded ones: one, its declared schema.
fn migrations() -> refinery_core::Runner {
    let schema = refinery_core::Migration::unapplied("V1__counts", &declared_schema())
        .expect("a migration's name");
    refinery_core::Runner::new(&[schema])
}

fn migrate(connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    run_refinery(&migrations(), connection)
}

/// The state at the path `refused`: a migration that fails.
fn refuse_to_migrate(_connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    Err(MigrationFailure::not_applicable(
        "the fixture refuses to migrate `refused`",
    ))
}

/// The state at the path `full`: the storage full before the migrations
/// write – SQLite may grow the database by no page past its first.
fn migrate_on_a_full_storage(
    connection: &mut rusqlite::Connection,
) -> Result<(), MigrationFailure> {
    let pages: i64 = connection.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let most = pages.max(1);
    connection.query_row(&format!("PRAGMA max_page_count = {most}"), [], |row| {
        row.get::<_, i64>(0)
    })?;
    migrate(connection)
}

/// The fixture's store at `db_path`, loaded: `memory` and `refused` and
/// `full` in memory, `refused` refusing its migration, `full` on a full
/// storage; `panic` panics; any other path a SQLite file there – as an
/// app's bridge opens its store, its failure read by
/// `amboss_runtime::store_failed`.
fn loaded(
    db_path: &str,
) -> Result<LoadedRuntime<AppCore, FixtureCapabilities>, OpenFailed<ProcessingError>> {
    let (path, migrate): (&str, Migrate) = match db_path {
        "memory" => (":memory:", migrate),
        "refused" => (":memory:", refuse_to_migrate),
        "full" => (":memory:", migrate_on_a_full_storage),
        "panic" => panic!("the fixture's open panicked"),
        path => (path, migrate),
    };
    let store = SqlitePersistence::new(path).map_err(|error| store_failed(&error))?;
    LoadedRuntime::new(
        RuntimeConfig::new(migrate),
        AppCapabilitiesImpl::new(store, Photos, FixturePhrasing),
    )
}

/// The fixture's photos: a photo of `size` bytes, each its position's low
/// byte – made as a platform's read hands them, a fresh buffer each read.
#[derive(Debug)]
struct Photos;

impl photo_effects::PhotoEffects for Photos {
    fn photo(&mut self, size: u32) -> Result<Vec<u8>, photo_effects::PhotoError> {
        if size == HELD {
            wait_while_held();
        }
        let size = usize::try_from(size).map_err(|_| photo_effects::PhotoError::NoPhoto)?;
        Ok((0..size).map(|at| at as u8).collect())
    }
}

/// The fixture's phrasing, handed with the capabilities as an app's bridge
/// hands its catalog's: the notice's one phrase, tag 1, its table holding
/// the key as a phrase's number – `CorePhrase_Told { key: long }`.
#[derive(Debug)]
struct FixturePhrasing;

impl Phrasing for FixturePhrasing {
    fn count_notice(
        &self,
        notice: &counts_model::CountNotice,
        fbb: &mut FlatBufferBuilder<'_>,
    ) -> UnionOffset {
        let counts_model::CountNotice::Told { key } = notice;
        let start = fbb.start_table();
        fbb.push_slot::<i64>(4, i64::try_from(*key).unwrap_or(i64::MAX), 0);
        UnionOffset::new(1, fbb.end_table(start))
    }
}

impl BytesRuntime for FixtureRuntime {
    fn open(message: &[u8], views: &[u8]) -> ShellOpening<Self> {
        let loaded = open_from_flat(message)
            .map_err(OpenFailed::shell_mistake)
            .and_then(|opening| loaded(&opening.db_path));
        let (core, _start) = match loaded {
            Ok(loaded) => loaded.activate(),
            Err(error) => {
                return ShellOpening::Failed {
                    answer: failed_open_answer::<AppCore>(error),
                };
            }
        };
        match core.open_answer(views) {
            Ok(answer) => ShellOpening::Opened {
                runtime: Self {
                    core: Arc::new(core),
                    listener: Arc::default(),
                },
                answer,
            },
            Err(answer) => ShellOpening::Failed { answer },
        }
    }

    fn panicked_open(message: &str) -> Vec<u8> {
        failed_open_answer::<AppCore>(panicked(message))
    }

    fn listen(&self, listener: Arc<dyn RuntimeListener>) {
        *self.listener.lock().expect("listener") = Some(listener);
    }

    fn start(&self) {}

    fn resume(&self) {}

    fn background(&self) {
        // As an app's bridge on leaving the foreground: everything pending
        // written, so a state is whole on disk for its setting aside.
        if let Err(error) = self.core.flush_persistence_now() {
            log::error!("the fixture's flush: {error}");
        }
    }

    fn receive_event(
        &self,
        event_bytes: &[u8],
    ) -> impl Future<Output = Result<(), EmitRefusal>> + Send + 'static {
        let answer = Answer::default();
        match self.core.receive_event(event_bytes) {
            Err(error) => answer.answer(Err(refusal_of(&error))),
            Ok(received) => {
                let core = Arc::clone(&self.core);
                let publisher = Publisher(Arc::clone(&self.listener));
                let answering = answer.clone();
                std::thread::Builder::new()
                    .name("fixture-change".to_string())
                    .spawn(move || {
                        let changed = block_on(core.call_command(received, &publisher));
                        answering.answer(changed.map(|_| ()).map_err(|error| refusal_of(&error)));
                    })
                    .expect("the change's thread");
            }
        }
        answer.answered()
    }

    fn pull(&self, kind: u16, args: &[u8], held: Option<ViewDigest>) -> Result<Pulled, ShellBytes> {
        self.core.pull_view(kind, args, held)
    }

    fn query(&self, query: &[u8]) -> Result<ShellBytes, ShellBytes> {
        self.core.query_bytes(query)
    }
}

amboss_shell_ffi::export_shell!(FixtureRuntime);

// ---------------------------------------------------------------------------
// The shell's side: a context per call, its callback taking it back once.

/// What a callback was handed: the status, the bytes – still the shell's
/// until `free` –, the digest's halves, an open's handle, the thread it ran
/// on.
#[derive(Debug)]
struct Handed {
    status: i32,
    at: usize,
    len: usize,
    token: usize,
    digest: (u64, u64),
    shell: usize,
    thread: Option<String>,
}

impl Handed {
    fn of(
        status: i32,
        bytes: *const u8,
        len: usize,
        token: *mut c_void,
        digest: (u64, u64),
    ) -> Self {
        Self {
            status,
            at: bytes as usize,
            len,
            token: token as usize,
            digest,
            shell: 0,
            thread: std::thread::current().name().map(str::to_string),
        }
    }

    /// The bytes handed, while their token is not given back.
    fn bytes(&self) -> Vec<u8> {
        if self.len == 0 {
            return Vec::new();
        }
        // SAFETY: `len` bytes at `at`, the shell's until `free`.
        unsafe { std::slice::from_raw_parts(self.at as *const u8, self.len) }.to_vec()
    }

    fn text(&self) -> String {
        String::from_utf8(self.bytes()).expect("a reason is UTF-8")
    }

    /// Gives the bytes back.
    fn free(self) {
        // SAFETY: the token the transport handed, given back once.
        unsafe { amboss_shell_bytes_free(self.token as *mut c_void) };
    }
}

/// A context for one answer, and where it is heard.
fn context() -> (*mut c_void, mpsc::Receiver<Handed>) {
    let (told, heard) = mpsc::channel::<Handed>();
    (Box::into_raw(Box::new(told)).cast(), heard)
}

/// Takes back the context `context` made: once per answer.
///
/// # Safety
///
/// `context` is a context `context()` made, not taken back yet.
unsafe fn tell(context: *mut c_void, handed: Handed) {
    // SAFETY: the caller's contract.
    let told = unsafe { Box::from_raw(context.cast::<mpsc::Sender<Handed>>()) };
    let _ = told.send(handed);
}

unsafe extern "C" fn on_done(
    context: *mut c_void,
    status: i32,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
) {
    // SAFETY: the transport tells each answer once, with the call's context.
    unsafe { tell(context, Handed::of(status, bytes, len, token, (0, 0))) };
}

unsafe extern "C" fn on_pulled(
    context: *mut c_void,
    status: i32,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
    high: u64,
    low: u64,
) {
    // SAFETY: as in `on_done`.
    unsafe { tell(context, Handed::of(status, bytes, len, token, (high, low))) };
}

unsafe extern "C" fn on_opened(
    context: *mut c_void,
    status: i32,
    shell: *mut AmbossShell,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
) {
    let handed = Handed {
        shell: shell as usize,
        ..Handed::of(status, bytes, len, token, (0, 0))
    };
    // SAFETY: as in `on_done`.
    unsafe { tell(context, handed) };
}

fn heard(answers: &mpsc::Receiver<Handed>) -> Handed {
    answers
        .recv_timeout(Duration::from_secs(10))
        .expect("the callback ran")
}

/// A runtime the test holds, freed when the test ends.
struct Shell(*mut AmbossShell);

impl Drop for Shell {
    fn drop(&mut self) {
        // SAFETY: the handle `open` answered, given back once.
        unsafe { amboss_shell_free(self.0) };
    }
}

/// An open with `message` naming `views` (the bytes of an `OpenViews`).
fn open_with(message: &[u8], views: &[u8]) -> Handed {
    let (context, answers) = context();
    // SAFETY: `message` and `views` are read before the call returns;
    // `on_opened` takes the context on any thread.
    unsafe {
        amboss_shell_open(
            message.as_ptr(),
            message.len(),
            views.as_ptr(),
            views.len(),
            context,
            Some(on_opened),
        )
    };
    heard(&answers)
}

/// The fixture opened, naming no views; its answer given back.
fn open() -> Shell {
    let opened = open_with(&opening("memory", "counts"), &[]);
    assert_eq!(opened.status, status::ANSWERED);
    let shell = Shell(opened.shell as *mut AmbossShell);
    opened.free();
    shell
}

fn emit(shell: &Shell, event: &[u8]) -> mpsc::Receiver<Handed> {
    let (context, answers) = context();
    // SAFETY: a live handle; `event` read before the call returns.
    unsafe { amboss_shell_emit(shell.0, event.as_ptr(), event.len(), context, Some(on_done)) };
    answers
}

fn emitted(shell: &Shell, event: &[u8]) -> Handed {
    heard(&emit(shell, event))
}

fn pull(shell: &Shell, kind: u16, args: &[u8], held: Option<(u64, u64)>) -> Handed {
    let (context, answers) = context();
    let (high, low) = held.unwrap_or((0, 0));
    // SAFETY: a live handle; `args` copied before the call returns.
    unsafe {
        amboss_shell_pull(
            shell.0,
            kind,
            args.as_ptr(),
            args.len(),
            held.is_some(),
            high,
            low,
            context,
            Some(on_pulled),
        );
    }
    heard(&answers)
}

fn query(shell: &Shell, query: &[u8]) -> Handed {
    let (context, answers) = context();
    // SAFETY: a live handle; `query` copied before the call returns.
    unsafe { amboss_shell_query(shell.0, query.as_ptr(), query.len(), context, Some(on_done)) };
    heard(&answers)
}

// ---------------------------------------------------------------------------
// The fixture's messages, written as a shell's typed layer writes them.

/// `OpenMessage { open: Opening { db_path: string, name: Name { text:
/// string } } }`.
fn opening(db_path: &str, name: &str) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let text = fbb.create_string(name);
    let start = fbb.start_table();
    fbb.push_slot_always(4, text);
    let name = fbb.end_table(start);
    let db_path = fbb.create_string(db_path);
    let start = fbb.start_table();
    fbb.push_slot_always(4, db_path);
    fbb.push_slot_always(6, name);
    let open = fbb.end_table(start);
    let start = fbb.start_table();
    fbb.push_slot_always(4, open);
    let root = fbb.end_table(start);
    finish(fbb, root)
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
/// bytes and their digest's halves.
type ViewOpened = (u16, Option<Vec<u8>>, Vec<u8>, (u64, u64));

/// What an open's answer holds: the constants – the palette's colours,
/// the margin, the format – and the views, or why the open failed and the
/// error's text.
#[derive(Debug, PartialEq)]
struct Answered {
    constants: (Vec<[u8; 3]>, u32, String),
    outcome: Result<Vec<ViewOpened>, (OpenFailure, String)>,
}

/// `OpenFailure`'s value as the answer writes it, back to the reason.
fn reason_of(value: u8) -> OpenFailure {
    [
        OpenFailure::StorageFull,
        OpenFailure::NoAccess,
        OpenFailure::Unreadable,
        OpenFailure::NewerVersion,
        OpenFailure::ShellMistake,
        OpenFailure::Panicked,
        OpenFailure::Other,
    ]
    .into_iter()
    .find(|reason| *reason as u8 == value)
    .unwrap_or_else(|| panic!("no reason has the value {value}"))
}

/// The fixture's constants (`shelf_geometry::constants`).
fn the_constants() -> (Vec<[u8; 3]>, u32, String) {
    (
        vec![[200, 40, 40], [40, 160, 60], [30, 60, 220]],
        12,
        "A5".to_string(),
    )
}

/// The tags of `union OpenOutcome { Opened, Failed }`.
const OPENED: u8 = 1;
const FAILED: u8 = 2;

/// `OpenAnswer { constants: ShelfConstants { palette: [Swatch], margin:
/// uint, format: string }, outcome: OpenOutcome }`.
fn answered(bytes: &[u8]) -> Answered {
    let buffer = FlatBuffer::new(bytes);
    let root = buffer.root().expect("an OpenAnswer");
    let constants = root
        .table(4)
        .expect("constants")
        .expect("the constants, always");
    let palette = constants
        .vector(4)
        .expect("a palette")
        .expect("colours")
        .structs(3)
        .expect("swatches")
        .map(|swatch| [0, 1, 2].map(|at| swatch.scalar::<u8>(at).expect("a colour's part")))
        .collect();
    let margin = constants.scalar::<u32>(6, 0).expect("a margin");
    let format = constants.string(8).expect("a format").unwrap_or_default();
    let outcome = root.union(6, 8).expect("an outcome").expect("one");
    let outcome = match outcome.tag {
        OPENED => Ok(outcome
            .table
            .vector(4)
            .and_then(|views| views.map_or(Ok(Vec::new()), |views| views.tables()))
            .expect("the views")
            .into_iter()
            .map(|view| {
                let bytes = |at| view.bytes(at).expect("bytes").map(<[u8]>::to_vec);
                let digest = bytes(10).expect("a digest");
                let half = |from: usize| {
                    u64::from_be_bytes(digest[from..from + 8].try_into().expect("8 bytes"))
                };
                (
                    view.scalar::<u16>(4, 0).expect("a kind"),
                    bytes(6),
                    bytes(8).expect("the view's bytes"),
                    (half(0), half(8)),
                )
            })
            .collect()),
        FAILED => {
            let reason = reason_of(outcome.table.scalar::<u8>(10, 0).expect("a reason"));
            // Whether opening again may work is the reason's, in every answer.
            assert_eq!(
                outcome
                    .table
                    .scalar::<bool>(12, false)
                    .expect("may open again"),
                reason.may_open_again(),
                "{reason:?}"
            );
            Err((
                reason,
                outcome
                    .table
                    .string(8)
                    .expect("a message")
                    .expect("the error's text")
                    .to_string(),
            ))
        }
        tag => panic!("no outcome is tagged {tag}"),
    };
    Answered {
        constants: (palette, margin, format.to_string()),
        outcome,
    }
}

fn counted_kind() -> u16 {
    ViewKind::Counted as u16
}

fn count_of_kind() -> u16 {
    ViewKind::CountOf as u16
}

/// `ViewArgs_CountOf { key: ulong }`.
fn key_args(key: u64) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let start = fbb.start_table();
    fbb.push_slot::<u64>(4, key, 0);
    let root = fbb.end_table(start);
    finish(fbb, root)
}

fn holding_union(fbb: &mut FlatBufferBuilder<'_>, value: UnionOffset) -> TableOffset {
    let start = fbb.start_table();
    fbb.push_slot::<u8>(4, value.tag, 0);
    fbb.push_slot_always(6, value.value);
    fbb.end_table(start)
}

/// An `EventMessage` (`QueryMessage`) of the one model around the call
/// `call_tag`, holding `key` at slot 0 when there is one.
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

const COUNT: u8 = 1;
const REFUSE: u8 = 3;
const TELL: u8 = 4;
const TOTAL: u8 = 1;

/// `View_Counted { value: [ulong] }`.
fn keys_in(bytes: &[u8]) -> Vec<u64> {
    FlatBuffer::new(bytes)
        .root()
        .and_then(|root| root.vector(4))
        .and_then(|keys| keys.map_or(Ok(Vec::new()), |keys| keys.scalars::<u64>()))
        .expect("a View_Counted")
}

/// `View_CountOf { value: uint }`, and a query's total alike.
fn number_in(bytes: &[u8]) -> u32 {
    FlatBuffer::new(bytes)
        .root()
        .and_then(|root| root.scalar::<u32>(4, 0))
        .expect("a number at slot 0")
}

// ---------------------------------------------------------------------------

// Scenario: a shell opens the runtime with the app's open message, naming
// no views: the answer comes from a thread of the transport's with the
// handle and the app's constants. A message that is no `OpenMessage` –
// garbled, none at all –, one whose name the name's validating function
// refuses, one whose state does not load and views that are no
// `OpenViews` answer "failed" with no handle – and the constants all the
// same, beside the error's text. Bytes at a null pointer are "not made",
// with the reason.
#[test]
fn open_answers_a_handle_and_the_constants_or_the_failure() {
    let opened = open_with(&opening("memory", "counts"), &[]);
    assert_eq!(opened.status, status::ANSWERED);
    assert_ne!(opened.shell, 0, "a handle");
    assert_eq!(opened.thread.as_deref(), Some("amboss-open"));
    assert_eq!(
        answered(&opened.bytes()),
        Answered {
            constants: the_constants(),
            outcome: Ok(Vec::new()),
        }
    );
    drop(Shell(opened.shell as *mut AmbossShell));
    opened.free();

    let failed = |message: &[u8], views: &[u8]| {
        let failed = open_with(message, views);
        assert_eq!(failed.status, status::FAILED);
        assert_eq!(failed.shell, 0, "no handle");
        let answer = answered(&failed.bytes());
        failed.free();
        assert_eq!(answer.constants, the_constants());
        answer.outcome.expect_err("an open that failed")
    };
    for malformed in [&[0xff, 0xfe][..], &[]] {
        let (why, reason) = failed(malformed, &[]);
        assert_eq!(why, OpenFailure::ShellMistake);
        assert!(
            reason.starts_with("A shell's bytes are no message of the schema"),
            "{reason}"
        );
    }
    let (why, reason) = failed(&opening("memory", "  "), &[]);
    assert_eq!(why, OpenFailure::ShellMistake);
    assert!(
        reason.contains("OpenMessage.open") && reason.contains("a name holds more than blanks"),
        "{reason}"
    );
    let (why, reason) = failed(&opening("refused", "counts"), &[]);
    assert_eq!(why, OpenFailure::Unreadable);
    assert!(
        reason.contains("the fixture refuses to migrate `refused`"),
        "{reason}"
    );
    let (why, reason) = failed(&opening("memory", "counts"), &[1, 2, 3]);
    assert_eq!(why, OpenFailure::ShellMistake);
    assert!(
        reason.starts_with("A shell's bytes are no message of the schema"),
        "{reason}"
    );

    let message = opening("memory", "counts");
    for (message, message_len, views, views_len, what) in [
        (std::ptr::null(), 3, std::ptr::null(), 0, "the open message"),
        (
            message.as_ptr(),
            message.len(),
            std::ptr::null(),
            2,
            "the open's views",
        ),
    ] {
        let (context, answers) = context();
        // SAFETY: a null pointer the transport refuses before it reads.
        unsafe {
            amboss_shell_open(
                message,
                message_len,
                views,
                views_len,
                context,
                Some(on_opened),
            )
        };
        let not_made = heard(&answers);
        assert_eq!(not_made.status, status::NOT_MADE);
        assert_eq!(not_made.shell, 0, "no handle");
        assert_eq!(
            not_made.text(),
            format!("{what}: no bytes at a null pointer")
        );
        not_made.free();
    }
}

/// A folder of the test's own, empty, in the system's temporary folder.
fn temp_folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("amboss_c_abi_{}_{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a temporary folder");
    folder
}

/// Why the open of the state at `db_path` failed, and the error's text –
/// which names the reason before what failed.
fn why_not_opened(db_path: &std::path::Path) -> (OpenFailure, String) {
    let failed = open_with(&opening(&db_path.to_string_lossy(), "counts"), &[]);
    assert_eq!(failed.status, status::FAILED, "{db_path:?} does not open");
    assert_eq!(failed.shell, 0, "no handle");
    let answer = answered(&failed.bytes());
    failed.free();
    assert_eq!(answer.constants, the_constants());
    let (why, text) = answer.outcome.expect_err("an open that failed");
    let named = format!("The app did not open ({}): ", why.name());
    assert!(text.starts_with(&named), "{text}");
    (why, text)
}

/// A state migrated by a newer build of the fixture: its migration and a
/// second one this build lacks.
fn migrated_by_a_newer_build(db_path: &std::path::Path) {
    let later = refinery_core::Migration::unapplied("V2__later", "CREATE TABLE later (x INTEGER);")
        .expect("a migration's name");
    let migrations = [migrations().get_migrations().clone(), vec![later]].concat();
    let mut connection = rusqlite::Connection::open(db_path).expect("a database");
    refinery_core::Runner::new(&migrations)
        .run(&mut connection)
        .expect("the newer build migrates");
}

// Scenario: opens that fail for each cause a store has answer FAILED with
// why, the constants beside it, and the text of what failed: a folder
// where the database belongs and a folder the app may not write in are no
// access; a file of other bytes is unreadable; a storage full before the
// migrations write is full; a state a newer build migrated is of a newer
// version; an open that panics is a panic.
#[test]
fn a_failed_open_says_why() {
    let folder = temp_folder("why");

    let a_folder = folder.join("a_folder.db");
    std::fs::create_dir(&a_folder).expect("a folder");
    let (why, text) = why_not_opened(&a_folder);
    assert_eq!(why, OpenFailure::NoAccess, "{text}");
    assert!(text.contains("unable to open database file"), "{text}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = folder.join("locked");
        std::fs::create_dir(&locked).expect("a folder");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555))
            .expect("read-only");
        let (why, text) = why_not_opened(&locked.join("state.db"));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
            .expect("writable again");
        assert_eq!(why, OpenFailure::NoAccess, "{text}");
    }

    let garbage = folder.join("garbage.db");
    std::fs::write(&garbage, [0xab_u8; 4096]).expect("other bytes");
    let (why, text) = why_not_opened(&garbage);
    assert_eq!(why, OpenFailure::Unreadable, "{text}");
    assert!(text.contains("file is not a database"), "{text}");

    let (why, text) = why_not_opened(std::path::Path::new("full"));
    assert_eq!(why, OpenFailure::StorageFull, "{text}");
    assert!(text.contains("database or disk is full"), "{text}");

    let newer = folder.join("newer.db");
    migrated_by_a_newer_build(&newer);
    let (why, text) = why_not_opened(&newer);
    assert_eq!(why, OpenFailure::NewerVersion, "{text}");
    assert!(
        text.contains("migrated to version 2 by a newer build; this build knows up to 1"),
        "{text}"
    );

    let (why, text) = why_not_opened(std::path::Path::new("panic"));
    assert_eq!(why, OpenFailure::Panicked, "{text}");
    assert!(text.contains("the fixture's open panicked"), "{text}");

    let _ = std::fs::remove_dir_all(folder);
}

// Scenario: an open fails – the file at the path holds other bytes –; the
// shell opens again with a state that loads – in memory, then a new file
// –: each answers a handle, as the process's first open would.
#[test]
fn an_open_after_a_failed_one_opens() {
    let folder = temp_folder("again");
    let garbage = folder.join("garbage.db");
    std::fs::write(&garbage, [0xab_u8; 4096]).expect("other bytes");
    assert_eq!(why_not_opened(&garbage).0, OpenFailure::Unreadable);

    for db_path in [
        "memory".to_string(),
        folder.join("state.db").to_string_lossy().into_owned(),
    ] {
        let opened = open_with(&opening(&db_path, "counts"), &[]);
        assert_eq!(opened.status, status::ANSWERED, "{db_path} opens");
        assert_ne!(opened.shell, 0, "a handle");
        drop(Shell(opened.shell as *mut AmbossShell));
        opened.free();
    }
    let _ = std::fs::remove_dir_all(folder);
}

/// 2026-11-28, 10:35:29.250 UTC.
const AT_MS: i64 = 1_795_862_129_250;

/// The state at `db_path` set aside at `at_ms` through the C ABI: the
/// status and the bytes' text – the set-aside path, or why not.
fn set_aside(db_path: &str, at_ms: i64) -> (i32, String) {
    let mut out = HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    };
    // SAFETY: `db_path` read during the call; `out` is writable.
    let status =
        unsafe { amboss_shell_set_aside(db_path.as_ptr(), db_path.len(), at_ms, &mut out) };
    let handed = Handed::of(status, out.ptr, out.len, out.token, (0, 0));
    let text = handed.text();
    handed.free();
    (status, text)
}

/// The fixture opened on the state at `db_path`, naming no views.
fn opened_at(db_path: &str) -> Shell {
    let opened = open_with(&opening(db_path, "counts"), &[]);
    assert_eq!(opened.status, status::ANSWERED, "{db_path} opens");
    let shell = Shell(opened.shell as *mut AmbossShell);
    opened.free();
    shell
}

/// The keys `counted` holds in the state at `db_path`.
fn counted_at(db_path: &str) -> Vec<u64> {
    let shell = opened_at(db_path);
    let view = pull(&shell, counted_kind(), &[], None);
    let keys = keys_in(&view.bytes());
    view.free();
    keys
}

// Scenario: the state at a file holds a count, written on leaving the
// foreground; the app is closed and the shell sets the state aside – as a
// start-failed screen's "start fresh" would. The database lies under the
// set-aside name now, the time's in UTC; the next open at the path starts
// empty; the set-aside database opens as the old state. Set aside again
// in the same second, the second takes the next name.
#[test]
fn a_state_set_aside_leaves_the_next_open_empty() {
    let folder = temp_folder("aside");
    let db_path = folder.join("state.db").to_string_lossy().into_owned();
    let shell = opened_at(&db_path);
    assert_eq!(
        emitted(&shell, &message(COUNT, Some(7))).status,
        status::ANSWERED
    );
    let (context, answers) = context();
    // SAFETY: a live handle; `on_done` takes the context on any thread.
    unsafe { amboss_shell_background(shell.0, context, Some(on_done)) };
    assert_eq!(heard(&answers).status, status::ANSWERED);
    drop(shell);

    let (status, set_aside_path) = set_aside(&db_path, AT_MS);

    assert_eq!(status, status::ANSWERED, "{set_aside_path}");
    assert_eq!(
        set_aside_path,
        folder
            .join("state.db.set-aside-20261128T103529Z")
            .to_string_lossy()
    );
    assert!(!std::path::Path::new(&db_path).exists());
    assert_eq!(counted_at(&db_path), Vec::<u64>::new());
    assert_eq!(counted_at(&set_aside_path), [7]);

    let (status, again) = set_aside(&db_path, AT_MS);
    assert_eq!(status, status::ANSWERED, "{again}");
    assert_eq!(again, format!("{set_aside_path}.2"));
    assert_eq!(counted_at(&set_aside_path), [7]);
    let _ = std::fs::remove_dir_all(folder);
}

/// The deletion of the state at `db_path` asked through the C ABI: the
/// status and the bytes' text – none, or why not.
fn delete_at_next_open(db_path: &str) -> (i32, String) {
    let mut out = HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    };
    // SAFETY: `db_path` read during the call; `out` is writable.
    let status =
        unsafe { amboss_shell_delete_at_next_open(db_path.as_ptr(), db_path.len(), &mut out) };
    let handed = Handed::of(status, out.ptr, out.len, out.token, (0, 0));
    let text = handed.text();
    handed.free();
    (status, text)
}

// Scenario: the state at a file holds a count; the shell asks for its
// deletion while the app runs on – the marker is written, the state
// stays –, and blank path is not made. The app's open that hands the path
// to the store's deletion first opens empty.
#[test]
fn a_deletion_asked_for_writes_the_marker_and_leaves_the_state() {
    let folder = temp_folder("delete");
    let db_path = folder.join("state.db").to_string_lossy().into_owned();
    let shell = opened_at(&db_path);
    assert_eq!(
        emitted(&shell, &message(COUNT, Some(7))).status,
        status::ANSWERED
    );
    let (context, answers) = context();
    // SAFETY: a live handle; `on_done` takes the context on any thread.
    unsafe { amboss_shell_background(shell.0, context, Some(on_done)) };
    assert_eq!(heard(&answers).status, status::ANSWERED);

    assert_eq!(
        delete_at_next_open(&db_path),
        (status::ANSWERED, String::new())
    );
    assert!(folder.join("state.db-delete").exists());
    drop(shell);
    assert_eq!(counted_at(&db_path), [7]);

    assert_eq!(
        amboss_persistence::delete_if_asked(std::path::Path::new(&db_path), &[]).expect("deleted"),
        amboss_persistence::Deletion::Deleted
    );
    assert_eq!(counted_at(&db_path), Vec::<u64>::new());

    let (status, why) = delete_at_next_open(" ");
    assert_eq!(status, status::NOT_MADE);
    assert_eq!(why, "no database's path");
    let _ = std::fs::remove_dir_all(folder);
}

// Scenario: a shell sets aside where no state lies, in a folder it may not
// rename in, with a path that is blank, and with bytes that are no UTF-8:
// the first two fail, each with its kind's status and saying why – the
// state where it lay –; the others are not made. An answer the shell asked
// not to be written is given back.
#[test]
fn a_state_not_set_aside_says_why() {
    let folder = temp_folder("not_aside");
    let missing = folder.join("missing.db").to_string_lossy().into_owned();
    let (status, why) = set_aside(&missing, AT_MS);
    assert_eq!(status, status::NO_STATE);
    assert!(why.starts_with("no state lies at"), "{why}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = folder.join("locked");
        std::fs::create_dir(&locked).expect("a folder");
        let state = locked.join("state.db");
        std::fs::write(&state, b"a state").expect("a state");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555))
            .expect("read-only");
        let (status, why) = set_aside(&state.to_string_lossy(), AT_MS);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
            .expect("writable again");
        assert_eq!(status, status::NOT_RENAMED, "{why}");
        assert!(why.contains("was not renamed to"), "{why}");
        assert!(state.exists(), "the state where it lay");
    }

    assert_eq!(
        set_aside("  ", AT_MS),
        (status::NOT_MADE, "no database's path".to_string())
    );
    let not_utf8 = [0xff_u8, 0xfe];
    let mut out = HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    };
    // SAFETY: the bytes read during the call; `out` is writable.
    let status = unsafe { amboss_shell_set_aside(not_utf8.as_ptr(), 2, AT_MS, &mut out) };
    let reason = Handed::of(status, out.ptr, out.len, out.token, (0, 0));
    assert_eq!(status, status::NOT_MADE);
    assert!(reason.text().starts_with("the database's path is no UTF-8"));
    reason.free();
    // SAFETY: no out-pointer: the answer is given back by the call.
    let status = unsafe {
        amboss_shell_set_aside(missing.as_ptr(), missing.len(), AT_MS, std::ptr::null_mut())
    };
    assert_eq!(status, status::NO_STATE);
    let _ = std::fs::remove_dir_all(folder);
}

// Scenario: a shell opens naming `counted` and `count_of` with a key: the
// answer holds the constants and both views in the order named – each
// with the bytes and the digest a later pull hands, so a pull holding the
// answer's digest is "unchanged"; the arguments' digest only for the view
// with arguments. The shell listens before its first emit: the emit's
// stale notices reach it, and a pull holding the answer's digest hands the
// changed view. A view the runtime cannot pull fails the open.
#[test]
fn the_open_answers_the_views_it_names_as_a_later_pull_hands_them() {
    let named = open_views(&[(counted_kind(), Vec::new()), (count_of_kind(), key_args(2))]);
    let opened = open_with(&opening("memory", "counts"), &named);
    assert_eq!(opened.status, status::ANSWERED);
    let shell = Shell(opened.shell as *mut AmbossShell);
    let answer = answered(&opened.bytes());
    opened.free();
    assert_eq!(answer.constants, the_constants());
    let views = answer.outcome.expect("the views");
    assert_eq!(views.len(), 2);

    let counted = pull(&shell, counted_kind(), &[], None);
    assert_eq!(views[0].0, counted_kind());
    assert_eq!(views[0].1, None, "a view without arguments");
    assert_eq!(views[0].2, counted.bytes());
    assert_eq!(views[0].3, counted.digest);
    counted.free();
    let count = pull(&shell, count_of_kind(), &key_args(2), None);
    assert_eq!(views[1].0, count_of_kind());
    assert_eq!(views[1].1.as_ref().map(Vec::len), Some(16));
    assert_eq!(views[1].2, count.bytes());
    assert_eq!(views[1].3, count.digest);
    count.free();
    let unchanged = pull(&shell, counted_kind(), &[], Some(views[0].3));
    assert_eq!(unchanged.status, status::UNCHANGED);

    let listened = Arc::new(Listened::default());
    assert_eq!(listen(&shell, &listened), status::ANSWERED);
    assert_eq!(
        emitted(&shell, &message(COUNT, Some(2))).status,
        status::ANSWERED
    );
    let mut both = vec![counted_kind(), count_of_kind()];
    both.sort_unstable();
    assert_eq!(*listened.stale.lock().expect("stale"), both);
    let changed = pull(&shell, counted_kind(), &[], Some(views[0].3));
    assert_eq!(changed.status, status::ANSWERED);
    assert_eq!(keys_in(&changed.bytes()), [2]);
    changed.free();

    let unknown = u16::try_from(ViewKind::ALL.len()).expect("a few views");
    let refused = open_with(
        &opening("memory", "counts"),
        &open_views(&[(counted_kind(), Vec::new()), (unknown, Vec::new())]),
    );
    assert_eq!(refused.status, status::FAILED);
    assert_eq!(refused.shell, 0, "no handle");
    let error = ViewsQuery::from_flat(unknown, &[]).expect_err("no view");
    assert_eq!(
        answered(&refused.bytes()).outcome,
        Err((OpenFailure::ShellMistake, error.to_string()))
    );
    refused.free();
}

// Scenario: a shell emits `count(4)`: the answer comes once its change was
// made, from the thread that made it, with no bytes; the view then holds
// the key.
#[test]
fn an_emitted_event_is_answered_once_its_change_was_made() {
    let shell = open();
    let answer = emitted(&shell, &message(COUNT, Some(4)));
    assert_eq!(answer.status, status::ANSWERED);
    assert_eq!((answer.at, answer.len, answer.token), (0, 0, 0));
    assert_eq!(answer.thread.as_deref(), Some("fixture-change"));

    let view = pull(&shell, counted_kind(), &[], None);
    assert_eq!(keys_in(&view.bytes()), [4]);
    view.free();
}

/// `View_LastTold { value: CorePhrase }`: the phrase's tag and the key its
/// table holds; `None` for no phrase.
fn phrase_in(bytes: &[u8]) -> Option<(u8, i64)> {
    FlatBuffer::new(bytes)
        .root()
        .and_then(|root| root.union(4, 6))
        .and_then(|phrase| {
            phrase
                .map(|phrase| Ok((phrase.tag, phrase.table.scalar::<i64>(4, 0)?)))
                .transpose()
        })
        .expect("a View_LastTold")
}

// Scenario: a view holding a worded value, pulled through the C ABI before
// and after `tell(7)`: nothing told, the view holds no phrase; then its
// bytes hold the value's phrase as the bridge's phrasing wrote it – the
// union `CorePhrase`, its tag and its table with the key –, never the
// core's value.
#[test]
fn a_pulled_worded_value_is_its_phrase() {
    let shell = open();
    let kind = ViewKind::LastTold as u16;
    let untold = pull(&shell, kind, &[], None);
    assert_eq!(untold.status, status::ANSWERED);
    assert_eq!(phrase_in(&untold.bytes()), None);
    untold.free();

    assert_eq!(
        emitted(&shell, &message(TELL, Some(7))).status,
        status::ANSWERED
    );
    let told = pull(&shell, kind, &[], None);
    assert_eq!(told.status, status::ANSWERED);
    assert_eq!(phrase_in(&told.bytes()), Some((1, 7)));
    told.free();
}

// Scenario: a shell emits bytes that are no event: the answer is
// "failed" with the reader's `ErrorMessage`, told before the emit
// returned; an emitted `refuse` is answered "refused" with its phrase's
// bytes once its change failed.
#[test]
fn an_emit_refused_is_answered_with_the_error_or_the_phrase() {
    let shell = open();
    let garbled = [1, 2, 3];
    let answers = emit(&shell, &garbled);
    let failed = answers
        .try_recv()
        .expect("answered before the emit returned");
    assert_eq!(failed.status, status::FAILED);
    let error = Events::from_flat(&garbled).expect_err("no command");
    assert_eq!(failed.bytes(), error.to_flat());
    failed.free();

    let refused = emitted(&shell, &message(REFUSE, Some(5)));
    assert_eq!(refused.status, status::REFUSED);
    let error = ProcessingError::CountsModelProcessingError(CountsModelProcessingError::Refused(5));
    assert_eq!(refused.bytes(), error.to_flat());
    refused.free();
}

// Scenario: the first pull of `counted` hands its bytes and their digest,
// from a thread of the transport's; a pull holding that digest is
// "unchanged" with no bytes; after a change, a pull holding the old digest
// hands the new bytes and a new digest. `count_of` is pulled with a key.
#[test]
fn a_pull_hands_the_view_and_its_digest_or_unchanged() {
    let shell = open();
    assert_eq!(
        emitted(&shell, &message(COUNT, Some(1))).status,
        status::ANSWERED
    );

    let first = pull(&shell, counted_kind(), &[], None);
    assert_eq!(first.status, status::ANSWERED);
    assert_eq!(first.thread.as_deref(), Some("amboss-pull"));
    assert_eq!(keys_in(&first.bytes()), [1]);
    let digest = first.digest;
    first.free();

    let again = pull(&shell, counted_kind(), &[], Some(digest));
    assert_eq!(again.status, status::UNCHANGED);
    assert_eq!((again.at, again.len, again.token), (0, 0, 0));

    assert_eq!(
        emitted(&shell, &message(COUNT, Some(2))).status,
        status::ANSWERED
    );
    let changed = pull(&shell, counted_kind(), &[], Some(digest));
    assert_eq!(changed.status, status::ANSWERED);
    assert_eq!(keys_in(&changed.bytes()), [1, 2]);
    assert_ne!(changed.digest, digest);
    changed.free();

    let count = pull(&shell, count_of_kind(), &key_args(2), None);
    assert_eq!(number_in(&count.bytes()), 1);
    count.free();
}

// Scenario: a pull of a kind no view has, and a query that is none, are
// "failed" with the reader's `ErrorMessage`; a query asked twice answers
// its total both times.
#[test]
fn a_query_answers_every_time_and_a_refused_call_hands_the_error() {
    let shell = open();
    let unknown = u16::try_from(ViewKind::ALL.len()).expect("a few views");
    let refused = pull(&shell, unknown, &[], None);
    assert_eq!(refused.status, status::FAILED);
    let error = ViewsQuery::from_flat(unknown, &[]).expect_err("no view");
    assert_eq!(refused.bytes(), error.to_flat());
    refused.free();

    let no_query = query(&shell, &[9]);
    assert_eq!(no_query.status, status::FAILED);
    let error = Queries::from_flat(&[9]).expect_err("no query");
    assert_eq!(no_query.bytes(), error.to_flat());
    no_query.free();

    assert_eq!(
        emitted(&shell, &message(COUNT, Some(1))).status,
        status::ANSWERED
    );
    assert_eq!(
        emitted(&shell, &message(COUNT, Some(1))).status,
        status::ANSWERED
    );
    for _ in 0..2 {
        let total = query(&shell, &message(TOTAL, None));
        assert_eq!(total.status, status::ANSWERED);
        assert_eq!(total.thread.as_deref(), Some("amboss-query"));
        assert_eq!(number_in(&total.bytes()), 2);
        total.free();
    }
}

/// What a test's listener heard.
#[derive(Default)]
struct Listened {
    stale: Mutex<Vec<u16>>,
    released: AtomicUsize,
}

unsafe extern "C" fn on_stale(context: *mut c_void, kind: u16) {
    // SAFETY: the `Arc<Listened>` the test gave as context, alive until
    // `release`.
    let listened = unsafe { &*context.cast::<Listened>() };
    listened.stale.lock().expect("stale").push(kind);
}

unsafe extern "C" fn on_release(context: *mut c_void) {
    // SAFETY: the `Arc<Listened>` the test gave away as context, taken back
    // once.
    let listened = unsafe { Arc::from_raw(context.cast::<Listened>()) };
    listened.released.fetch_add(1, Ordering::SeqCst);
}

fn listen(shell: &Shell, listened: &Arc<Listened>) -> i32 {
    let context = Arc::into_raw(Arc::clone(listened)).cast_mut().cast();
    let mut error = HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    };
    // SAFETY: a live handle; the callbacks take the context on any thread.
    unsafe {
        amboss_shell_listen(
            shell.0,
            context,
            Some(on_stale),
            None,
            Some(on_release),
            &mut error,
        )
    }
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("{what} did not happen");
}

// Scenario: a shell listens; an emitted count makes both views stale – one
// stale notice per kind, before the emit's answer. A second listen
// replaces the first, whose context is released; freeing the runtime
// releases the second's, each once.
#[test]
fn stale_notices_reach_the_listener_one_kind_each_and_each_context_is_released_once() {
    let shell = open();
    let first = Arc::new(Listened::default());
    assert_eq!(listen(&shell, &first), status::ANSWERED);

    assert_eq!(
        emitted(&shell, &message(COUNT, Some(3))).status,
        status::ANSWERED
    );
    let mut both = vec![counted_kind(), count_of_kind()];
    both.sort_unstable();
    assert_eq!(*first.stale.lock().expect("stale"), both);

    let second = Arc::new(Listened::default());
    assert_eq!(listen(&shell, &second), status::ANSWERED);
    assert_eq!(first.released.load(Ordering::SeqCst), 1);
    assert_eq!(
        emitted(&shell, &message(COUNT, Some(4))).status,
        status::ANSWERED
    );
    assert_eq!(
        first.stale.lock().expect("stale").len(),
        2,
        "the first hears no more"
    );
    assert_eq!(second.stale.lock().expect("stale").len(), 2);

    drop(shell);
    wait_until("the second release", || {
        second.released.load(Ordering::SeqCst) == 1
    });
    assert_eq!(first.released.load(Ordering::SeqCst), 1);
}

// Scenario: start and resume answer at once; the flush on leaving the
// foreground answers from a thread of its own. A call on a null handle is
// "not made", its reason written where the shell asked.
#[test]
fn lifecycle_calls_answer_and_a_null_handle_is_not_made() {
    let shell = open();
    let mut error = HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    };
    // SAFETY: a live handle; `error` is writable.
    assert_eq!(
        unsafe { amboss_shell_start(shell.0, &mut error) },
        status::ANSWERED
    );
    // SAFETY: as above.
    assert_eq!(
        unsafe { amboss_shell_resume(shell.0, &mut error) },
        status::ANSWERED
    );
    assert!(error.token.is_null(), "nothing written");

    let (context, answers) = context();
    // SAFETY: a live handle; `on_done` takes the context on any thread.
    unsafe { amboss_shell_background(shell.0, context, Some(on_done)) };
    let flushed = heard(&answers);
    assert_eq!(flushed.status, status::ANSWERED);
    assert_eq!(flushed.thread.as_deref(), Some("amboss-background"));

    // SAFETY: a null handle is refused; `error` is writable.
    let refused = unsafe { amboss_shell_start(std::ptr::null(), &mut error) };
    assert_eq!(refused, status::NOT_MADE);
    let reason = Handed::of(refused, error.ptr, error.len, error.token, (0, 0));
    assert_eq!(reason.text(), "no runtime: the handle is null");
    reason.free();

    let answers = emit(&Shell(std::ptr::null_mut()), &message(COUNT, Some(1)));
    let not_made = answers.try_recv().expect("told at once");
    assert_eq!(not_made.status, status::NOT_MADE);
    not_made.free();
}

// Scenario: the bytes a pull handed stay where the runtime wrote them –
// the shell reads them there – and giving back their token frees that
// buffer; an error's bytes the same. A null token frees nothing.
#[test]
fn handed_bytes_are_freed_by_their_token() {
    let _watch = WATCH
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let shell = open();
    assert_eq!(
        emitted(&shell, &message(COUNT, Some(7))).status,
        status::ANSWERED
    );

    let view = pull(&shell, counted_kind(), &[], None);
    assert_eq!(keys_in(&view.bytes()), [7]);
    WATCHED.store(view.at, Ordering::SeqCst);
    view.free();
    assert_eq!(
        WATCHED.load(Ordering::SeqCst),
        0,
        "the view's buffer was freed"
    );

    let answers = emit(&shell, &[1, 2, 3]);
    let failed = answers.try_recv().expect("answered at once");
    WATCHED.store(failed.at, Ordering::SeqCst);
    failed.free();
    assert_eq!(
        WATCHED.load(Ordering::SeqCst),
        0,
        "the error's buffer was freed"
    );

    // SAFETY: a null token is no token.
    unsafe { amboss_shell_bytes_free(std::ptr::null_mut()) };
}

// ---------------------------------------------------------------------------
// A view that borrows no model reads a capability: a photo's bytes.

fn photo_kind() -> u16 {
    ViewKind::Photo as u16
}

/// `ViewArgs_Photo { size: uint }`.
fn size_args(size: u32) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::new();
    let start = fbb.start_table();
    fbb.push_slot::<u32>(4, size, 0);
    let root = fbb.end_table(start);
    finish(fbb, root)
}

/// Whether `bytes` are a `View_Photo { value: [ubyte] }` holding the
/// photo of `size` bytes – read where they lie in the buffer handed.
fn holds_the_photo(bytes: &[u8], size: u32) -> bool {
    let flat = FlatBuffer::new(bytes);
    let photo = flat
        .root()
        .and_then(|root| root.bytes(4))
        .expect("a View_Photo")
        .unwrap_or_default();
    is_the_photo(photo, size)
}

/// The bytes handed, read where they lie: no copy.
fn handed(handed: &Handed) -> &[u8] {
    // SAFETY: `len` bytes at `at`, the shell's until `free`.
    unsafe { std::slice::from_raw_parts(handed.at as *const u8, handed.len) }
}

const FIVE_MEGABYTES: u32 = 5 * 1024 * 1024;

fn is_the_photo(photo: &[u8], size: u32) -> bool {
    photo.len() == size as usize && photo.iter().enumerate().all(|(at, byte)| *byte == at as u8)
}

// Scenario: a shell pulls a view that borrows no model – a photo of 5 MB,
// read from the photos capability by its read view. It is handed on the
// pull's thread, the photo's bytes within the buffer handed; pulled again
// with the digest it holds, unchanged; the buffer is freed by its token.
#[test]
fn a_view_that_borrows_no_model_hands_five_megabytes_a_capability_read() {
    let _watch = WATCH
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let shell = open();
    let pulled = pull(&shell, photo_kind(), &size_args(FIVE_MEGABYTES), None);
    assert_eq!(pulled.status, status::ANSWERED);
    assert_eq!(pulled.thread.as_deref(), Some("amboss-pull"));
    assert!(holds_the_photo(handed(&pulled), FIVE_MEGABYTES));
    let digest = pulled.digest;
    WATCHED.store(pulled.at, Ordering::SeqCst);
    pulled.free();
    assert_eq!(
        WATCHED.load(Ordering::SeqCst),
        0,
        "the view's buffer was freed"
    );

    let again = pull(
        &shell,
        photo_kind(),
        &size_args(FIVE_MEGABYTES),
        Some(digest),
    );
    assert_eq!(again.status, status::UNCHANGED);
}

/// A photo read held until the test lets it go: the size the photos hold
/// back, the gate, and whether a read waits at it.
const HELD: u32 = 77;
static HOLD: Mutex<bool> = Mutex::new(false);
static RELEASED: std::sync::Condvar = std::sync::Condvar::new();
static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn hold_photos() {
    *HOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
}

fn release_photos() {
    *HOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = false;
    RELEASED.notify_all();
}

/// Waits while the photos are held – the read of `HELD` bytes calls it.
fn wait_while_held() {
    WAITING.store(true, Ordering::SeqCst);
    let held = HOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _released = RELEASED
        .wait_timeout_while(held, Duration::from_secs(10), |held| *held)
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    WAITING.store(false, Ordering::SeqCst);
}

// Scenario: a photo read takes its time (held at a gate). Meanwhile an
// event that changes the counts is emitted and answered, and a view of the
// counts is pulled: the photo's pull holds no model lock. A second photo
// pull at the same time waits for the first – both take the photos `&mut`,
// one after the other – and each is handed its own photo once the read is
// let go.
#[test]
fn a_long_capability_read_in_a_view_keeps_no_command_waiting() {
    let shell = open();
    hold_photos();
    let (first_context, first) = context();
    let (second_context, second) = context();
    for (context, size) in [(first_context, HELD), (second_context, 1_000)] {
        let args = size_args(size);
        // SAFETY: a live handle; `args` copied before the call returns.
        unsafe {
            amboss_shell_pull(
                shell.0,
                photo_kind(),
                args.as_ptr(),
                args.len(),
                false,
                0,
                0,
                context,
                Some(on_pulled),
            );
        }
        if size == HELD {
            wait_until("the photo read waits at the gate", || {
                WAITING.load(Ordering::SeqCst)
            });
        }
    }

    assert_eq!(
        emitted(&shell, &message(COUNT, Some(3))).status,
        status::ANSWERED
    );
    let counted = pull(&shell, counted_kind(), &[], None);
    assert_eq!(keys_in(&counted.bytes()), [3]);
    counted.free();
    assert!(
        first.try_recv().is_err() && second.try_recv().is_err(),
        "both photo pulls still wait"
    );

    release_photos();
    let first = heard(&first);
    assert!(holds_the_photo(handed(&first), HELD));
    first.free();
    let second = heard(&second);
    assert!(holds_the_photo(handed(&second), 1_000));
    second.free();
}

// Measurement: what a 5 MB pull of a view that borrows no model costs, per
// part – the capability's read, the view's bytes written (as the pull
// writes them, the builder's buffer kept), their digest, the pull through
// the C ABI from the call to the callback – and how many buffers of a
// megabyte or more one pull allocates, and their bytes: the capability's
// photo and the builder's, which grows by doubling.
// Ignored: run alone, in release mode, with `--nocapture`.
#[test]
#[ignore = "a measurement: run alone in release mode, with --nocapture"]
fn a_five_megabyte_pull_measured() {
    use std::time::Instant;
    const ROUNDS: u32 = 20;
    let size = FIVE_MEGABYTES;
    let megabytes = f64::from(size) / f64::from(1 << 20);
    let per_round = |started: Instant| started.elapsed().as_secs_f64() * 1000.0 / f64::from(ROUNDS);

    let mut photos = Photos;
    let started = Instant::now();
    for _ in 0..ROUNDS {
        drop(std::hint::black_box(
            photo_effects::PhotoEffects::photo(&mut photos, size).expect("a photo"),
        ));
    }
    let read_ms = per_round(started);

    let photo = photo_effects::PhotoEffects::photo(&mut photos, size).expect("a photo");
    let started = Instant::now();
    for _ in 0..ROUNDS {
        let mut fbb = FlatBufferBuilder::new();
        let value = fbb.create_vector(&photo);
        let start = fbb.start_table();
        fbb.push_slot_always(4, value);
        let root = fbb.end_table(start);
        drop(std::hint::black_box(amboss_core::flat::finished(fbb, root)));
    }
    let write_ms = per_round(started);

    let started = Instant::now();
    for _ in 0..ROUNDS {
        std::hint::black_box(xxhash_rust::xxh3::xxh3_128(std::hint::black_box(&photo)));
    }
    let digest_ms = per_round(started);

    let shell = open();
    let args = size_args(size);
    let warm = pull(&shell, photo_kind(), &args, None);
    warm.free();
    let large_before = (
        LARGE.load(Ordering::SeqCst),
        LARGE_BYTES.load(Ordering::SeqCst),
    );
    let pulled = pull(&shell, photo_kind(), &args, None);
    let large = (
        LARGE.load(Ordering::SeqCst) - large_before.0,
        LARGE_BYTES.load(Ordering::SeqCst) - large_before.1,
    );
    assert!(holds_the_photo(handed(&pulled), size));
    pulled.free();
    let started = Instant::now();
    for _ in 0..ROUNDS {
        pull(&shell, photo_kind(), &args, None).free();
    }
    let pull_ms = per_round(started);

    println!(
        "a pull of {megabytes:.0} MB: {pull_ms:.2} ms through the C ABI – the capability's read \
         {read_ms:.2} ms, the bytes written {write_ms:.2} ms, the digest {digest_ms:.2} ms \
         ({digest_per_mb:.3} ms/MB); {count} buffers of a MB or more allocated, {allocated:.1} MB",
        digest_per_mb = digest_ms / megabytes,
        count = large.0,
        allocated = large.1 as f64 / f64::from(1 << 20),
    );
}
