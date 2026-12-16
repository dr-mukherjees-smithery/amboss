//! The shells' byte transport: how a shell that is not Rust – Swift, Dart
//! through `dart:ffi`, Kotlin – emits an event, pulls a view, asks a query
//! and hears the stale notices of any app's runtime that speaks bytes, with
//! no binding generator between them.
//!
//! An app's bridge crate implements [`BytesRuntime`] for its runtime (a few
//! lines over the app's own shell runtime) and calls [`export_shell!`] once:
//!
//! ```ignore
//! impl amboss_shell_ffi::BytesRuntime for NativeRuntime { … }
//! amboss_shell_ffi::export_shell!(NativeRuntime);
//! ```
//!
//! That exports the C ABI `amboss_shell_*` (declared in
//! `swift/Sources/AmbossShellFFI/include/amboss_shell.h`) on every target,
//! and with the feature `android` the JNI entries of Kotlin's
//! `ch.smithery.amboss.shell.NativeShell`. The Swift package (`swift/`,
//! `AmbossShell`) and the Kotlin library (`androidlib/`) wrap them: an
//! `AmbossShellRuntime`, and a `PulledView` that holds a view's digest and
//! its last value. The README beside this crate is the design: the ABI, the
//! threads, who owns which pointer, and why.
//!
//! What every shell shares:
//! - A call that does work – open, pull, query, the save after the app left
//!   the foreground – returns at once and answers through a callback, from
//!   one of the runtime's threads: nothing blocks the shell's UI thread. An
//!   emitted event is received – numbered – before the emit returns, in the
//!   order the shell emits, and answered when its command's change was
//!   made.
//! - Bytes handed to the shell are its own until it gives them back, once,
//!   through [`amboss_shell_bytes_free`] – one pointer, what a Dart
//!   `NativeFinalizer` and Swift's `Data(bytesNoCopy:deallocator:)` call –,
//!   so a view's bytes reach the shell without a copy.
//! - The open is answered with the bytes of an `OpenAnswer`: the app's
//!   constants and the views the shell named to show first, pulled at
//!   once, or – an open that failed – the constants and the error
//!   ([`ShellOpening`]). A shell listens before its first call that does
//!   work – start, an emit, resume, leave, save –, and so misses no stale
//!   notice after the views it was answered with.
//! - Leaving the foreground is two calls. The shell tells the leave on the
//!   thread it tells the return on, as it happens ([`BytesRuntime::leave`]):
//!   the two are heard in the order they were told, however long the shell
//!   is busy with what it queued. Then the save ([`BytesRuntime::save`]), on
//!   a thread of its own: it waits for the answers of the events emitted
//!   before it and writes everything – a return told meanwhile stays the
//!   last word.
//! - Every call ends in a status ([`status`]); a panic never crosses the
//!   boundary – it ends the call as "not made", the open's as a failed
//!   open that says so ([`BytesRuntime::panicked_open`]).
//! - One call answers as it returns: a shell function's
//!   ([`BytesRuntime::call`], `amboss_shell_call`) – a pure function of the
//!   core, called on the shell's own thread without a runtime, also once
//!   per frame.
//! - Setting the app's state aside needs no runtime either
//!   (`amboss_shell_set_aside`, exported by this crate itself): after an
//!   open that failed, the database and the files beside it are renamed
//!   to a name of their own, so the next open starts empty and the old
//!   state stays whole (`amboss_persistence::set_aside_state`). Nor does
//!   asking for the state's deletion at the next open
//!   (`amboss_shell_delete_at_next_open`): a marker beside the database,
//!   which the app's open hands `amboss_persistence::delete_if_asked`
//!   before its store opens – an app's "Delete all data" where the running
//!   runtime cannot be closed in the process.

pub mod c_abi;
mod drive;
mod shell;

#[cfg(feature = "android")]
pub mod android;

