//! Leaving the foreground and coming back, through the C ABI: the leave and
//! the return are heard in the order the shell told them, and the save
//! holds what was emitted before it. On a stub runtime that counts as away
//! as an app's does, every thread held at a gate of the test's, so nothing
//! waits for a clock.

use std::ffi::c_void;
use std::future::Future;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::task::{Poll, Waker};
use std::time::Duration;

use amboss_shell_ffi::c_abi::{self, AmbossShell, HandedBytes};
use amboss_shell_ffi::{
    BytesRuntime, EmitRefusal, Pulled, RuntimeListener, ShellBytes, ShellOpening, ViewDigest,
    amboss_shell_bytes_free, status,
};

// ---------------------------------------------------------------------------
// The stub: an app's runtime as its bridge reaches it.

/// A gate a thread waits at until the test opens it, telling that it waits.
#[derive(Default)]
struct Gate {
    state: Mutex<(bool, bool)>,
    changed: Condvar,
}

impl Gate {
    fn wait(&self) {
        let mut state = locked(&self.state);
        state.0 = true;
        self.changed.notify_all();
        while !state.1 {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn open(&self) {
        locked(&self.state).1 = true;
        self.changed.notify_all();
    }

    /// Until a thread waits here.
    fn reached(&self) {
        let mut state = locked(&self.state);
        while !state.0 {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How the stub's app is, as a test sees it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct App {
    away: bool,
    paused: bool,
    /// The events received, in their order.
    received: Vec<u8>,
    /// Those whose change is made.
    changed: Vec<u8>,
    /// What the last save wrote: the changes made until then.
    saved: Vec<u8>,
    saves: usize,
}

/// A change that is not made until the test says so.
type Held = (u8, Arc<Mutex<(bool, Option<Waker>)>>);

/// What the runtime shares with its test.
#[derive(Default)]
struct Outside {
    app: Mutex<App>,
    held: Mutex<Vec<Held>>,
    /// Where a save – or a background – waits before it does anything: its
    /// thread not scheduled yet.
    save_held: Mutex<Option<Arc<Gate>>>,
    leave_panics: Mutex<bool>,
}

impl Outside {
    fn app(&self) -> App {
        locked(&self.app).clone()
    }

    fn hold_the_save(&self) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        *locked(&self.save_held) = Some(Arc::clone(&gate));
        gate
    }

    fn wait_where_held(&self) {
        let gate = locked(&self.save_held).clone();
        if let Some(gate) = gate {
            gate.wait();
        }
    }

    /// Makes the change of the held event and answers it.
    fn make_change(&self, event: u8) {
        let (_, held) = locked(&self.held)
            .iter()
            .find(|(number, _)| *number == event)
            .expect("the event is held")
            .clone();
        locked(&self.app).changed.push(event);
        let waker = {
            let mut held = locked(&held);
            held.0 = true;
            held.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn write(&self, app: &mut App) {
        app.saved = app.changed.clone();
        app.saves += 1;
    }

    fn receive(
        &self,
        event_bytes: &[u8],
    ) -> impl Future<Output = Result<(), EmitRefusal>> + Send + 'static {
        let event = event_bytes.first().copied().unwrap_or_default();
        let held: Arc<Mutex<(bool, Option<Waker>)>> = Arc::default();
        {
            let mut app = locked(&self.app);
            app.received.push(event);
            if event < HELD {
                app.changed.push(event);
                locked(&held).0 = true;
            } else {
                locked(&self.held).push((event, Arc::clone(&held)));
            }
        }
        std::future::poll_fn(move |context| {
            let mut held = locked(&held);
            if held.0 {
                Poll::Ready(Ok(()))
            } else {
                held.1 = Some(context.waker().clone());
                Poll::Pending
            }
        })
    }
}

/// An event from here on is held: its change is made when the test says
/// so; any other's is made as it is received.
const HELD: u8 = 100;

/// The runtimes opened, each test's by the name it opened it with.
static OPENED: Mutex<Vec<(Vec<u8>, Arc<Outside>)>> = Mutex::new(Vec::new());

fn opened(message: &[u8]) -> Arc<Outside> {
    let outside: Arc<Outside> = Arc::default();
    locked(&OPENED).push((message.to_vec(), Arc::clone(&outside)));
    outside
}

/// A bridge moved to the two calls.
pub struct Moved(Arc<Outside>);

impl BytesRuntime for Moved {
    fn open(message: &[u8], _views: &[u8]) -> ShellOpening<Self> {
        ShellOpening::Opened {
            runtime: Self(opened(message)),
            answer: Vec::new(),
        }
    }

    fn panicked_open(message: &str) -> Vec<u8> {
        message.as_bytes().to_vec()
    }

    fn listen(&self, _listener: Arc<dyn RuntimeListener>) {}

    fn start(&self) {}

    fn resume(&self) {
        let mut app = locked(&self.0.app);
        app.away = false;
        app.paused = false;
    }

    fn leave(&self) {
        if *locked(&self.0.leave_panics) {
            panic!("the leave panicked");
        }
        locked(&self.0.app).away = true;
    }

    fn save(&self) {
        self.0.wait_where_held();
        let mut app = locked(&self.0.app);
        app.paused = app.away;
        self.0.write(&mut app);
    }

    fn receive_event(
        &self,
        event_bytes: &[u8],
    ) -> impl Future<Output = Result<(), EmitRefusal>> + Send + 'static {
        self.0.receive(event_bytes)
    }

    fn pull(&self, _: u16, _: &[u8], _: Option<ViewDigest>) -> Result<Pulled, ShellBytes> {
        Ok(Pulled::Unchanged)
    }

    fn query(&self, _: &[u8]) -> Result<ShellBytes, ShellBytes> {
        panic!("no test asks a query");
    }
}

/// A bridge not moved: its leave is in its `background`.
pub struct NotMoved(Arc<Outside>);

impl BytesRuntime for NotMoved {
    fn open(message: &[u8], _views: &[u8]) -> ShellOpening<Self> {
        ShellOpening::Opened {
            runtime: Self(opened(message)),
            answer: Vec::new(),
        }
    }

    fn panicked_open(message: &str) -> Vec<u8> {
        message.as_bytes().to_vec()
    }

    fn listen(&self, _listener: Arc<dyn RuntimeListener>) {}

    fn start(&self) {}

    fn resume(&self) {
        let mut app = locked(&self.0.app);
        app.away = false;
        app.paused = false;
    }

    fn background(&self) {
        self.0.wait_where_held();
        let mut app = locked(&self.0.app);
        app.away = true;
        app.paused = true;
        self.0.write(&mut app);
    }

    fn receive_event(
        &self,
        event_bytes: &[u8],
    ) -> impl Future<Output = Result<(), EmitRefusal>> + Send + 'static {
        self.0.receive(event_bytes)
    }

    fn pull(&self, _: u16, _: &[u8], _: Option<ViewDigest>) -> Result<Pulled, ShellBytes> {
        Ok(Pulled::Unchanged)
    }

    fn query(&self, _: &[u8]) -> Result<ShellBytes, ShellBytes> {
        panic!("no test asks a query");
    }
}

// The exported calls are the moved bridge's; those of the other are called
// as the macro exports them.
amboss_shell_ffi::export_shell!(Moved);

// ---------------------------------------------------------------------------
// The shell: the C calls and their callbacks.

/// A call answered: its status, the reason as text, the thread it was told
/// on.
#[derive(Debug, PartialEq, Eq)]
struct Told {
    status: i32,
    text: String,
    thread: Option<String>,
}

type Sender = mpsc::Sender<(Told, usize)>;

/// # Safety
///
/// `context` is one [`asked`] made, taken back once; `len` bytes at
/// `bytes`, the shell's until `token` is given back.
unsafe fn tell(
    context: *mut c_void,
    status: i32,
    shell: usize,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
) {
    let text = if len == 0 {
        String::new()
    } else {
        // SAFETY: the caller's contract.
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(bytes, len) }).into_owned()
    };
    // SAFETY: the token handed with the bytes, given back once.
    unsafe { amboss_shell_bytes_free(token) };
    // SAFETY: the caller's contract.
    let sender = unsafe { Box::from_raw(context.cast::<Sender>()) };
    let thread = std::thread::current().name().map(str::to_string);
    let _ = sender.send((
        Told {
            status,
            text,
            thread,
        },
        shell,
    ));
}

