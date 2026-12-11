//! The C ABI when the app's runtime misbehaves – it panics, it drops a
//! command's answer unanswered – or the shell gives no callback: every
//! call still ends in a status, every callback given runs exactly once, and
//! no panic crosses into the shell. Driven through the exported
//! `amboss_shell_*` functions only, on a stub runtime.

use std::ffi::c_void;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use amboss_shell_ffi::c_abi::{AmbossShell, HandedBytes};
use amboss_shell_ffi::{
    BytesRuntime, EmitRefusal, Pulled, RuntimeListener, ShellBytes, ShellOpening, ViewDigest,
    amboss_shell_bytes_free, status,
};

/// A runtime that panics where the test asks it to.
pub struct StubRuntime;

impl BytesRuntime for StubRuntime {
    fn open(message: &[u8], _views: &[u8]) -> ShellOpening<Self> {
        if message == b"panic" {
            panic!("the open panicked");
        }
        if message == b"panic twice" {
            panic!("the open panicked twice");
        }
        ShellOpening::Opened {
            runtime: Self,
            answer: Vec::new(),
        }
    }

    /// The panic's message as the answer, so a test reads it back – or,
    /// for the open that panicked twice, a panic here too.
    fn panicked_open(message: &str) -> Vec<u8> {
        if message == "the open panicked twice" {
            panic!("the failed answer panicked");
        }
        format!("an open answer: {message}").into_bytes()
    }

    /// Tells an unhandled error at once, so a test hears one.
    fn listen(&self, listener: Arc<dyn RuntimeListener>) {
        listener.unhandled_error("a job failed: the disk is gone");
    }

    fn start(&self) {
        panic!("the start panicked");
    }

    fn resume(&self) {}

    fn background(&self) {
        panic!("the flush panicked");
    }

    /// An event `[0]` panics; any other's answer is dropped unanswered:
    /// the future never resolves and keeps no waker.
    fn receive_event(
        &self,
        event_bytes: &[u8],
    ) -> impl Future<Output = Result<(), EmitRefusal>> + Send + 'static {
        if event_bytes == [0] {
            panic!("the receive panicked");
        }
        std::future::pending()
    }

    fn pull(
        &self,
        kind: u16,
        _args: &[u8],
        _held: Option<ViewDigest>,
    ) -> Result<Pulled, ShellBytes> {
        if kind == 0 {
            panic!("the pull panicked");
        }
        Ok(Pulled::Unchanged)
    }

    fn query(&self, _query: &[u8]) -> Result<ShellBytes, ShellBytes> {
        panic!("the query panicked");
    }
}

amboss_shell_ffi::export_shell!(StubRuntime);

/// What a callback was handed, the reason read as text and given back.
#[derive(Debug, PartialEq, Eq)]
struct Told {
    status: i32,
    text: String,
}

/// Reads and gives back the bytes a callback was handed.
///
/// # Safety
///
/// `len` bytes at `bytes`, the shell's until `token` is given back.
unsafe fn told(status: i32, bytes: *const u8, len: usize, token: *mut c_void) -> Told {
    let text = if len == 0 {
        String::new()
    } else {
        // SAFETY: the caller's contract.
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(bytes, len) }).into_owned()
    };
    // SAFETY: the token handed with the bytes, given back once.
    unsafe { amboss_shell_bytes_free(token) };
    Told { status, text }
}

fn context() -> (*mut c_void, mpsc::Receiver<Told>) {
    let (sender, receiver) = mpsc::channel::<Told>();
    (Box::into_raw(Box::new(sender)).cast(), receiver)
}

/// # Safety
///
/// `context` is one `context()` made, taken back once.
unsafe fn send(context: *mut c_void, told: Told) {
    // SAFETY: the caller's contract.
    let sender = unsafe { Box::from_raw(context.cast::<mpsc::Sender<Told>>()) };
    let _ = sender.send(told);
}

unsafe extern "C" fn on_done(
    context: *mut c_void,
    status: i32,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
) {
    // SAFETY: the transport's contract: the bytes are the shell's, the
    // context the call's, told once.
    unsafe { send(context, told(status, bytes, len, token)) };
}

unsafe extern "C" fn on_pulled(
    context: *mut c_void,
    status: i32,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
    _high: u64,
    _low: u64,
) {
    // SAFETY: as in `on_done`.
    unsafe { send(context, told(status, bytes, len, token)) };
}