use std::ffi::c_void;
use std::future::Future;
use std::marker::PhantomData;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub use amboss_runtime::{Pulled, ShellBytes, ViewDigest};
use c_abi::HandedBytes;
pub(crate) use shell::{Shell, SoFar};

/// How long a save waits for the answers of the events emitted before it: a
/// change that takes longer is logged, and the save goes on without it.
pub const SAVE_WAITS_AT_MOST: Duration = Duration::from_secs(10);

/// How a call ended, the same number in C, Swift, Dart and Kotlin.
pub mod status {
    /// Done; the bytes, if the call hands any, are its answer.
    pub const ANSWERED: i32 = 0;
    /// The runtime refused it: the bytes are an `ErrorMessage` – an
    /// open's are its answer, an `OpenAnswer` of an open that failed.
    pub const FAILED: i32 = 1;
    /// A pull whose view has the digest the shell holds: no bytes, the
    /// shell keeps what it holds.
    pub const UNCHANGED: i32 = 2;
    /// An emitted event refused for a reason the user can answer: the bytes
    /// are the `PhraseMessage` the shell shows where the user acted.
    pub const REFUSED: i32 = 16;
    /// The call was not made – a handle or an input missing, a panic, the
    /// runtime not opened: the bytes are the reason, as UTF-8 text.
    pub const NOT_MADE: i32 = 17;
    /// `amboss_shell_set_aside`'s own: no state lies at the path, nor
    /// beside it – nothing to set aside; the next open there starts empty
    /// all the same (`NotSetAside::NoState`). The bytes are the text, UTF-8.
    pub const NO_STATE: i32 = 32;
    /// `amboss_shell_set_aside`'s own: every name to set the state aside
    /// under is taken (`NotSetAside::NoFreeName`). The bytes are the text,
    /// UTF-8.
    pub const NO_FREE_NAME: i32 = 33;
    /// `amboss_shell_set_aside`'s own: the file system refused a rename;
    /// the renames before it were undone – but the files the text names
    /// (`NotSetAside::NotRenamed`). The bytes are the text, UTF-8.
    pub const NOT_RENAMED: i32 = 34;
}

/// What the runtime tells the shell besides its answers, from the
/// runtime's threads.
pub trait RuntimeListener: Send + Sync {
    /// A step made these views stale (`ViewKind`'s values): the shell pulls
    /// the ones it shows.
    fn views_stale(&self, kinds: &[u16]);
    /// A command's calls or a job's run failed and no domain code handled
    /// it: a bug to fix with a failure path, shown in development builds.
    fn unhandled_error(&self, message: &str);
}

/// Why an emitted event's change was not made – the answer the shell's
/// emit hears, the bytes the bridge wrote, moved on without a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmitRefusal {
    /// For a reason the user can answer: the `PhraseMessage` to show.
    Refused(Vec<u8>),
    /// Anything else: the `ErrorMessage`.
    Failed(Vec<u8>),
}

/// How an app's open ended ([`BytesRuntime::open`]): either way with the
/// open's answer, the bytes of an `OpenAnswer` – the app's constants (its
/// `#[amboss::shell_start]` function's value) beside the outcome.
#[derive(Debug)]
pub enum ShellOpening<R> {
    /// The app is open: its runtime, and the answer with the views the
    /// shell named, pulled – each view's bytes and their digest, which the
    /// shell's views start from (`amboss_runtime::Runtime::open_answer`).
    Opened { runtime: R, answer: Vec<u8> },
    /// The app is not open: the answer with the error and its text
    /// (`amboss_runtime::failed_open_answer`).
    Failed { answer: Vec<u8> },
}

/// Why a shell function's call gave no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallRefusal {
    /// The core refused it – an argument its type's validating function
    /// refused, bytes that are no arguments of the function, the function's
    /// own `Err` –: the `ErrorMessage`.
    Failed(Vec<u8>),
    /// It was not made, and why: the app has no shell functions.
    NotMade(String),
}

