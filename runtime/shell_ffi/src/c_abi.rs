//! The C ABI: what Swift calls through `amboss_shell.h`, and Dart through
//! `dart:ffi` – on Apple and Android alike. [`export_shell!`] exports one
//! `extern "C"` function per call, each handing on to the generic function
//! here of the same name for the app's runtime.
//!
//! The convention, after `amboss_ffi_apple`'s: a status (`status`) and
//! out-pointers, no struct returned by value, no varargs. A call that does
//! work answers through a callback instead – from one of the runtime's
//! threads, perhaps before the call returns – and hands every value by
//! value: a callback may run after the call returned (a Dart
//! `NativeCallable.listener` runs on its isolate later), so nothing it is
//! handed is borrowed. Bytes come as `bytes`, `len` and a `token` the shell
//! gives back through `amboss_shell_bytes_free`.
//!
//! [`export_shell!`]: crate::export_shell

use std::ffi::c_void;
use std::marker::{PhantomData, PhantomPinned};
use std::sync::Arc;

use crate::{
    Bytes, BytesRuntime, Pulled, Refusal, Shell, Tell, ViewDigest, ask_query, call_function,
    delete_at_next_open, emit_event, halves, hand, lifecycle, off_thread, open_runtime, pull_view,
    save_after, set_aside_at, status, untold, whole,
};

/// The runtime behind a handle, as C sees it: opaque. The handle is an
/// `Arc` of the app's runtime – with the count of its events emitted and
/// not answered – given away; every call that runs on a thread of its own
/// holds a clone, so [`free`] while such a call runs frees nothing that
/// call still reads.
#[repr(C)]
pub struct AmbossShell {
    _opaque: [u8; 0],
    _not_send_unpin: PhantomData<(*mut u8, PhantomPinned)>,
}

/// Bytes handed to the shell: `len` bytes at `ptr`, the shell's until it
/// gives `token` back through `amboss_shell_bytes_free`. None: all three
/// null or zero.
#[repr(C)]
#[derive(Debug)]
pub struct HandedBytes {
    pub ptr: *const u8,
    pub len: usize,
    pub token: *mut c_void,
}

impl HandedBytes {
    /// No bytes: nothing to give back.
    pub(crate) fn none() -> Self {
        Self {
            ptr: std::ptr::null(),
            len: 0,
            token: std::ptr::null_mut(),
        }
    }
}

/// `amboss_shell_open`'s answer: the handle and the open's answer, an
/// `OpenAnswer` (status `ANSWERED`); no handle and the answer of an open
/// that failed (`FAILED`); or no handle and the reason the open was not
/// made (`NOT_MADE`, UTF-8 bytes).
pub type Opened = unsafe extern "C" fn(
    context: *mut c_void,
    status: i32,
    shell: *mut AmbossShell,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
);

/// An emitted event's, a query's or the save's answer: the status and its
/// bytes – a query's result, an `ErrorMessage`, a `PhraseMessage`, a
/// reason; none for an emit or a save that was done.
pub type Done = unsafe extern "C" fn(
    context: *mut c_void,
    status: i32,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
);

/// A pull's answer: `ANSWERED` with the view's bytes and their digest (its
/// first eight bytes `digest_high`, its last `digest_low`, each
/// big-endian), `UNCHANGED` with nothing, or an error's bytes.
pub type PulledAnswer = unsafe extern "C" fn(
    context: *mut c_void,
    status: i32,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
    digest_high: u64,
    digest_low: u64,
);

/// A stale notice: one view kind a step made stale, one call per kind.
pub type Stale = unsafe extern "C" fn(context: *mut c_void, kind: u16);

/// An error no domain code handled, as UTF-8 bytes given away.
pub type Unhandled =
    unsafe extern "C" fn(context: *mut c_void, message: *const u8, len: usize, token: *mut c_void);

/// The listener's context is no longer used: the runtime dropped the
/// listener (replaced, or the runtime freed).
pub type Release = unsafe extern "C" fn(context: *mut c_void);

/// A shell's context, handed back to its callbacks on the runtime's
/// threads.
#[derive(Clone, Copy)]
struct Context(*mut c_void);