static OPENED: Mutex<Option<usize>> = Mutex::new(None);

unsafe extern "C" fn on_opened(
    context: *mut c_void,
    status: i32,
    shell: *mut AmbossShell,
    reason: *const u8,
    reason_len: usize,
    reason_token: *mut c_void,
) {
    *OPENED.lock().expect("opened") = (!shell.is_null()).then_some(shell as usize);
    // SAFETY: as in `on_done`.
    unsafe { send(context, told(status, reason, reason_len, reason_token)) };
}

fn heard(answers: &mpsc::Receiver<Told>) -> Told {
    answers
        .recv_timeout(Duration::from_secs(10))
        .expect("the callback ran")
}

fn not_made(text: &str) -> Told {
    Told {
        status: status::NOT_MADE,
        text: text.to_string(),
    }
}

/// The handle of a stub opened with `message`, or what the open told.
fn open(message: &str) -> Result<*mut AmbossShell, Told> {
    let _one_at_a_time = OPEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (context, answers) = context();
    // SAFETY: `message` is read before the call returns.
    unsafe {
        amboss_shell_open(
            message.as_ptr(),
            message.len(),
            std::ptr::null(),
            0,
            context,
            Some(on_opened),
        )
    };
    let told = heard(&answers);
    let shell = OPENED.lock().expect("opened").take();
    match (told.status, shell) {
        (status::ANSWERED, Some(shell)) => Ok(shell as *mut AmbossShell),
        _ => Err(told),
    }
}

/// The tests open one at a time: `OPENED` holds one handle.
static OPEN: Mutex<()> = Mutex::new(());

fn no_error() -> HandedBytes {
    HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    }
}

// Scenario: an open that panics is a failed open: the shell hears FAILED
// with the answer the app writes for it, holding the panic's message; no
// panic reaches the shell.
#[test]
fn a_panicking_open_is_a_failed_open() {
    assert_eq!(
        open("panic").expect_err("not open"),
        Told {
            status: status::FAILED,
            text: "an open answer: the open panicked".to_string(),
        }
    );
}

// Scenario: the app's answer for a panicked open panics too: the open is
// told "not made" with that panic's message.
#[test]
fn a_panicking_answer_of_a_panicked_open_is_not_made() {
    assert_eq!(
        open("panic twice").expect_err("not open"),
        not_made("panicked: the failed answer panicked")
    );
}

// Scenario: a start that panics returns "not made" and writes the reason;
// a flush that panics answers "not made" through its callback.
#[test]
fn a_panicking_lifecycle_call_is_not_made() {
    let shell = open("stub").expect("open");
    let mut error = no_error();
    // SAFETY: a live handle; `error` is writable.
    let status = unsafe { amboss_shell_start(shell, &mut error) };
    // SAFETY: the reason the call wrote, the shell's.
    let reason = unsafe { told(status, error.ptr, error.len, error.token) };
    assert_eq!(reason, not_made("panicked: the start panicked"));

    let (context, answers) = context();
    // SAFETY: a live handle.
    unsafe { amboss_shell_background(shell, context, Some(on_done)) };
    assert_eq!(heard(&answers), not_made("panicked: the flush panicked"));
    // SAFETY: the handle `open` answered, given back once.
    unsafe { amboss_shell_free(shell) };
}

// Scenario: an emit whose receive panics is answered "not made" before it
// returns; an emit whose answer the runtime drops unanswered is answered
// "not made" too – the shell is never left waiting.
#[test]
fn an_emit_that_panics_or_is_dropped_unanswered_is_not_made() {
    let shell = open("stub").expect("open");
    for (event, reason) in [
        (&[0u8][..], "panicked: the receive panicked"),
        (&[1u8][..], "the runtime dropped the answer unanswered"),
    ] {
        let (context, answers) = context();
        // SAFETY: a live handle; `event` read before the call returns.
        unsafe { amboss_shell_emit(shell, event.as_ptr(), event.len(), context, Some(on_done)) };
        assert_eq!(answers.try_recv().expect("told at once"), not_made(reason));
    }
    // SAFETY: the handle `open` answered, given back once.
    unsafe { amboss_shell_free(shell) };
}