/// An app's runtime as a shell that speaks bytes reaches it: what the
/// app's bridge implements, once, over its own shell runtime. The
/// transport calls it from any thread, concurrently; every method but
/// [`Self::open`], [`Self::pull`], [`Self::query`], [`Self::save`] and
/// [`Self::background`] is called on the shell's own thread and returns at
/// once.
pub trait BytesRuntime: Send + Sync + Sized + 'static {
    /// Opens the app with `message` – the bytes of its `OpenMessage`, which
    /// a typed layer's `ShellOpen.message` writes: the type the app marked
    /// `#[amboss::shell_open]`, read back with the generated
    /// `open_from_flat` – and activates the runtime: the app's state at the
    /// path it names, created when missing. Answered with the views
    /// `views` names – the bytes of an `OpenViews`, a typed layer's
    /// `ShellOpen.views`; none for no views –, pulled right after the
    /// activation (`Runtime::open_answer`). An open that failed – a message
    /// it cannot read or a value it refuses, a state that did not load, a
    /// view it cannot pull – is answered too, with the error
    /// (`amboss_runtime::failed_open_answer`). Runs on a thread of the
    /// transport.
    ///
    /// Starts nothing that steps the runtime – no job, no platform events
    /// –: that begins with [`Self::start`]. So the views
    /// the answer holds stay current until the shell's first call that does
    /// work, and a shell that listens before it misses no stale notice.
    ///
    /// A failed open's answer says why (`OpenFailure`): the bridge hands on
    /// what the runtime read off the failure – `amboss_runtime::store_failed`
    /// for a store that did not open, `LoadedRuntime::new`'s failure, a
    /// message or a view refused (`OpenFailed::shell_mistake`).
    fn open(message: &[u8], views: &[u8]) -> ShellOpening<Self>;

    /// The answer of an open that panicked with `message` – a bug: the
    /// bytes of the app's `OpenAnswer` that failed with
    /// `OpenFailure::Panicked`, as
    /// `failed_open_answer::<AppCore>(amboss_runtime::panicked(message))`
    /// writes it. The transport calls it where [`Self::open`] panicked, so
    /// the shell's start-failed screen hears why and the panic's text; a
    /// panic here too ends the open as not made.
    fn panicked_open(message: &str) -> Vec<u8>;

    /// The listener every later step reports to; a second call replaces
    /// the first, which is dropped.
    fn listen(&self, listener: Arc<dyn RuntimeListener>);

    /// Reports the app's start, once: the shell calls it when its UI can
    /// take the start's work. Returns at once.
    fn start(&self);

    /// The app came back to the foreground. Returns at once.
    fn resume(&self);

    /// The app left the foreground. Told on the shell's own thread, in
    /// order with [`Self::resume`], so whichever of the two was told last
    /// is how the app is; returns at once, so it notes that the app is away
    /// and nothing more: no write, no wait, no model's lock – what the core
    /// is told of the leave runs on a thread the bridge starts, and the
    /// save comes as a call of its own ([`Self::save`]). It ends nothing:
    /// an event the shell emits after it is received as before it – what
    /// the shell had queued –, and a leave told of an app that is away
    /// already changes nothing.
    ///
    /// The default does nothing: a bridge not moved to the two calls, whose
    /// leave is in its [`Self::background`].
    fn leave(&self) {}

    /// Everything pending is written before this returns: called after a
    /// leave, on a thread of the transport, once the events emitted before
    /// it are answered – their changes made –, which the transport waits
    /// for ([`SAVE_WAITS_AT_MOST`]), so the bridge waits for none itself.
    /// The app may be back by now: it is saved all the same and stays in
    /// the foreground. What is the leave's – pausing the jobs – happens
    /// only where the app is still away, decided in one step with it
    /// (under the lock [`Self::leave`] and [`Self::resume`] take).
    ///
    /// The default: [`Self::background`], of a bridge not moved to the two
    /// calls.
    fn save(&self) {
        self.background();
    }

    /// The leave and the save in one, of a bridge not moved to the two
    /// calls ([`Self::leave`], [`Self::save`]): the app leaves the
    /// foreground, everything pending is written before this returns. Runs
    /// on a thread of the transport – so it may be heard after a return
    /// that was told after it. **To be removed** once no app's bridge
    /// implements it; [`Self::save`] has no default then.
    ///
    /// The default, a bridge that implements neither: nothing is saved, and
    /// logged so.
    fn background(&self) {
        log::error!(
            "nothing is saved as the app leaves the foreground: the bridge implements neither \
             `save` nor `background`"
        );
    }

    /// Receives the event a shell emitted – the bytes of an `EventMessage`
    /// –, numbered before this returns if it is ordered
    /// (`amboss_runtime::Runtime::receive_event`); the future resolves once its
    /// command was called and its change made, with its refusal if it had
    /// one, and must resolve: the transport does not poll it on a thread of
    /// its own, the runtime's waker drives it. Bytes that are no event
    /// resolve at once.
    fn receive_event(
        &self,
        event_bytes: &[u8],
    ) -> impl Future<Output = Result<(), EmitRefusal>> + Send + 'static;

    /// The view of `kind` with the bytes of its arguments: its bytes and
    /// their digest, or [`Pulled::Unchanged`] when they have the digest the
    /// shell holds (`held`); a pull refused is the `ErrorMessage`. Runs on a
    /// thread of the transport.
    fn pull(&self, kind: u16, args: &[u8], held: Option<ViewDigest>) -> Result<Pulled, ShellBytes>;

    /// A query – the bytes of a `QueryMessage` –: its result's bytes, or
    /// the `ErrorMessage`. Runs on a thread of the transport.
    fn query(&self, query: &[u8]) -> Result<ShellBytes, ShellBytes>;

    /// Calls the shell function of `kind` (`ShellFnKind`'s value, the
    /// app's `#[amboss::shell_fn]`s) with the bytes of its arguments – a
    /// `ShellFnArgs_<Function>`, which a typed layer's `ShellFns` writes –
    /// and lends the bytes of its result, a `ShellFnResult_<Function>`, to
    /// `take`. No `self`: a shell function is pure, so the call needs no
    /// open runtime, takes no lock and runs on the shell's own thread,
    /// which has the value when the call returns – also once per frame.
    /// A bridge hands on to the generated dispatcher, which every app has –
    /// one without shell functions answers every kind as no function's:
    ///
    /// ```ignore
    /// fn call<T>(kind: u16, args: &[u8], take: impl FnOnce(&[u8]) -> T) -> Result<T, CallRefusal> {
    ///     call_shell_fn_with(kind, args, take)
    ///         .map_err(|error| CallRefusal::Failed(error.to_flat()))
    /// }
    /// ```
    ///
    /// (with the capabilities its shell functions take, where they take
    /// any). The default, a bridge that does not hand on: not made.
    ///
    /// # Errors
    /// [`CallRefusal::Failed`] with the `ErrorMessage` where the core
    /// refused the call, [`CallRefusal::NotMade`] where there is no
    /// function to call.
    fn call<T>(kind: u16, args: &[u8], take: impl FnOnce(&[u8]) -> T) -> Result<T, CallRefusal> {
        let _ = (args, take);
        Err(CallRefusal::NotMade(format!(
            "the app has no shell functions: none is of the kind {kind}"
        )))
    }
}