// SAFETY: the header's contract: a context is the shell's, and its
// callbacks take it on any thread.
unsafe impl Send for Context {}
// SAFETY: as above; the transport only hands the pointer back.
unsafe impl Sync for Context {}

impl Context {
    /// The pointer – a method, so a closure captures the whole `Context`
    /// (which is `Send`) rather than its raw field.
    fn get(self) -> *mut c_void {
        self.0
    }
}

/// The bytes at `ptr`, `len` of them, for the call's length; none when
/// `len` is 0, whatever `ptr` is.
///
/// # Safety
///
/// `ptr` points at `len` readable bytes that stay unchanged during the
/// call, or `len` is 0.
unsafe fn input<'call>(ptr: *const u8, len: usize, what: &str) -> Result<&'call [u8], Refusal> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(Refusal::not_made(format!(
            "{what}: no bytes at a null pointer"
        )));
    }
    // SAFETY: the caller's contract.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// A handle from an `Arc` of the runtime, given away.
fn into_handle<R>(shell: Arc<Shell<R>>) -> *mut AmbossShell {
    Arc::into_raw(shell).cast_mut().cast()
}

/// The runtime behind `shell`, one more owner of it.
///
/// # Safety
///
/// `shell` is null or a handle `amboss_shell_open` answered and
/// `amboss_shell_free` has not given back.
unsafe fn runtime_of<R>(shell: *const AmbossShell) -> Result<Arc<Shell<R>>, Refusal> {
    if shell.is_null() {
        return Err(Refusal::not_made("no runtime: the handle is null"));
    }
    let shell = shell.cast::<Shell<R>>();
    // SAFETY: the caller's contract: an `Arc<Shell<R>>` `into_handle` gave
    // away and still alive, so its count may grow by the clone made here.
    unsafe {
        Arc::increment_strong_count(shell);
        Ok(Arc::from_raw(shell))
    }
}

/// The status of a call that hands nothing back, its reason written to
/// `out_error` when it was not made.
///
/// # Safety
///
/// `out_error` is null or writable.
unsafe fn ended(result: Result<(), Refusal>, out_error: *mut HandedBytes) -> i32 {
    match result {
        Ok(()) => status::ANSWERED,
        Err(refusal) => {
            let status = refusal.status();
            log::warn!("a shell's call: {}", refusal.describe());
            if !out_error.is_null() {
                // SAFETY: the caller's contract; the shell gives the token
                // back.
                unsafe { out_error.write(hand(refusal.into_bytes())) };
            }
            status
        }
    }
}

/// What a [`Done`] callback is told: done – with bytes or none –, or the
/// refusal.
type DoneAnswer = Result<Option<Bytes>, Refusal>;

/// A status and its bytes, as [`Done`] takes them.
fn done_parts(answer: DoneAnswer) -> (i32, HandedBytes) {
    match answer {
        Ok(None) => (status::ANSWERED, HandedBytes::none()),
        Ok(Some(bytes)) => (status::ANSWERED, hand(bytes)),
        Err(refusal) => (refusal.status(), hand(refusal.into_bytes())),
    }
}

/// `amboss_shell_open`: opens the app's runtime with `message` – the bytes
/// of its `OpenMessage` (a typed layer's `ShellOpen.message`) –, on a
/// thread of its own, and answers `opened` with the handle and the open's
/// answer: the app's constants and the views `views` names (the bytes of
/// an `OpenViews`, a typed layer's `ShellOpen.views`; none for no views),
/// pulled once the state is loaded. An open that failed is answered with
/// the constants and the error, and no handle.
///
/// # Safety
///
/// `message` points at `message_len` bytes and `views` at `views_len`
/// (null when 0), both read before this returns; `opened` is null or takes
/// `context` on any thread.
pub unsafe fn open<R: BytesRuntime>(
    message: *const u8,
    message_len: usize,
    views: *const u8,
    views_len: usize,
    context: *mut c_void,
    opened: Option<Opened>,
) {
    let Some(opened) = opened else {
        log::error!("amboss_shell_open: no callback to answer");
        return;
    };
    let context = Context(context);
    let tell = Tell::new(
        move |answer: Result<(Arc<Shell<R>>, Bytes), Refusal>| {
            let (status, shell, bytes) = match answer {
                Ok((shell, answer)) => (status::ANSWERED, into_handle(shell), hand(answer)),
                Err(refusal) => (
                    refusal.status(),
                    std::ptr::null_mut(),
                    hand(refusal.into_bytes()),
                ),
            };
            // SAFETY: the caller's contract: `opened` takes these, on any
            // thread; the shell owns the handle and the bytes' token.
            unsafe {
                opened(
                    context.get(),
                    status,
                    shell,
                    bytes.ptr,
                    bytes.len,
                    bytes.token,
                );
            }
        },
        untold,
    );
    // SAFETY: the caller's contract; both copied before this returns.
    let inputs = unsafe { input(message, message_len, "the open message") }.and_then(|message| {
        // SAFETY: as above.
        unsafe { input(views, views_len, "the open's views") }.map(|views| (message, views))
    });
    match inputs {
        Ok((message, views)) => {
            let (message, views) = (message.to_vec(), views.to_vec());
            off_thread("amboss-open", move || {
                tell.tell(open_runtime::<R>(&message, &views))
            });
        }
        Err(refusal) => tell.tell(Err(refusal)),
    }
}