unsafe extern "C" fn on_opened(
    context: *mut c_void,
    status: i32,
    shell: *mut AmbossShell,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
) {
    // SAFETY: the transport's contract: the bytes are the shell's, the
    // context the call's, told once.
    unsafe { tell(context, status, shell as usize, bytes, len, token) };
}

unsafe extern "C" fn on_done(
    context: *mut c_void,
    status: i32,
    bytes: *const u8,
    len: usize,
    token: *mut c_void,
) {
    // SAFETY: as in `on_opened`.
    unsafe { tell(context, status, 0, bytes, len, token) };
}

/// The answer of a call under way.
struct Asked(mpsc::Receiver<(Told, usize)>);

impl Asked {
    fn heard(&self) -> (Told, usize) {
        self.0
            .recv_timeout(Duration::from_secs(60))
            .expect("the callback ran")
    }

    fn answered(&self) {
        let (told, _) = self.heard();
        assert_eq!(told.status, status::ANSWERED, "{told:?}");
    }

    fn unheard(&self) -> bool {
        matches!(self.0.try_recv(), Err(mpsc::TryRecvError::Empty))
    }
}

/// What a call needs to answer.
fn asked(call: impl FnOnce(*mut c_void)) -> Asked {
    let (sender, receiver) = mpsc::channel();
    let sender: Sender = sender;
    call(Box::into_raw(Box::new(sender)).cast());
    Asked(receiver)
}