/// Exports the transport for the app's [`BytesRuntime`] `$runtime`: the C
/// ABI `amboss_shell_*` on every target, and with the feature `android` the
/// JNI entries of `ch.smithery.amboss.shell.NativeShell`. Call it once, in
/// the crate that builds the app's library: the symbols' names are fixed,
/// so a second call is a link error and none leaves the shell's calls
/// unresolved. [`amboss_shell_bytes_free`] needs no call: this crate
/// exports it itself.
#[macro_export]
macro_rules! export_shell {
    ($runtime:ty) => {
        $crate::__export_c_abi!($runtime);
        $crate::__export_jni!($runtime);
    };
}

/// Gives back bytes the transport handed a shell, by the token it handed
/// beside them: a view's, a query's, an error's or a message's. A null
/// token frees nothing. One pointer, so a Dart `NativeFinalizer` and
/// Swift's `Data(bytesNoCopy:deallocator:)` call it as they are.
///
/// Exported from this crate itself, not from [`export_shell!`]: Cargo links
/// one `amboss_shell_ffi` into each app's library, so its symbol is there
/// exactly once whoever calls the macro.
///
/// # Safety
///
/// `token` is null or a token the transport handed and the shell has not
/// given back yet; nothing reads the bytes after.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_shell_bytes_free(token: *mut c_void) {
    if token.is_null() {
        return;
    }
    // SAFETY: the caller's contract: a box `hand` made of `Bytes`, given
    // back once.
    let bytes = unsafe { Box::from_raw(token.cast::<Bytes>()) };
    if caught(|| drop(bytes)).is_err() {
        log::error!("giving back a shell's bytes panicked");
    }
}