/// `amboss_shell_free`: gives the handle back; the runtime ends once no
/// call that runs on a thread of its own holds it any more. A null handle
/// frees nothing.
///
/// # Safety
///
/// `shell` is null or a handle `open` answered, given back once; no call
/// takes it after.
pub unsafe fn free<R>(shell: *mut AmbossShell) {
    if shell.is_null() {
        return;
    }
    // SAFETY: the caller's contract: the `Arc` `into_handle` gave away,
    // given back once.
    let shell = unsafe { Arc::from_raw(shell.cast_const().cast::<Shell<R>>()) };
    if crate::caught(|| drop(shell)).is_err() {
        log::error!("amboss_shell_free: dropping the runtime panicked");
    }
}

/// `amboss_shell_listen`: the callbacks every later step reports to – a
/// stale notice per view kind, an unhandled error as text –; a second call
/// replaces the first, whose `release` runs. `release` runs once for every
/// call, a refused one too (before it returns). Returns at once.
///
/// # Safety
///
/// `shell` is a live handle or null; `out_error` is null or writable; the
/// callbacks are null or take `context` on any thread, concurrently, until
/// `release` ran.
pub unsafe fn listen<R: BytesRuntime>(
    shell: *const AmbossShell,
    context: *mut c_void,
    stale: Option<Stale>,
    unhandled: Option<Unhandled>,
    release: Option<Release>,
    out_error: *mut HandedBytes,
) -> i32 {
    let listener = ForeignListener {
        context: Context(context),
        stale,
        unhandled,
        release,
    };
    // SAFETY: the caller's contract.
    let result = unsafe { runtime_of::<R>(shell) }
        .and_then(|shell| lifecycle(|| shell.runtime.listen(Arc::new(listener))));
    // SAFETY: the caller's contract.
    unsafe { ended(result, out_error) }
}

/// `amboss_shell_start`: reports the app's start, once. Returns at once.
///
/// # Safety
///
/// `shell` is a live handle or null; `out_error` is null or writable.
pub unsafe fn start<R: BytesRuntime>(
    shell: *const AmbossShell,
    out_error: *mut HandedBytes,
) -> i32 {
    // SAFETY: the caller's contract.
    let result =
        unsafe { runtime_of::<R>(shell) }.and_then(|shell| lifecycle(|| shell.runtime.start()));
    // SAFETY: the caller's contract.
    unsafe { ended(result, out_error) }
}

/// `amboss_shell_resume`: the app came back to the foreground. Returns at
/// once.
///
/// # Safety
///
/// As [`start`].
pub unsafe fn resume<R: BytesRuntime>(
    shell: *const AmbossShell,
    out_error: *mut HandedBytes,
) -> i32 {
    // SAFETY: the caller's contract.
    let result =
        unsafe { runtime_of::<R>(shell) }.and_then(|shell| lifecycle(|| shell.runtime.resume()));
    // SAFETY: the caller's contract.
    unsafe { ended(result, out_error) }
}