/// The handle of a runtime opened under `name` by `open`, and its outside.
fn opened_as(
    name: &str,
    open: impl FnOnce(*const u8, usize, *mut c_void),
) -> (*mut AmbossShell, Arc<Outside>) {
    let (told, shell) = asked(|context| open(name.as_ptr(), name.len(), context)).heard();
    assert_eq!(told.status, status::ANSWERED);
    let outside = locked(&OPENED)
        .iter()
        .find(|(opened, _)| opened == name.as_bytes())
        .map(|(_, outside)| Arc::clone(outside))
        .expect("the runtime opened under the name");
    (shell as *mut AmbossShell, outside)
}

/// The moved bridge's shell, by the exported functions.
struct Shell {
    handle: *mut AmbossShell,
    outside: Arc<Outside>,
}

impl Shell {
    fn open(name: &str) -> Self {
        let (handle, outside) = opened_as(name, |message, len, context| {
            // SAFETY: the message is read before the call returns;
            // `on_opened` takes the context on any thread.
            unsafe {
                amboss_shell_open(message, len, std::ptr::null(), 0, context, Some(on_opened));
            }
        });
        Self { handle, outside }
    }

    fn app(&self) -> App {
        self.outside.app()
    }

    fn resume(&self) {
        // SAFETY: a live handle; no error is asked for.
        let status = unsafe { amboss_shell_resume(self.handle, std::ptr::null_mut()) };
        assert_eq!(status, status::ANSWERED);
    }

    fn leave(&self) {
        // SAFETY: as above.
        let status = unsafe { amboss_shell_leave(self.handle, std::ptr::null_mut()) };
        assert_eq!(status, status::ANSWERED);
    }

    fn save(&self) -> Asked {
        // SAFETY: a live handle; `on_done` takes the context on any thread.
        asked(|context| unsafe { amboss_shell_save(self.handle, context, Some(on_done)) })
    }

    fn background(&self) -> Asked {
        // SAFETY: as above.
        asked(|context| unsafe { amboss_shell_background(self.handle, context, Some(on_done)) })
    }

    fn emit(&self, event: u8) -> Asked {
        // SAFETY: as above; the event is read before the call returns.
        asked(|context| unsafe {
            amboss_shell_emit(self.handle, &event, 1, context, Some(on_done));
        })
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        // SAFETY: the handle, given back once.
        unsafe { amboss_shell_free(self.handle) };
    }
}

// ---------------------------------------------------------------------------