/// Sets the app's state at `db_path` – UTF-8, the open message's path –
/// aside at `at_ms` (milliseconds since 1970-01-01 UTC, the shell's
/// clock): the database and the files beside it renamed
/// (`amboss_persistence::set_aside_state`), so the next open there starts
/// empty. No runtime: called after an open that failed, before the next.
/// The set-aside database's path; [`Refusal::NotSetAside`] with why it was
/// not set aside – a status per kind ([`status::NO_STATE`],
/// [`status::NO_FREE_NAME`], [`status::NOT_RENAMED`]), the text as UTF-8;
/// not made for a path that is no UTF-8 or blank, or a panic.
pub(crate) fn set_aside_at(db_path: &[u8], at_ms: i64) -> Result<String, Refusal> {
    let path = std::str::from_utf8(db_path)
        .map_err(|error| Refusal::not_made(format!("the database's path is no UTF-8: {error}")))?;
    if path.trim().is_empty() {
        return Err(Refusal::not_made("no database's path"));
    }
    let set_aside = caught(|| amboss_persistence::set_aside_state(Path::new(path), at_ms))
        .map_err(Refusal::NotMade)?
        .map_err(Refusal::NotSetAside)?;
    Ok(set_aside.path.to_string_lossy().into_owned())
}

/// Asks for the app's state at `db_path` – UTF-8, the open message's path –
/// to be deleted at the next open (`amboss_persistence::delete_at_next_open`:
/// a marker beside the database). No runtime: the open one goes on as it
/// is. Not made for a path that is no UTF-8 or blank, a marker not written,
/// or a panic.
pub(crate) fn delete_at_next_open(db_path: &[u8]) -> Result<(), Refusal> {
    let path = std::str::from_utf8(db_path)
        .map_err(|error| Refusal::not_made(format!("the database's path is no UTF-8: {error}")))?;
    if path.trim().is_empty() {
        return Err(Refusal::not_made("no database's path"));
    }
    caught(|| amboss_persistence::delete_at_next_open(Path::new(path)))
        .map_err(Refusal::NotMade)?
        .map_err(|error| Refusal::not_made(format!("the deletion's marker beside {path}: {error}")))
}

/// Bytes the transport hands a shell: the runtime's buffer, or bytes of
/// the transport's own (a refusal's, a reason's, a message's).
#[derive(Debug)]
pub(crate) enum Bytes {
    Runtime(ShellBytes),
    Own(Vec<u8>),
}

impl Bytes {
    pub(crate) fn as_slice(&self) -> &[u8] {
        match self {
            Self::Runtime(bytes) => bytes.as_slice(),
            Self::Own(bytes) => bytes,
        }
    }
}