/// `amboss_shell_leave`: the app left the foreground – told as it happens,
/// on the thread [`resume`] is told on, so the runtime hears the two in
/// that order; the save comes after, as its own call ([`save`]). Returns at
/// once.
///
/// # Safety
///
/// As [`start`].
pub unsafe fn leave<R: BytesRuntime>(
    shell: *const AmbossShell,
    out_error: *mut HandedBytes,
) -> i32 {
    // SAFETY: the caller's contract.
    let result =
        unsafe { runtime_of::<R>(shell) }.and_then(|shell| lifecycle(|| shell.runtime.leave()));
    // SAFETY: the caller's contract.
    unsafe { ended(result, out_error) }
}

/// `amboss_shell_save`: writes everything pending, after a [`leave`]; `done`
/// is answered once it is written – on a thread of its own, which waits for
/// the events emitted before this call to be answered.
///
/// # Safety
///
/// `shell` is a live handle or null; `done` is null or takes `context` on
/// any thread.
pub unsafe fn save<R: BytesRuntime>(
    shell: *const AmbossShell,
    context: *mut c_void,
    done: Option<Done>,
) {
    let Some(tell) = done_teller(Context(context), done, "amboss_shell_save") else {
        return;
    };
    // SAFETY: the caller's contract.
    match unsafe { runtime_of::<R>(shell) } {
        Ok(shell) => {
            let emitted = shell.unanswered.so_far();
            off_thread("amboss-save", move || {
                tell.tell(save_after(&*shell, emitted).map(|()| None));
            });
        }
        Err(refusal) => tell.tell(Err(refusal)),
    }
}

/// `amboss_shell_background`: the leave and the save in one, of a shell not
/// moved to the two calls: the leave is told before this returns, `done` is
/// answered once everything pending is written – on a thread of its own,
/// which waits for no event. **To be removed** once no app's shell calls
/// it.
///
/// # Safety
///
/// As [`save`].
pub unsafe fn background<R: BytesRuntime>(
    shell: *const AmbossShell,
    context: *mut c_void,
    done: Option<Done>,
) {
    let Some(tell) = done_teller(Context(context), done, "amboss_shell_background") else {
        return;
    };
    // SAFETY: the caller's contract.
    match unsafe { runtime_of::<R>(shell) } {
        Ok(shell) => {
            let left = lifecycle(|| shell.runtime.leave());
            off_thread("amboss-background", move || {
                let saved = lifecycle(|| shell.runtime.save());
                tell.tell(left.and(saved).map(|()| None));
            });
        }
        Err(refusal) => tell.tell(Err(refusal)),
    }
}

/// `amboss_shell_emit`: emits an event – the bytes of an `EventMessage`,
/// read before this returns –, which the runtime receives: numbered before
/// this returns if it is ordered, in the order the shell calls it.
/// `answered` hears once its command's change was made (`ANSWERED`), or its
/// `REFUSED` phrase, its `FAILED` error or why it was `NOT_MADE` – from the
/// thread that made the change, or before this returns when the bytes are
/// no event.
///
/// # Safety
///
/// `shell` is a live handle or null; `event` points at `event_len` bytes;
/// `answered` is null or takes `context` on any thread.
pub unsafe fn emit<R: BytesRuntime>(
    shell: *const AmbossShell,
    event: *const u8,
    event_len: usize,
    context: *mut c_void,
    answered: Option<Done>,
) {
    let Some(tell) = done_teller(Context(context), answered, "amboss_shell_emit") else {
        return;
    };
    // SAFETY: the caller's contract.
    let called = unsafe { runtime_of::<R>(shell) }.and_then(|shell| {
        // SAFETY: the caller's contract; read before this returns.
        let event = unsafe { input(event, event_len, "the event") }?;
        Ok((shell, event))
    });
    match called {
        Ok((shell, event)) => emit_event(&*shell, event, move |answer| {
            tell.tell(answer.map(|()| None));
        }),
        Err(refusal) => tell.tell(Err(refusal)),
    }
}