// Scenario: a pull and a query that panic are answered "not made" from
// their threads; a pull that does not panic answers.
#[test]
fn a_panicking_pull_or_query_is_not_made() {
    let shell = open("stub").expect("open");
    for (kind, told) in [
        (0u16, not_made("panicked: the pull panicked")),
        (
            1,
            Told {
                status: status::UNCHANGED,
                text: String::new(),
            },
        ),
    ] {
        let (context, answers) = context();
        // SAFETY: a live handle; no arguments.
        unsafe {
            amboss_shell_pull(
                shell,
                kind,
                std::ptr::null(),
                0,
                false,
                0,
                0,
                context,
                Some(on_pulled),
            )
        };
        assert_eq!(heard(&answers), told);
    }
    let (context, answers) = context();
    // SAFETY: a live handle; no bytes.
    unsafe { amboss_shell_query(shell, std::ptr::null(), 0, context, Some(on_done)) };
    assert_eq!(heard(&answers), not_made("panicked: the query panicked"));
    // SAFETY: the handle `open` answered, given back once.
    unsafe { amboss_shell_free(shell) };
}

static UNHANDLED: Mutex<Vec<String>> = Mutex::new(Vec::new());

unsafe extern "C" fn on_unhandled(
    _context: *mut c_void,
    message: *const u8,
    len: usize,
    token: *mut c_void,
) {
    // SAFETY: the transport's contract: the message is the shell's.
    let told = unsafe { told(status::ANSWERED, message, len, token) };
    UNHANDLED.lock().expect("unhandled").push(told.text);
}

// Scenario: an unhandled error reaches the listener as text the shell owns
// and gives back; a listener without a stale callback hears no notice and
// is no error.
#[test]
fn an_unhandled_error_reaches_the_listener_as_text() {
    let shell = open("stub").expect("open");
    let mut error = no_error();
    // SAFETY: a live handle; the callbacks take any context.
    let status = unsafe {
        amboss_shell_listen(
            shell,
            std::ptr::null_mut(),
            None,
            Some(on_unhandled),
            None,
            &mut error,
        )
    };
    assert_eq!(status, status::ANSWERED);
    assert_eq!(
        *UNHANDLED.lock().expect("unhandled"),
        ["a job failed: the disk is gone"]
    );
    // SAFETY: the handle `open` answered, given back once.
    unsafe { amboss_shell_free(shell) };
}

static RELEASED: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn on_release(_context: *mut c_void) {
    RELEASED.fetch_add(1, Ordering::SeqCst);
}

// Scenario: a listen on a null handle is "not made", and its context is
// released all the same – once, before the call returns – so the shell
// lets go of it in `release` only.
#[test]
fn a_refused_listen_releases_its_context() {
    let mut error = no_error();
    // SAFETY: a null handle is refused; `error` is writable.
    let status = unsafe {
        amboss_shell_listen(
            std::ptr::null(),
            std::ptr::null_mut(),
            None,
            None,
            Some(on_release),
            &mut error,
        )
    };
    // SAFETY: the reason the call wrote, the shell's.
    let reason = unsafe { told(status, error.ptr, error.len, error.token) };
    assert_eq!(reason, not_made("no runtime: the handle is null"));
    assert_eq!(RELEASED.load(Ordering::SeqCst), 1);
}

// Scenario: a call given no callback is no crash: nothing is told, and the
// handle still works after.
#[test]
fn a_call_without_a_callback_tells_nothing() {
    let shell = open("stub").expect("open");
    // SAFETY: a live handle, no callbacks.
    unsafe {
        amboss_shell_emit(shell, [1u8].as_ptr(), 1, std::ptr::null_mut(), None);
        amboss_shell_pull(
            shell,
            1,
            std::ptr::null(),
            0,
            false,
            0,
            0,
            std::ptr::null_mut(),
            None,
        );
        amboss_shell_query(shell, std::ptr::null(), 0, std::ptr::null_mut(), None);
        amboss_shell_background(shell, std::ptr::null_mut(), None);
        amboss_shell_open(
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            None,
        );
    }
    // SAFETY: a live handle; `error` is writable.
    assert_eq!(
        unsafe { amboss_shell_resume(shell, &mut no_error()) },
        status::ANSWERED
    );
    // SAFETY: the handle `open` answered, given back once.
    unsafe { amboss_shell_free(shell) };
}