/// Bytes given away behind a token: where they are, how many, and the
/// token that [`amboss_shell_bytes_free`] takes back. The bytes stay where
/// they were written: the box holds the buffer, not a copy.
pub(crate) fn hand(bytes: Bytes) -> HandedBytes {
    let (ptr, len) = (bytes.as_slice().as_ptr(), bytes.as_slice().len());
    HandedBytes {
        ptr,
        len,
        token: Box::into_raw(Box::new(bytes)).cast(),
    }
}

/// Why a call was not made, as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotMade(pub(crate) String);

impl NotMade {
    pub(crate) fn new(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }
}

/// `work`, a panic inside it caught and told as "not made": no panic
/// crosses into a shell. Unwind safety is asserted: after a panic the call
/// only reports it, and what the runtime holds is the runtime's to recover
/// (a poisoned model is reloaded).
pub(crate) fn caught<T>(work: impl FnOnce() -> T) -> Result<T, NotMade> {
    caught_panic(work).map_err(|message| NotMade(format!("panicked: {message}")))
}

/// `work`, a panic inside it caught: its message.
fn caught_panic<T>(work: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(AssertUnwindSafe(work)).map_err(|payload| {
        payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic without a message".to_string())
    })
}

/// How a call that hands bytes ended, for the shell: a status and its
/// bytes.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// [`status::REFUSED`]: a `PhraseMessage`.
    Refused(Bytes),
    /// [`status::FAILED`]: an `ErrorMessage`.
    Failed(Bytes),
    /// [`status::NOT_MADE`]: the reason.
    NotMade(NotMade),
    /// `amboss_shell_set_aside`'s: why the state was not set aside, its
    /// kind the status ([`status::NO_STATE`], [`status::NO_FREE_NAME`],
    /// [`status::NOT_RENAMED`]), its text the bytes.
    NotSetAside(amboss_persistence::NotSetAside),
}

impl Refusal {
    pub(crate) fn not_made(reason: impl Into<String>) -> Self {
        Self::NotMade(NotMade::new(reason))
    }

    pub(crate) fn status(&self) -> i32 {
        match self {
            Self::Refused(_) => status::REFUSED,
            Self::Failed(_) => status::FAILED,
            Self::NotMade(_) => status::NOT_MADE,
            Self::NotSetAside(amboss_persistence::NotSetAside::NoState { .. }) => status::NO_STATE,
            Self::NotSetAside(amboss_persistence::NotSetAside::NoFreeName { .. }) => {
                status::NO_FREE_NAME
            }
            Self::NotSetAside(amboss_persistence::NotSetAside::NotRenamed { .. }) => {
                status::NOT_RENAMED
            }
        }
    }

    /// What the shell reads: the message's bytes, or the reason's UTF-8.
    pub(crate) fn into_bytes(self) -> Bytes {
        match self {
            Self::Refused(bytes) | Self::Failed(bytes) => bytes,
            Self::NotMade(NotMade(reason)) => Bytes::Own(reason.into_bytes()),
            Self::NotSetAside(refused) => Bytes::Own(refused.to_string().into_bytes()),
        }
    }

    /// A line for a log or an exception's message.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Refused(bytes) => format!(
                "refused (a PhraseMessage of {} bytes)",
                bytes.as_slice().len()
            ),
            Self::Failed(bytes) => format!(
                "failed (an ErrorMessage of {} bytes)",
                bytes.as_slice().len()
            ),
            Self::NotMade(NotMade(reason)) => format!("not made: {reason}"),
            Self::NotSetAside(refused) => format!("not set aside: {refused}"),
        }
    }
}

impl From<NotMade> for Refusal {
    fn from(not_made: NotMade) -> Self {
        Self::NotMade(not_made)
    }
}

impl From<CallRefusal> for Refusal {
    fn from(refusal: CallRefusal) -> Self {
        match refusal {
            CallRefusal::Failed(error) => Self::Failed(Bytes::Own(error)),
            CallRefusal::NotMade(reason) => Self::not_made(reason),
        }
    }
}