/// `amboss_shell_pull`: the view of `kind` (`ViewKind`'s value) with the
/// bytes of its arguments (none for a view without parameters), for a shell
/// holding the digest `held_high`/`held_low` when `has_held` – both read
/// before this returns –, on a thread of its own: `pulled` hears its bytes
/// and their digest, `UNCHANGED` when they have the digest held, or the
/// error.
///
/// # Safety
///
/// `shell` is a live handle or null; `args` points at `args_len` bytes;
/// `pulled` is null or takes `context` on any thread.
#[allow(
    clippy::too_many_arguments,
    reason = "a C call: the digest held crosses by value, as two halves and a flag"
)]
pub unsafe fn pull<R: BytesRuntime>(
    shell: *const AmbossShell,
    kind: u16,
    args: *const u8,
    args_len: usize,
    has_held: bool,
    held_high: u64,
    held_low: u64,
    context: *mut c_void,
    pulled: Option<PulledAnswer>,
) {
    let Some(pulled) = pulled else {
        log::error!("amboss_shell_pull: no callback to answer");
        return;
    };
    let context = Context(context);
    let tell = Tell::new(
        move |answer: Result<Pulled, Refusal>| {
            let (status, bytes, digest): (i32, HandedBytes, ViewDigest) = match answer {
                Ok(Pulled::Unchanged) => (status::UNCHANGED, HandedBytes::none(), [0; 16]),
                Ok(Pulled::Changed { bytes, digest }) => {
                    (status::ANSWERED, hand(Bytes::Runtime(bytes)), digest)
                }
                Err(refusal) => (refusal.status(), hand(refusal.into_bytes()), [0; 16]),
            };
            let (high, low) = halves(digest);
            // SAFETY: the caller's contract: `pulled` takes these, on any
            // thread; the shell owns the token.
            unsafe {
                pulled(
                    context.get(),
                    status,
                    bytes.ptr,
                    bytes.len,
                    bytes.token,
                    high,
                    low,
                );
            }
        },
        untold,
    );
    let held = has_held.then(|| whole(held_high, held_low));
    // SAFETY: the caller's contract.
    let called = unsafe { runtime_of::<R>(shell) }.and_then(|shell| {
        // SAFETY: the caller's contract; copied before this returns.
        let args = unsafe { input(args, args_len, "the view's arguments") }?.to_vec();
        Ok((shell, args))
    });
    match called {
        Ok((shell, args)) => off_thread("amboss-pull", move || {
            tell.tell(pull_view(&shell.runtime, kind, &args, held));
        }),
        Err(refusal) => tell.tell(Err(refusal)),
    }
}

/// `amboss_shell_query`: a query – the bytes of a `QueryMessage`, copied
/// before this returns –, on a thread of its own: `answered` hears its
/// result's bytes, every time, or the error.
///
/// # Safety
///
/// `shell` is a live handle or null; `query` points at `query_len` bytes;
/// `answered` is null or takes `context` on any thread.
pub unsafe fn query<R: BytesRuntime>(
    shell: *const AmbossShell,
    query: *const u8,
    query_len: usize,
    context: *mut c_void,
    answered: Option<Done>,
) {
    let Some(tell) = done_teller(Context(context), answered, "amboss_shell_query") else {
        return;
    };
    // SAFETY: the caller's contract.
    let called = unsafe { runtime_of::<R>(shell) }.and_then(|shell| {
        // SAFETY: the caller's contract; copied before this returns.
        let query = unsafe { input(query, query_len, "the query") }?.to_vec();
        Ok((shell, query))
    });
    match called {
        Ok((shell, query)) => off_thread("amboss-query", move || {
            tell.tell(ask_query(&shell.runtime, &query).map(Some));
        }),
        Err(refusal) => tell.tell(Err(refusal)),
    }
}