// Scenario: the user leaves, the shell tells it at once; the edits it had
// queued are still to be emitted as the user comes back, the return told
// the moment it happens; then the shell saves. The app is in the
// foreground – nothing paused – and the edits are saved.
#[test]
fn a_return_told_before_the_save_stays_the_last_word() {
    let shell = Shell::open("a return before the save");
    shell.leave();
    shell.emit(1).answered();
    shell.resume();
    shell.emit(2).answered();
    shell.save().answered();
    assert_eq!(
        shell.app(),
        App {
            received: vec![1, 2],
            changed: vec![1, 2],
            saved: vec![1, 2],
            saves: 1,
            ..App::default()
        }
    );
}

// Scenario: the user leaves, the shell tells it and saves; the save's
// thread does not run yet as the user comes back. The return is heard after
// the leave, the save – run at last – finds the app in the foreground: it
// writes, and pauses nothing.
#[test]
fn a_return_told_before_the_saves_thread_ran_stays_the_last_word() {
    let shell = Shell::open("a return before the save's thread");
    let gate = shell.outside.hold_the_save();
    shell.leave();
    assert!(shell.app().away, "the leave is heard as it is told");
    let saved = shell.save();
    gate.reached();
    shell.resume();
    assert!(saved.unheard());
    gate.open();
    saved.answered();
    let app = shell.app();
    assert!(!app.away && !app.paused, "{app:?}");
    assert_eq!(app.saves, 1);
}

// Scenario: the same with the one call of a shell not moved, on a bridge
// that moved: the leave is heard before the call returns, so the return
// told after it is the last word.
#[test]
fn the_one_call_tells_the_leave_before_it_returns() {
    let shell = Shell::open("the one call on a moved bridge");
    let gate = shell.outside.hold_the_save();
    let saved = shell.background();
    assert!(
        shell.app().away,
        "the leave is heard before the call returns"
    );
    gate.reached();
    shell.resume();
    gate.open();
    saved.answered();
    let app = shell.app();
    assert!(!app.away && !app.paused, "{app:?}");
    assert_eq!(app.saves, 1);
}

// Scenario: the user leaves and stays away: the save pauses what the leave
// is to pause, a second leave changes nothing, the return ends it.
#[test]
fn a_leave_not_followed_by_a_return_pauses() {
    let shell = Shell::open("a leave alone");
    shell.leave();
    assert!(!shell.app().paused, "the leave alone pauses nothing");
    shell.leave();
    let (told, _) = shell.save().heard();
    assert_eq!(told.status, status::ANSWERED);
    assert_eq!(told.thread.as_deref(), Some("amboss-save"));
    let app = shell.app();
    assert!(app.away && app.paused, "{app:?}");
    shell.resume();
    let app = shell.app();
    assert!(!app.away && !app.paused, "{app:?}");
}

// Scenario: an edit is emitted as the user leaves, its change not made yet
// – the models busy –, then the shell saves without awaiting the answer.
// The save waits for the change and holds it. An edit emitted after the
// save was asked, its change held too, is not waited for.
#[test]
fn a_save_holds_the_edits_emitted_before_it() {
    let shell = Shell::open("edits before the save");
    let edit = shell.emit(HELD);
    shell.leave();
    let saved = shell.save();
    let later = shell.emit(HELD + 1);
    assert_eq!(
        shell.app().saves,
        0,
        "the change of the edit before is not made"
    );
    shell.outside.make_change(HELD);
    edit.answered();
    saved.answered();
    let app = shell.app();
    assert_eq!(app.saved, [HELD]);
    assert_eq!(app.received, [HELD, HELD + 1]);
    assert!(later.unheard());
    shell.outside.make_change(HELD + 1);
    later.answered();
}

// Scenario: edits the shell had queued are emitted between the leave and
// the save, the app away: each is received, changes the app and is saved;
// none is refused.
#[test]
fn an_edit_emitted_between_the_leave_and_the_save_is_saved() {
    let shell = Shell::open("edits between the leave and the save");
    shell.emit(1).answered();
    shell.leave();
    let queued: Vec<Asked> = [2, HELD, 3]
        .into_iter()
        .map(|event| shell.emit(event))
        .collect();
    let saved = shell.save();
    shell.outside.make_change(HELD);
    for edit in &queued {
        edit.answered();
    }
    saved.answered();
    let app = shell.app();
    assert_eq!(app.received, [1, 2, HELD, 3]);
    assert_eq!(app.saved, [1, 2, 3, HELD]);
    assert!(app.away && app.paused, "{app:?}");
}