impl From<EmitRefusal> for Refusal {
    fn from(refusal: EmitRefusal) -> Self {
        match refusal {
            EmitRefusal::Refused(phrase) => Self::Refused(Bytes::Own(phrase)),
            EmitRefusal::Failed(error) => Self::Failed(Bytes::Own(error)),
        }
    }
}

/// An answer told to the shell exactly once: by [`Self::tell`], or – the
/// teller dropped untold, a thread that did not start, a panic on the way –
/// with `untold()`. A shell's continuation or completer is never left
/// waiting.
pub(crate) struct Tell<A, F: FnOnce(A)> {
    tell: Option<F>,
    untold: fn() -> A,
    _answer: PhantomData<fn(A)>,
}

impl<A, F: FnOnce(A)> Tell<A, F> {
    pub(crate) fn new(tell: F, untold: fn() -> A) -> Self {
        Self {
            tell: Some(tell),
            untold,
            _answer: PhantomData,
        }
    }

    pub(crate) fn tell(mut self, answer: A) {
        if let Some(tell) = self.tell.take()
            && caught(|| tell(answer)).is_err()
        {
            log::error!("telling the shell an answer panicked");
        }
    }
}

impl<A, F: FnOnce(A)> Drop for Tell<A, F> {
    fn drop(&mut self) {
        if let Some(tell) = self.tell.take() {
            let answer = (self.untold)();
            if caught(|| tell(answer)).is_err() {
                log::error!("telling the shell an untold answer panicked");
            }
        }
    }
}

/// The untold answer of a call that hands bytes.
pub(crate) fn untold<T>() -> Result<T, Refusal> {
    Err(Refusal::not_made("the call ended without an answer"))
}

/// Runs `work` on a thread of its own, named `name`; a thread that cannot
/// start drops `work` – its [`Tell`] answers "not made" on the caller's
/// thread, which is never blocked by the work.
pub(crate) fn off_thread(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(work)
    {
        log::error!("the {name} thread did not start: {error}");
    }
}

// The calls every adapter makes, on whichever thread it runs them.

/// Opens the app's runtime with the bytes of its open message, answered
/// with the views the bytes of `views` name: the runtime and the answer,
/// or the answer of an open that failed as [`Refusal::Failed`] – one that
/// panicked too ([`BytesRuntime::panicked_open`]).
pub(crate) fn open_runtime<R: BytesRuntime>(
    message: &[u8],
    views: &[u8],
) -> Result<(Arc<Shell<R>>, Bytes), Refusal> {
    match caught_panic(|| R::open(message, views)) {
        Ok(ShellOpening::Opened { runtime, answer }) => {
            Ok((Arc::new(Shell::new(runtime)), Bytes::Own(answer)))
        }
        Ok(ShellOpening::Failed { answer }) => Err(Refusal::Failed(Bytes::Own(answer))),
        Err(panicked) => Err(Refusal::Failed(Bytes::Own(caught(|| {
            R::panicked_open(&panicked)
        })?))),
    }
}

/// Hands the emitted event – its bytes – to the runtime
/// ([`BytesRuntime::receive_event`]); `tell` hears its answer once, from
/// whichever thread made the change – before this returns when the bytes
/// are no event. A save asked after this waits for the answer, which is
/// there before the shell hears it.
pub(crate) fn emit_event<R: BytesRuntime>(
    shell: &Shell<R>,
    event_bytes: &[u8],
    tell: impl FnOnce(Result<(), Refusal>) + Send + 'static,
) {
    let emitted = shell.unanswered.emitted();
    match caught(|| shell.runtime.receive_event(event_bytes)) {
        Ok(answer) => drive::drive(answer, move |ended| {
            drop(emitted);
            tell(match ended {
                Ok(Ok(())) => Ok(()),
                Ok(Err(refusal)) => Err(refusal.into()),
                Err(not_made) => Err(not_made.into()),
            });
        }),
        Err(not_made) => {
            drop(emitted);
            tell(Err(not_made.into()));
        }
    }
}