/// `amboss_shell_call`: calls the shell function of `kind` (`ShellFnKind`'s
/// value) with the bytes of its arguments, on the calling thread, and
/// answers as it returns – no handle, no callback, no thread of its own.
/// The answer's bytes – the function's result (`ANSWERED`, a
/// `ShellFnResult_<Function>`), the `ErrorMessage` (`FAILED`) or the reason
/// (`NOT_MADE`) – are written to `out`: copied into the shell's `buffer`
/// where they fit its `capacity` (`out.ptr` is `buffer`, `out.token` null:
/// nothing to give back, and the call allocated nothing), handed like any
/// other bytes where they do not (a token to give back). A shell that
/// passes no buffer is handed every answer.
///
/// # Safety
///
/// `args` points at `args_len` bytes that stay unchanged during the call;
/// `buffer` is null or points at `capacity` writable bytes that overlap
/// neither `args` nor `out`; `out` is null or writable.
pub unsafe fn call<R: BytesRuntime>(
    kind: u16,
    args: *const u8,
    args_len: usize,
    buffer: *mut u8,
    capacity: usize,
    out: *mut HandedBytes,
) -> i32 {
    // SAFETY: the caller's contract, for each answer placed.
    let place = |bytes: &[u8]| unsafe { placed(bytes, buffer, capacity) };
    // SAFETY: the caller's contract; read during the call.
    let answered = unsafe { input(args, args_len, "the function's arguments") }
        .and_then(|args| call_function::<R, _>(kind, args, place));
    let (status, bytes) = match answered {
        Ok(bytes) => (status::ANSWERED, bytes),
        Err(refusal) => (refusal.status(), place(refusal.into_bytes().as_slice())),
    };
    if out.is_null() {
        // SAFETY: bytes just handed and shown to nobody; a null token
        // frees nothing.
        unsafe { crate::amboss_shell_bytes_free(bytes.token) };
    } else {
        // SAFETY: the caller's contract; the shell gives a token back.
        unsafe { out.write(bytes) };
    }
    status
}

/// `amboss_shell_set_aside`: sets the app's state at `db_path` (UTF-8,
/// the open message's path) aside at `at_ms` (milliseconds since
/// 1970-01-01 UTC, the shell's clock) – the database and the files beside
/// it renamed to `<name>.set-aside-<UTC time>`, so the next open there
/// starts empty – on the calling thread, no handle: after an open that
/// failed, before the next. Writes to `out`, handed with a token: the
/// set-aside database's path (`ANSWERED`, UTF-8), why the state was not
/// set aside – a status per kind: `NO_STATE` (no state there),
/// `NO_FREE_NAME` (every name taken), `NOT_RENAMED` (a rename refused and
/// undone), its text UTF-8 – or why the call was not made (`NOT_MADE`).
/// Exported from this crate itself, as `amboss_shell_bytes_free` is: it
/// needs no app.
///
/// # Safety
///
/// `db_path` points at `db_path_len` bytes that stay unchanged during the
/// call; `out` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_shell_set_aside(
    db_path: *const u8,
    db_path_len: usize,
    at_ms: i64,
    out: *mut HandedBytes,
) -> i32 {
    // SAFETY: the caller's contract; read during the call.
    let set_aside = unsafe { input(db_path, db_path_len, "the database's path") }
        .and_then(|path| set_aside_at(path, at_ms));
    let (status, bytes) = match set_aside {
        Ok(path) => (status::ANSWERED, hand(Bytes::Own(path.into_bytes()))),
        Err(refusal) => (refusal.status(), hand(refusal.into_bytes())),
    };
    if out.is_null() {
        // SAFETY: bytes just handed and shown to nobody.
        unsafe { crate::amboss_shell_bytes_free(bytes.token) };
    } else {
        // SAFETY: the caller's contract; the shell gives the token back.
        unsafe { out.write(bytes) };
    }
    status
}

/// `amboss_shell_delete_at_next_open`: asks for the app's state at
/// `db_path` (UTF-8, the open message's path) to be deleted at the next
/// open – a marker beside the database, which the app's open hands
/// `amboss_persistence::delete_if_asked` before its store opens – on the
/// calling thread, no handle: the runtime that is open goes on as it is.
/// `ANSWERED` with no bytes, or why the call was not made (`NOT_MADE`, the
/// reason UTF-8 in `out`, handed with a token): a path that is no UTF-8 or
/// blank, a marker not written. Exported from this crate itself: it needs
/// no app.
///
/// # Safety
///
/// `db_path` points at `db_path_len` bytes that stay unchanged during the
/// call; `out` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn amboss_shell_delete_at_next_open(
    db_path: *const u8,
    db_path_len: usize,
    out: *mut HandedBytes,
) -> i32 {
    // SAFETY: the caller's contract; read during the call.
    let asked =
        unsafe { input(db_path, db_path_len, "the database's path") }.and_then(delete_at_next_open);
    let (status, bytes) = match asked {
        Ok(()) => (status::ANSWERED, hand(Bytes::Own(Vec::new()))),
        Err(refusal) => (refusal.status(), hand(refusal.into_bytes())),
    };
    if out.is_null() {
        // SAFETY: bytes just handed and shown to nobody.
        unsafe { crate::amboss_shell_bytes_free(bytes.token) };
    } else {
        // SAFETY: the caller's contract; the shell gives the token back.
        unsafe { out.write(bytes) };
    }
    status
}