// Scenario: the one call of a shell not moved waits for no event: as it
// did, the edit whose change is not made is not in it.
#[test]
fn the_one_call_waits_for_no_event() {
    let shell = Shell::open("the one call beside an open edit");
    let edit = shell.emit(HELD);
    shell.background().answered();
    let app = shell.app();
    assert!(app.saved.is_empty() && app.saves == 1, "{app:?}");
    shell.outside.make_change(HELD);
    edit.answered();
}

// Scenario: the leave panics: told "not made"; the save after it writes all
// the same, and so does the one call, which says why its leave was not
// made. A null handle is no runtime's: each call says so, and the save's
// callback runs.
#[test]
fn a_leave_that_panics_keeps_nothing_from_the_save() {
    let shell = Shell::open("a leave that panics");
    *locked(&shell.outside.leave_panics) = true;
    let mut error = HandedBytes {
        ptr: std::ptr::null(),
        len: 0,
        token: std::ptr::null_mut(),
    };
    // SAFETY: a live handle; `error` is writable.
    let left = unsafe { amboss_shell_leave(shell.handle, &mut error) };
    assert_eq!(left, status::NOT_MADE);
    // SAFETY: `len` bytes at `ptr`, the test's until it gives the token
    // back.
    let reason = unsafe { std::slice::from_raw_parts(error.ptr, error.len) };
    assert_eq!(reason, b"panicked: the leave panicked");
    // SAFETY: the token handed with them, given back once.
    unsafe { amboss_shell_bytes_free(error.token) };
    shell.emit(1).answered();
    shell.save().answered();
    assert_eq!(shell.app().saved, [1]);

    shell.emit(2).answered();
    let (told, _) = shell.background().heard();
    assert_eq!(told.status, status::NOT_MADE);
    assert_eq!(told.text, "panicked: the leave panicked");
    assert_eq!(shell.app().saved, [1, 2]);

    // SAFETY: a null handle is refused.
    let left = unsafe { amboss_shell_leave(std::ptr::null(), std::ptr::null_mut()) };
    assert_eq!(left, status::NOT_MADE);
    let saved =
        // SAFETY: as above; `on_done` takes the context on any thread.
        asked(|context| unsafe { amboss_shell_save(std::ptr::null(), context, Some(on_done)) });
    assert_eq!(saved.heard().0.text, "no runtime: the handle is null");
}

// Scenario: a bridge not moved, under a shell that moved and under one that
// did not: the leave answers and changes nothing, the save – or the one
// call – is its `background`, which leaves and saves as before.
#[test]
fn a_bridge_not_moved_does_what_it_did() {
    let (handle, outside) = opened_as("a bridge not moved", |message, len, context| {
        // SAFETY: as in `Shell::open`.
        unsafe {
            c_abi::open::<NotMoved>(message, len, std::ptr::null(), 0, context, Some(on_opened));
        }
    });
    // SAFETY, of each call here: a live handle, `on_done` takes the context
    // on any thread.
    let save =
        || asked(|context| unsafe { c_abi::save::<NotMoved>(handle, context, Some(on_done)) });
    let background = || {
        asked(|context| unsafe { c_abi::background::<NotMoved>(handle, context, Some(on_done)) })
    };

    // SAFETY: a live handle.
    let left = unsafe { c_abi::leave::<NotMoved>(handle, std::ptr::null_mut()) };
    assert_eq!(left, status::ANSWERED);
    assert_eq!(outside.app(), App::default());
    save().answered();
    let app = outside.app();
    assert!(app.away && app.paused && app.saves == 1, "{app:?}");

    // SAFETY: a live handle.
    unsafe { c_abi::resume::<NotMoved>(handle, std::ptr::null_mut()) };
    let (told, _) = background().heard();
    assert_eq!(told.thread.as_deref(), Some("amboss-background"));
    let app = outside.app();
    assert!(app.away && app.paused && app.saves == 2, "{app:?}");
    // SAFETY: the handle, given back once.
    unsafe { c_abi::free::<NotMoved>(handle) };
}