/// Saves ([`BytesRuntime::save`]) once the events of `emitted` are
/// answered, at most [`SAVE_WAITS_AT_MOST`] later.
pub(crate) fn save_after<R: BytesRuntime>(shell: &Shell<R>, emitted: SoFar) -> Result<(), Refusal> {
    let unanswered = shell.unanswered.wait_for(emitted, SAVE_WAITS_AT_MOST);
    if unanswered > 0 {
        log::warn!(
            "the app is saved without {unanswered} of the events emitted before: their changes \
             are not made after {SAVE_WAITS_AT_MOST:?}"
        );
    }
    lifecycle(|| shell.runtime.save())
}

/// Pulls the view `kind` for a shell holding `held`.
pub(crate) fn pull_view<R: BytesRuntime>(
    runtime: &R,
    kind: u16,
    args: &[u8],
    held: Option<ViewDigest>,
) -> Result<Pulled, Refusal> {
    caught(|| runtime.pull(kind, args, held))?
        .map_err(|error| Refusal::Failed(Bytes::Runtime(error)))
}

/// Asks the query `query`.
pub(crate) fn ask_query<R: BytesRuntime>(runtime: &R, query: &[u8]) -> Result<Bytes, Refusal> {
    caught(|| runtime.query(query))?
        .map(Bytes::Runtime)
        .map_err(|error| Refusal::Failed(Bytes::Runtime(error)))
}

/// Calls the shell function `kind` on the calling thread and lends its
/// result's bytes to `take`.
pub(crate) fn call_function<R: BytesRuntime, T>(
    kind: u16,
    args: &[u8],
    take: impl FnOnce(&[u8]) -> T,
) -> Result<T, Refusal> {
    caught(|| R::call(kind, args, take))?.map_err(Refusal::from)
}

/// A call that hands nothing back: start, resume, leave, save, listen.
pub(crate) fn lifecycle(work: impl FnOnce()) -> Result<(), Refusal> {
    caught(work).map_err(Refusal::from)
}

/// A digest as two numbers, its first eight bytes and its last eight, each
/// big-endian – what a C callback hands by value.
pub(crate) fn halves(digest: ViewDigest) -> (u64, u64) {
    let mut high = [0; 8];
    let mut low = [0; 8];
    high.copy_from_slice(digest.get(..8).unwrap_or(&[0; 8]));
    low.copy_from_slice(digest.get(8..).unwrap_or(&[0; 8]));
    (u64::from_be_bytes(high), u64::from_be_bytes(low))
}

/// The digest of its two halves.
pub(crate) fn whole(high: u64, low: u64) -> ViewDigest {
    let mut digest = [0; 16];
    let (first, last) = digest.split_at_mut(8);
    first.copy_from_slice(&high.to_be_bytes());
    last.copy_from_slice(&low.to_be_bytes());
    digest
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a digest crosses as its two halves and comes back whole,
    // the first eight bytes the high half, as the README says.
    #[test]
    fn a_digest_crosses_as_two_halves() {
        let digest: ViewDigest = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let (high, low) = halves(digest);
        assert_eq!(high, 0x0102_0304_0506_0708);
        assert_eq!(low, 0x090a_0b0c_0d0e_0f10);
        assert_eq!(whole(high, low), digest);
    }

    // Scenario: a panic in a call is caught with its message; a teller
    // dropped untold tells "not made", once.
    #[test]
    fn a_panic_is_caught_and_an_untold_answer_is_told() {
        let caught = caught(|| -> u8 { panic!("boom") }).expect_err("caught");
        assert_eq!(caught, NotMade("panicked: boom".to_string()));

        let (told, heard) = std::sync::mpsc::channel();
        drop(Tell::new(
            move |answer: Result<(), Refusal>| {
                told.send(answer.err().map(|r| r.status())).expect("heard")
            },
            untold,
        ));
        assert_eq!(heard.try_recv().expect("told"), Some(status::NOT_MADE));
        assert!(heard.try_recv().is_err());
    }
}