/// `bytes` for the shell: in its `buffer` where they fit `capacity` – no
/// token –, else a copy handed with its token.
///
/// # Safety
///
/// `buffer` is null or points at `capacity` writable bytes that do not
/// overlap `bytes`.
unsafe fn placed(bytes: &[u8], buffer: *mut u8, capacity: usize) -> HandedBytes {
    if buffer.is_null() || bytes.len() > capacity {
        return hand(Bytes::Own(bytes.to_vec()));
    }
    // SAFETY: the caller's contract: `bytes.len()` is at most `capacity`,
    // the two do not overlap.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, bytes.len()) };
    HandedBytes {
        ptr: buffer.cast_const(),
        len: bytes.len(),
        token: std::ptr::null_mut(),
    }
}

/// The teller of a [`Done`] callback; none – logged – when the shell gave
/// no callback.
fn done_teller(
    context: Context,
    done: Option<Done>,
    call: &str,
) -> Option<Tell<DoneAnswer, impl FnOnce(DoneAnswer)>> {
    let Some(done) = done else {
        log::error!("{call}: no callback to answer");
        return None;
    };
    Some(Tell::new(
        move |answer: DoneAnswer| {
            let (status, bytes) = done_parts(answer);
            // SAFETY: the caller's contract: `done` takes these, on any
            // thread; the shell owns the token.
            unsafe { done(context.get(), status, bytes.ptr, bytes.len, bytes.token) };
        },
        untold,
    ))
}

/// The shell's callbacks as the runtime's listener; dropped, it releases
/// the shell's context.
struct ForeignListener {
    context: Context,
    stale: Option<Stale>,
    unhandled: Option<Unhandled>,
    release: Option<Release>,
}

impl crate::RuntimeListener for ForeignListener {
    fn views_stale(&self, kinds: &[u16]) {
        let Some(stale) = self.stale else { return };
        for &kind in kinds {
            // SAFETY: the shell's contract (`listen`): `stale` takes its
            // context on any thread until `release` ran.
            unsafe { stale(self.context.get(), kind) };
        }
    }

    fn unhandled_error(&self, message: &str) {
        let Some(unhandled) = self.unhandled else {
            return;
        };
        let message = hand(Bytes::Own(message.as_bytes().to_vec()));
        // SAFETY: as in `views_stale`; the shell owns the token.
        unsafe { unhandled(self.context.get(), message.ptr, message.len, message.token) };
    }
}

impl Drop for ForeignListener {
    fn drop(&mut self) {
        if let Some(release) = self.release {
            // SAFETY: as in `views_stale`: the last use of the context.
            unsafe { release(self.context.get()) };
        }
    }
}

/// Exports the C ABI for `$runtime`: one `extern "C"` function per call of
/// `amboss_shell.h`, each handing on to [`crate::c_abi`]'s function of the
/// same name.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_c_abi {
    ($runtime:ty) => {
        /// `amboss_shell_open` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::open`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_open(
            message: *const u8,
            message_len: usize,
            views: *const u8,
            views_len: usize,
            context: *mut ::std::ffi::c_void,
            opened: ::std::option::Option<$crate::c_abi::Opened>,
        ) {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe {
                $crate::c_abi::open::<$runtime>(
                    message,
                    message_len,
                    views,
                    views_len,
                    context,
                    opened,
                )
            }
        }

        /// `amboss_shell_free` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::free`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_free(shell: *mut $crate::c_abi::AmbossShell) {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe { $crate::c_abi::free::<$runtime>(shell) }
        }

        /// `amboss_shell_listen` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::listen`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_listen(
            shell: *const $crate::c_abi::AmbossShell,
            context: *mut ::std::ffi::c_void,
            stale: ::std::option::Option<$crate::c_abi::Stale>,
            unhandled: ::std::option::Option<$crate::c_abi::Unhandled>,
            release: ::std::option::Option<$crate::c_abi::Release>,
            out_error: *mut $crate::c_abi::HandedBytes,
        ) -> i32 {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe {
                $crate::c_abi::listen::<$runtime>(
                    shell, context, stale, unhandled, release, out_error,
                )
            }
        }

        /// `amboss_shell_start` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::start`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_start(
            shell: *const $crate::c_abi::AmbossShell,
            out_error: *mut $crate::c_abi::HandedBytes,
        ) -> i32 {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe { $crate::c_abi::start::<$runtime>(shell, out_error) }
        }

        /// `amboss_shell_resume` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::resume`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_resume(
            shell: *const $crate::c_abi::AmbossShell,
            out_error: *mut $crate::c_abi::HandedBytes,
        ) -> i32 {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe { $crate::c_abi::resume::<$runtime>(shell, out_error) }
        }

        /// `amboss_shell_leave` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::leave`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_leave(
            shell: *const $crate::c_abi::AmbossShell,
            out_error: *mut $crate::c_abi::HandedBytes,
        ) -> i32 {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe { $crate::c_abi::leave::<$runtime>(shell, out_error) }
        }

        /// `amboss_shell_save` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::save`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_save(
            shell: *const $crate::c_abi::AmbossShell,
            context: *mut ::std::ffi::c_void,
            done: ::std::option::Option<$crate::c_abi::Done>,
        ) {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe { $crate::c_abi::save::<$runtime>(shell, context, done) }
        }

        /// `amboss_shell_background` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::background`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_background(
            shell: *const $crate::c_abi::AmbossShell,
            context: *mut ::std::ffi::c_void,
            done: ::std::option::Option<$crate::c_abi::Done>,
        ) {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe { $crate::c_abi::background::<$runtime>(shell, context, done) }
        }

        /// `amboss_shell_emit` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::emit`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_emit(
            shell: *const $crate::c_abi::AmbossShell,
            event: *const u8,
            event_len: usize,
            context: *mut ::std::ffi::c_void,
            answered: ::std::option::Option<$crate::c_abi::Done>,
        ) {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe { $crate::c_abi::emit::<$runtime>(shell, event, event_len, context, answered) }
        }

        /// `amboss_shell_pull` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::pull`).
        #[allow(
            clippy::too_many_arguments,
            reason = "a C call: the digest held crosses by value, as two halves and a flag"
        )]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_pull(
            shell: *const $crate::c_abi::AmbossShell,
            kind: u16,
            args: *const u8,
            args_len: usize,
            has_held: bool,
            held_high: u64,
            held_low: u64,
            context: *mut ::std::ffi::c_void,
            pulled: ::std::option::Option<$crate::c_abi::PulledAnswer>,
        ) {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe {
                $crate::c_abi::pull::<$runtime>(
                    shell, kind, args, args_len, has_held, held_high, held_low, context, pulled,
                )
            }
        }

        /// `amboss_shell_query` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::query`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_query(
            shell: *const $crate::c_abi::AmbossShell,
            query: *const u8,
            query_len: usize,
            context: *mut ::std::ffi::c_void,
            answered: ::std::option::Option<$crate::c_abi::Done>,
        ) {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe { $crate::c_abi::query::<$runtime>(shell, query, query_len, context, answered) }
        }

        /// `amboss_shell_call` (`amboss_shell.h`).
        ///
        /// # Safety
        ///
        /// The header's contract (`amboss_shell_ffi::c_abi::call`).
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn amboss_shell_call(
            kind: u16,
            args: *const u8,
            args_len: usize,
            buffer: *mut u8,
            capacity: usize,
            out: *mut $crate::c_abi::HandedBytes,
        ) -> i32 {
            // SAFETY: the caller keeps the header's contract, handed on.
            unsafe { $crate::c_abi::call::<$runtime>(kind, args, args_len, buffer, capacity, out) }
        }
    };
}

/// No JNI without the feature `android`.
#[cfg(not(feature = "android"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __export_jni {
    ($runtime:ty) => {};
}
