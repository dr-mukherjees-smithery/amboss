# amboss_shell_ffi – the shells' byte transport

How a shell that is not Rust – Swift, Dart, Kotlin – emits events, pulls
views, asks queries and hears stale notices, without a binding generator:
the app's runtime speaks bytes (`amboss_runtime`'s byte API – the schema's
`EventMessage`, `QueryMessage`, `ViewArgs_<View>`, `View_<View>`,
`ErrorMessage`, `PhraseMessage`, the `OpenMessage` the app is opened
with and the `OpenAnswer` the open is answered with), and this crate
carries them across. It is
generic: written once here, instantiated by an app's bridge crate with one
macro call.

| Caller | Through | Library here |
|---|---|---|
| Swift (iOS, macOS) | the C ABI | `swift/` – the SwiftPM package `AmbossShell` |
| Dart on iOS and Android | the C ABI, through `dart:ffi` | none: the Dart shell binds `amboss_shell.h` |
| Kotlin (Android) | the JNI entries (feature `android`) | `androidlib/` – `ch.smithery.amboss.shell` |

## In an app

The app's bridge crate (a `staticlib` for Apple, a `cdylib` for Android)
implements `BytesRuntime` over its shell runtime and exports it:

```rust
pub struct MyRuntime { /* the app's Runtime<AppCore, …>, its listener */ }

impl amboss_shell_ffi::BytesRuntime for MyRuntime {
    fn open(message: &[u8], views: &[u8]) -> ShellOpening<Self> { … } // open_from_flat(message), migrate, load, activate, open_answer(views)
    fn panicked_open(message: &str) -> Vec<u8> { failed_open_answer::<AppCore>(amboss_runtime::panicked(message)) }
    fn listen(&self, listener: Arc<dyn RuntimeListener>) { … }   // the publisher tells it each step's kinds
    fn start(&self) { … }
    fn resume(&self) { … }
    fn leave(&self) { … }                                        // notes that the app is away, nothing more
    fn save(&self) { … }                                         // returns once everything pending is written
    fn receive_event(&self, event_bytes: &[u8]) -> impl Future<Output = Result<(), EmitRefusal>> + Send + 'static { … }
    fn pull(&self, kind: u16, args: &[u8], held: Option<ViewDigest>) -> Result<Pulled, ShellBytes> { … }
    fn query(&self, query: &[u8]) -> Result<ShellBytes, ShellBytes> { … }

    // The generated dispatcher, which every app has: one without shell functions (`#[amboss::shell_fn]`)
    // answers every kind as no function's. The default, not handing on, answers "not made".
    fn call<T>(kind: u16, args: &[u8], take: impl FnOnce(&[u8]) -> T) -> Result<T, CallRefusal> {
        call_shell_fn_with(kind, args, /* &the capabilities its functions take, */ take)
            .map_err(|error| CallRefusal::Failed(error.to_flat()))
    }
}

amboss_shell_ffi::export_shell!(MyRuntime);
```

A shell emits an event (`amboss_shell_emit`, the packages' `emit`); the
bridge's `receive_event` hands it to the runtime, which receives it –
decodes it and numbers it on its order key – before it returns
(`Runtime::receive_event`), and hands back a future of its command's change
(`Runtime::call_command`; the outcome processed after it,
`Runtime::process_outcome`); the transport polls it from the waker (no
executor thread of its own), so the future may complete on whichever
thread made the change. An event the core cannot read – bytes that are
no message, an argument a `validated` type's function refused – is
refused at once with the error itself, the function's error in its
`refusal` ([A refused argument is worded as its command's
refusal](../../README.md#a-refused-argument-is-worded-as-its-commands-refusal)),
so the bridge words it as it words a change's. A refusal the user can
answer is `EmitRefusal::Refused(phrase bytes)`, any other
`Failed(error bytes)`:
an `ErrorMessage`, the error and its display text (`message`), which a
shell shows or logs.
`tests/c_abi.rs` holds a whole bridge over a generated fixture app.

An app that marks a type `#[amboss::worded]` – a value a view holds that
a shell shows in words – hands its phrasing with the capabilities: the
generated `Phrasing`, a method per worded type writing its phrase, the
last argument of `AppCapabilitiesImpl::new`. `pull` hands on to
`Runtime::pull_view`, which writes the view with it: the bytes hold the
phrase (the union `CorePhrase`), never the core's value. Nothing else of
the transport changes – the shell reads the phrase from its typed layer.
A bridge that hands none does not compile.

The runtime logs every event with its arguments: a type that holds a
secret is marked `#[amboss::withheld]`, so a log's line and a typed
layer's value show its name and "withheld"
([a withheld type](../../README.md#a-withheld-type-is-printed-as-its-name)).
Its bytes cross whole.

`export_shell!` exports the C ABI below on every target and, with feature
`android`, the JNI entries of `NativeShell`. `amboss_shell_bytes_free`,
`amboss_shell_set_aside`, `amboss_shell_delete_at_next_open` and their JNI
entries (`NativeShell.freeBytes`, `NativeShell.setAside`,
`NativeShell.deleteAtNextOpen`) are this crate's own exports, once per app.

### The open message

What a shell opens the app with is the app's to say – the database's path,
and whatever else its start needs from the platform (a folder the user
picked, a first title worded in the user's language). The app marks one
type of its core crate `#[amboss::shell_open]`, beside its models:

```rust
#[amboss::shell_open]
pub struct Open {
    pub db_path: String,
}
```

`generate_core_api` finds it by the mark, as it finds a view; the schema
roots it in `OpenMessage { open }`, and every typed layer writes it like a
command: Dart `ShellOpen.message(open: OpenT(dbPath: …))` (a `Uint8List`),
Swift `ShellOpen.message(open: Open(dbPath: …))` (`[UInt8]`), Kotlin
`ShellOpen.message(Open(dbPath = …))` (a `ByteArray`), Rust
`shell_open::message(Open { db_path: … })`. The shell hands those bytes to
the open call; the bridge's `open` reads them back with the generated
`open_from_flat` (`runtime_api::open_from_flat`, re-exported through the
app's wiring) before any runtime exists, and answers the open
([below](#the-opens-answer)):

```rust
fn open(message: &[u8], views: &[u8]) -> ShellOpening<Self> {
    let loaded = runtime_api::open_from_flat(message)
        .map_err(OpenFailed::shell_mistake)
        .and_then(|open| {
            let store = SqlitePersistence::with_reserve(&open.db_path, reserve_size())
                .map_err(|error| amboss_runtime::store_failed(&error))?;
            LoadedRuntime::new(RuntimeConfig::new(migrate), capabilities(store))
        });
    let (runtime, start) = match loaded {
        Ok(loaded) => loaded.activate(),
        Err(failed) => return ShellOpening::Failed { answer: failed_open_answer::<AppCore>(failed) },
    };
    match runtime.open_answer(views) {
        Ok(answer) => ShellOpening::Opened { runtime: Self::new(runtime, start), answer },
        Err(answer) => ShellOpening::Failed { answer },
    }
}

// The app's migrations, by refinery (`amboss_runtime`'s feature `refinery`):
// why they did not run is the open's reason.
fn migrate(connection: &mut rusqlite::Connection) -> Result<(), MigrationFailure> {
    amboss_runtime::run_refinery(&embedded::migrations::runner(), connection)
}
```

Its values cross as a command's arguments do: a type marked
`#[amboss::validated(by = …)]` is built by that function, a contract's type
(a capability's folder choice) by its fields. Bytes that are no
`OpenMessage` are `ProcessingError::Malformed`, a value its function refuses
`RefusedArgument` named at `OpenMessage.open`; either fails the open, as a
state that does not load does: the shell is answered "failed", with the
error and its text. The type stays in the core crate, though only the
bridge reads it: one scan and one schema hold every type that crosses, a
core type keeps its validation, and declaring data does no IO.

### The open's answer

The open is answered with the bytes of an `OpenAnswer`, either way:

```
table OpenAnswer { constants: <the app's constants>; outcome: OpenOutcome; }
union OpenOutcome { OpenOutcome_Opened, OpenOutcome_Failed }
table OpenOutcome_Opened { views: [OpenedView]; }
table OpenedView { kind: ushort; args_digest: [ubyte]; bytes: [ubyte]; digest: [ubyte]; }
table OpenOutcome_Failed { error: ProcessingError; message: string; reason: OpenFailure; may_open_again: bool; }
enum OpenFailure : ubyte { StorageFull, NoAccess, Unreadable, NewerVersion, ShellMistake, Panicked, Other }
```

- **The app's constants** – what every shell takes from the core before
  it shows anything: a palette, a margin, a format. The app marks one
  pure function of a model-free sub-crate of its core
  `#[amboss::shell_start]`; its return type joins the schema, and the
  generated `open_answer_to_flat` calls it for every answer – a failed
  open's too, so a shell can show the failure in the app's colours. The
  mark holds the function to a shell function's rules (`pub`, not
  `async`, `unsafe`, generic or a method, no `&mut`, no `static`,
  `thread_local`, `rand`, `SystemTime` or `Instant` in its body, only in
  a sub-crate that holds no model) and to its own: no parameters, no
  `Result` – a constant cannot fail –, a struct or an enum named by its
  path. An app without the mark has an `OpenAnswer` without a
  `constants` field; two marks are refused, naming both files.
- **The first views.** The shell names the views it shows first –
  `OpenViews { views: [OpenView { kind, args }] }`, written by the typed
  layer's `ShellOpen.views(views:)` beside `ShellOpen.message`, each view
  as a pull names it: its `ViewKind` and the bytes of its
  `ViewArgs_<View>` (none for a view without parameters). Right after the
  state is loaded the runtime pulls each, as a pull with no digest held
  (`Runtime::open_answer`), and answers them in the order named: the
  bytes and their digest – the 16 bytes of XXH3-128, big-endian, the same
  digest a later pull holds –, and the digest of the arguments for a
  view that has them. The shell's `PulledView`s start from them, not
  stale: the first screen shows without waiting for a pull. Naming no
  views is an empty list; a view the runtime cannot pull (a kind no view
  has, arguments it cannot read) fails the open.
- **A failed open** – the message unreadable or refused, the state not
  loaded, a view not pulled, the open panicked – is answered `FAILED` with
  no handle and `OpenOutcome_Failed`, beside the constants: why
  (`reason`, [below](#why-an-open-failed)), whether opening again may
  work (`may_open_again`, the reason's – no shell guesses it), the
  `ProcessingError` and its display text (`message`, what a user copies to
  report): a store, a load, the migrations or a panic fail with
  `NotOpened { reason, error }` – "The app did not open (`<reason>`):
  `<what failed>`" –, the shell's mistakes with the error that names it
  (`Malformed`, `RefusedArgument`). Only an open
  that was not made at all (a null input, a panic while the failed answer
  was written) is `NOT_MADE` with the reason as text.
- **No stale notice is lost** between the answer and the shell's first
  listen. The answer's views are pulled before the handle reaches the
  shell, and nothing steps the runtime until the shell calls something
  that does work: the bridge's open starts no job and no platform
  events – they start at `start` –, and an emit, `resume`, `leave` and
  `save` are the shell's. `amboss_shell_listen` installs the
  listener before it returns. So a shell that listens right after the
  open – before `start` and its first emit – hears the stale notice of
  every step after the views it was answered with.

#### Why an open failed

`OpenFailure` is `amboss_core::OpenFailure`, a fieldless enum of the
schema that every typed layer reads. What a start-failed screen says for
each is the app's catalog, and which actions it offers – open again, set
the state aside, report – is the app's; Amboss says why, and whether
opening again may work (`OpenFailure::may_open_again`, which the answer
carries as `may_open_again`; the table's last column):

| Reason | What failed | Opening again |
|---|---|---|
| `StorageFull` | SQLite's `SQLITE_FULL`, `SQLITE_IOERR_SHMSIZE`; the file system's `StorageFull`, `QuotaExceeded` | may work, once there is space |
| `NoAccess` | `SQLITE_PERM`, `SQLITE_READONLY`, `SQLITE_BUSY`, `SQLITE_LOCKED`, `SQLITE_CANTOPEN`, `SQLITE_PROTOCOL`, every other `SQLITE_IOERR` (a read, a write, a lock refused – a locked device's data protection among them); the file system's `PermissionDenied`, `ReadOnlyFilesystem`, `ResourceBusy`, `IsADirectory`, `NotADirectory`, `AlreadyExists`, `NotFound` (a folder where the database belongs, a folder the app may not write in) | may work, once the device is unlocked, the file let go, the permission given |
| `Unreadable` | `SQLITE_CORRUPT`, `SQLITE_NOTADB` (a damaged file, a file that is no database); `SQLITE_ERROR`, `SQLITE_CONSTRAINT`, `SQLITE_MISMATCH`, `SQLITE_TOOBIG` and rusqlite's conversions of a value read (a schema or values this build cannot take); migrations that do not apply (refinery: an applied one differs, one is missing below this build's last; `MigrationFailure::not_applicable`) | fails the same way; setting the state aside lets the app start empty |
| `NewerVersion` | the state holds a migration past this build's last (refinery's `MissingVersion` of an applied migration; `MigrationFailure::newer_version`) | fails until the app is updated – setting aside loses, for this build, what the newer one kept |
| `ShellMistake` | the open message is no `OpenMessage` or a value in it refused; a view named at the open cannot be pulled | fails the same way: a bug of the shell |
| `Panicked` | the open panicked | fails the same way: a bug |
| `Other` | any other: SQLite's `SQLITE_NOMEM`, `SQLITE_INTERRUPT`, `SQLITE_MISUSE`, a code SQLite adds; another file system error | may work |

The bridge reads it off what failed: `amboss_runtime::store_failed(&error)`
for a store that did not open (`SqlitePersistence::new`'s error);
`LoadedRuntime::new` fails with an `OpenFailed { reason, error }` itself –
its store, its load, and its migrations, which say why they did not run
(`Migrate` returns a `MigrationFailure`: `run_refinery` with the feature
`refinery`, else `MigrationFailure::from(rusqlite::Error)`, `newer_version`,
`not_applicable`); `OpenFailed::shell_mistake` for an `open_from_flat`
error; `BytesRuntime::panicked_open` writes the answer of a panicked open,
which the transport catches. Every text keeps what SQLite, the file system
or refinery said.

#### Setting the state aside

For a state that does not open – `Unreadable`, `NewerVersion`, or the
user's "start fresh" – the app may set it aside: the database and the
files beside it (`-journal`, `-wal`, `-shm`, `-reserve`, those that are
there) are renamed to `<name>.set-aside-<YYYYMMDDThhmmssZ>` beside it –
`.2`, `.3` … after it where a file of that name lies already –, nothing
deleted, nothing overwritten. The next open at the path starts empty; the
set-aside database opens as the old state, its log with it. The time is
the caller's (a platform's clock, the clock capability's `now_ms`): the
store reads no clock. No runtime is needed and none may be open on the
state – the failed open closed its store. Only this process is kept from
taking the same name meanwhile.

| Layer | Sets aside with | Fails with |
|---|---|---|
| Rust (a bridge of its own) | `amboss_persistence::set_aside_state(path, at_ms)` → `SetAside { path }` | `NotSetAside`: `NoState`, `NoFreeName`, `NotRenamed` (the renames before it undone; `left` what was not renamed back) |
| C ABI (Dart, Swift) | `amboss_shell_set_aside(db_path, len, at_ms, &out)` → `ANSWERED`, the path in `out` | a status per kind, the text in `out`: `NO_STATE` (32), `NO_FREE_NAME` (33), `NOT_RENAMED` (34); `NOT_MADE` (a path that is no UTF-8 or blank, a panic) |
| Swift | `AmbossShellRuntime.setAside(dbPath:at:)` → the path (`at` now unless given) | throws `NotSetAside(kind:reason:)`, `kind` `.noState`, `.noFreeName`, `.notRenamed`, `.notMade` |
| Kotlin | `AmbossShellRuntime.setAside(dbPath, atMs)` → the path (`atMs` now unless given) | throws `NotSetAside(kind, reason)`, `kind` `NoState`, `NoFreeName`, `NotRenamed`, `NotMade` |

An app's "Delete all data", where its running runtime cannot be closed in
the process (its capabilities hold the platform's once-per-process parts),
is a deletion at the next open: the shell asks for it – a marker
`<database>-delete` beside the database, the runtime goes on as it is –,
ends the process or asks the user to, and the app's `BytesRuntime::open`
calls `amboss_persistence::delete_if_asked(path, also)` before its store
opens: the database, the files beside it (`-journal`, `-wal`, `-shm`,
`-reserve`, the folder `-files`), the app's own paths in `also`, then the
marker. A deletion the file system refuses keeps the marker
(`NotDeleted`), so the next open tries again.

| Layer | Asks with | Fails with |
|---|---|---|
| Rust | `amboss_persistence::delete_at_next_open(path)` | `io::Error` |
| C ABI | `amboss_shell_delete_at_next_open(db_path, len, &out)` → `ANSWERED`, no bytes | `NOT_MADE`, the reason in `out` (a path that is no UTF-8 or blank, a marker not written, a panic) |
| Swift | `AmbossShellRuntime.deleteAtNextOpen(dbPath:)` | throws `ShellFailure.notMade(reason:)` |
| Kotlin | `AmbossShellRuntime.deleteAtNextOpen(dbPath)` | throws `ShellFailure.NotMade` |

| Layer | Opens with | Reads the answer | Starts a view from it |
|---|---|---|---|
| Swift | `AmbossShellRuntime.open(message:views:)` → `ShellOpening` (`.opened(runtime, answer:)`, `.failed(answer:)`) | `OpenAnswer(ByteBuffer(data: answer))` | `PulledView(name, value, digest: ViewDigest(bytes: view.digest), kind:…)` |
| Kotlin | `AmbossShellRuntime.open(message, views)` → `ShellOpening.Opened` / `.Failed` | `OpenAnswer.fromBytes(…)` | `PulledView(value, …, digest = ViewDigest.of(view.digest))` |
| Dart | `amboss_shell_open` through `dart:ffi` ([below](#what-a-dart-shell-must-know)) | `OpenAnswer(bytes)` | its `PulledView` with the value and the digest held |
| Rust | the bridge's own runtime | `OpenAnswer::from_bytes(…)` | – |

## The C ABI (`swift/Sources/AmbossShellFFI/include/amboss_shell.h`)

One convention, after `amboss_ffi_apple`'s: a status, out-pointers, no
struct returned by value, no varargs. Every function is safe to call from
any thread.

| Function | Runs | Answers |
|---|---|---|
| `amboss_shell_open(message, len, views, views_len, context, opened)` | a thread of its own | `opened(context, status, shell, bytes, len, token)`: the handle and the `OpenAnswer` (`0`), the failed open's `OpenAnswer` (`1`), or the reason (`17`) |
| `amboss_shell_free(shell)` | synchronous, cheap | – |
| `amboss_shell_listen(shell, context, stale, unhandled, release, out_error)` | synchronous, cheap | the status; later `stale(context, kind)` per kind, `unhandled(context, text…)`, `release(context)` once |
| `amboss_shell_start(shell, out_error)` | synchronous, cheap (the start's work runs on the runtime's threads) | the status |
| `amboss_shell_resume(shell, out_error)` | synchronous, cheap | the status |
| `amboss_shell_leave(shell, out_error)` | synchronous, cheap – [Leaving the foreground](#leaving-the-foreground) | the status |
| `amboss_shell_save(shell, context, done)` | a thread of its own, once the events emitted before are answered | `done(context, status, …)` once written |
| `amboss_shell_background(shell, context, done)` | the leave synchronously, the save on a thread of its own, waiting for no event – **to be removed** | `done(context, status, …)` once written |
| `amboss_shell_emit(shell, event, len, context, answered)` | read and received – numbered – synchronously (cheap), in the order emitted | `answered(context, status, bytes…)` from the thread that made the change |
| `amboss_shell_pull(shell, kind, args, len, has_held, held_high, held_low, context, pulled)` | a thread of its own | `pulled(context, status, bytes, len, token, digest_high, digest_low)` |
| `amboss_shell_query(shell, query, len, context, answered)` | a thread of its own | `answered(context, status, bytes…)` |
| `amboss_shell_call(kind, args, len, buffer, capacity, out)` | synchronous, on the calling thread; no handle | the status; the answer's bytes in `out` – [The synchronous call](#the-synchronous-call) |
| `amboss_shell_bytes_free(token)` | synchronous, cheap | – |

Statuses, the same in every shell: `0` answered, `1` failed (the bytes are
an `ErrorMessage`; an open's are its `OpenAnswer`), `2` unchanged (a pull
whose view has the digest held: no bytes), `16` refused (an emitted event's
`PhraseMessage`), `17` not made (a handle or an input missing, a panic in
the app's runtime: the reason, UTF-8).

### Threading

- Nothing blocks the caller for the work: open, pull, query and the save
  run on a thread of their own; an emit's answer comes when its change was
  made. A shell may call from its UI thread.
- Each callback given runs exactly once, from one of the runtime's threads
  – or, when the call is refused at once (a null handle, bytes that are no
  event), on the calling thread before the call returns. No callback has
  to run on any particular thread, and a callback may run after its call
  returned. An answer the runtime drops untold is told "not made"
  (`Tell`), and a panic in the app's runtime ends the call "not made" with
  its message: no panic crosses into the shell.
- A listener's callbacks run concurrently with each other and with any
  call.
- `release` runs once per `listen` call: when a later `listen` replaces
  it, when the runtime ends, or – for a refused `listen` – before the call
  returns. The shell lets go of the listener's context there only.

### Leaving the foreground

Two calls, as the two have different needs: the leave must be heard in
order with the return, the save takes its time.

- **The leave** (`amboss_shell_leave`, the packages' `leave`) is told as it
  happens, synchronously, on the thread the return is told on (`resume`) –
  never after work, never from a task or a thread the two could pass each
  other on. Whichever of the two was told last is how the app is. The
  bridge's `BytesRuntime::leave` notes that the app is away and returns: no
  write, no wait, no model's lock. A fact the models hear of the leave gets
  its place among the facts here and is made on a thread the bridge starts
  – before the one of a return told after it, however late the thread
  runs –, and the save waits for it. The leave ends nothing: an event
  emitted after it is received as before it, so what the shell had queued
  is neither lost nor refused, and a leave told of an app that is away
  changes nothing.
- **The save** (`amboss_shell_save`, the packages' `save`) comes after, once
  the shell has **emitted** what it had queued – it need not await the
  answers: the transport counts the events emitted through the handle, and
  the save waits on its own thread until those emitted before it are
  answered, their changes made, at most ten seconds
  (`SAVE_WAITS_AT_MOST`; then it saves without them and logs so). An event
  emitted after it is not waited for. Then the bridge's
  `BytesRuntime::save` writes everything pending before it returns.
- **A return told between the two**, or while the save runs, is the last
  word: the save writes all the same and the app stays in the foreground.
  So a bridge pauses its jobs in the save, not in the leave, and only where
  the app is still away – the check and the pause under the one lock
  `leave` and `resume` take:

```rust
fn leave(&self) { *self.away.lock() = true; }

fn resume(&self) {
    let mut away = self.away.lock();
    if std::mem::replace(&mut *away, false) {
        self.runtime.resume_jobs();
        // a return's fact, on a thread of the bridge's own
    }
}

fn save(&self) {
    // a command that makes due what waits for its pause, if the app has one
    self.runtime.flush_jobs(&self.publisher());
    let away = self.away.lock();
    if *away { self.runtime.pause_jobs(); }
    drop(away);
    self.runtime.flush_persistence_now(); // its error told, as every unhandled one
}
```

- **A save before a restart or a move of the data tells the leave first** –
  the app restarts itself at a user's wish, or its files go to another
  folder. A save with no leave before it pauses nothing: a job may write
  between the save and the restart, into the folder that was copied
  already, and the write is missing in the new one. So the shell calls
  `leave`, then `save`, and copies and restarts only once the save is
  answered. It holds back every return the platform tells meanwhile – a
  `resume` in between lets the jobs run again – and calls `resume` itself,
  if the app is in front, only where it goes on after all (the folder could
  not be used). The save pauses the jobs of a bridge that pauses them while
  the app is away, as the one above; an app whose jobs go on in the
  background pauses them for the move itself.

A shell that holds the process for the save (iOS' background time) takes it
as the app leaves, before it empties its queue, and gives it back once the
save is answered.

**Until every app has moved**, `amboss_shell_background` and
`BytesRuntime::background` are the two in one, and nothing has to move at
the same time: `save`'s default is the bridge's `background` and `leave`'s
does nothing, so a bridge not moved does what it did under either shell; a
moved bridge leaves `background` out. The one call tells the leave before
it returns and saves on a thread of its own, waiting for no event, as it
did. The packages' `ShellTransport` has the same defaults, so a test's fake
needs neither call before its app has moved and no `background` after. Both
go once no app uses them.

### Pointer ownership

- Every input – the open message and the views it names, an event, a
  view's arguments, a query – is read or copied before the call returns; the shell may free it
  then.
- Every context is the shell's, handed back to its callback unread.
- Bytes handed to the shell come as `(bytes, len, token)`: the buffer the
  runtime wrote, boxed behind the token, the shell's until it gives the
  token back through `amboss_shell_bytes_free(token)` – once, from any
  thread. One pointer, so a Dart `NativeFinalizer` and Swift's
  `Data(bytesNoCopy:deallocator:)` call it as it is, and a view's bytes
  reach every shell without a copy. A pulled view's bytes are its
  builder's buffer as it wrote them, from where they start (`ShellBytes`
  keeps the buffer and that head: `ptr`, `len`, `cap`, `head`); the
  pointer handed is their start – no copy in Rust after the writing. A `NULL` token frees nothing; "no
  bytes" is all zero.
- A view's digest (XXH3-128) comes as two `uint64_t`: its first eight
  bytes and its last eight, each read big-endian. A pull sends the digest
  it holds the same way (`has_held`).
- The handle is an `Arc` of the app's runtime: every call takes its own
  hold before it returns, so `amboss_shell_free` while a pull runs frees
  nothing that pull reads. A call after `free` is the shell's bug; a null
  handle is refused "not made".

### The synchronous call

`amboss_shell_call` calls a shell function – a pure function of the core
marked `#[amboss::shell_fn]` – and answers as it returns: no handle (the
app need not be open), no callback, no thread of its own, no lock. It is
what a shell calls within a frame, from its UI thread.

- `kind` is `ShellFnKind`'s value, `args` the bytes of the function's
  `ShellFnArgs_<Function>` (none for a function without parameters) – both
  written by the typed layer's `ShellFns`, which is made over this call.
- The answer's bytes: the result (`0`, a `ShellFnResult_<Function>`), the
  `ErrorMessage` (`1`: an argument its type's validating function refused,
  bytes that are no arguments, the function's own `Err`) or the reason
  (`17`: an input missing, a panic, an app without shell functions).
- **Where the bytes lie is the caller's choice.** With a `buffer` of
  `capacity` bytes, an answer that fits is copied into it: `out->ptr` is
  `buffer`, `out->token` is `NULL`, nothing is to give back – and the call
  allocated nothing (the core writes the result with a builder kept per
  thread, `amboss_core::flat::write_lent`). An answer that does not fit,
  or any answer when `buffer` is `NULL`, is handed like every other bytes,
  with a token to give back. So a shell that calls per frame keeps one
  buffer per calling thread, as large as its largest usual result, and
  never retries: a result that outgrows it still arrives, at the cost of
  one allocation.
- `buffer` overlaps neither `args` nor `out`. The bytes in it are the
  shell's; they hold until the shell's next call with that buffer.

What a call costs, measured on an Apple-silicon Mac, optimised
(`cargo test --release -p amboss_shell_ffi --test c_abi_call -- --ignored
--nocapture`; the least of 20 rounds of 20 000 calls):

| Call | Arguments | Result | Into the shell's buffer | Handed |
|---|---|---|---|---|
| `shelf_width(books, spine)` – two scalars in, one out | 32 bytes | 24 bytes | 60 ns | 76 ns |
| `lift(size, corner, target)` – three structs in; three points, eleven points in three vectors and a transform out, the size of a page curl's frame | 72 bytes | 368 bytes | 292 ns | 322 ns |

The functions themselves take 0.5 ns and 44 ns: for the larger one the
call is mostly encoding – reading three structs, writing a table, its
three vectors as a block of points each, and the points and the
transform inline. The shell's own side comes on top (in Rust: 160–260 ns
to write the arguments with a fresh builder, 61 ns to read every point
of the result; a Swift or Kotlin layer allocates its typed values
besides). Together a few microseconds at most for a frame's call,
against 8.3 ms of a 120 Hz frame.

What a large view costs – the bytes a shell needs from a capability, a
view that borrows no model reading 5 MB through its read view
(`cargo test --release -p amboss_shell_ffi --test c_abi
a_five_megabyte_pull_measured -- --ignored --nocapture`, Apple-silicon
Mac, five runs): 1.21–1.26 ms for the pull through the C ABI; the
capability's read 0.06–0.07 ms, the bytes written 0.97–0.99 ms, the
digest 0.12 ms (XXH3-128, 0.024–0.025 ms per MB). Each part is timed in
a loop of its own; the pull does all three, 1.15–1.18 ms of it. The writing is the builder growing to the bytes'
size – each doubling zero-fills its new buffer and copies the old: 5
buffers of a MB or more, 20 MB allocated for 5 MB handed. The bytes are
copied once in Rust, from the capability's `Vec` into the builder; the
token hands the builder's buffer itself. No limit is near: the reader's
counts are of tables, its size limit 2 GiB.

In the typed layers a `[ubyte]` field is read as: Rust `Vec<u8>` (one
copy out of the buffer); Swift `[UInt8]` (the transport's `Data` copied
into the layer's `ByteBuffer`, then the field out of it – two copies);
Kotlin `ByteArray` (the JNI buffer into an array, then the field's range –
two); Dart `List<int>` over the buffer (flatc's lazy reader: no copy, each
byte read on access, no `Uint8List`).

### What a Dart shell must know

- Bind every callback with `NativeCallable.listener`: it runs on the
  isolate's event loop, after the call may have returned – the ABI hands
  callbacks values and owned bytes only, never a pointer into the call's
  frame. Close a call's listener after its one answer; keep the
  listener's three until `release`.
- `context` is a plain pointer the shell never sees read: an integer id
  of a `Completer` in a map works (`Pointer.fromAddress(id)`).
- Wrap the bytes with `Pointer<Uint8>.asTypedList(len, finalizer:
  amboss_shell_bytes_free, token: token)` – the finalizer takes the token,
  not the bytes' address – or copy them and call `amboss_shell_bytes_free`
  at once.
- Open with the bytes of the typed layer's `ShellOpen.message(open: …)`
  and `ShellOpen.views(views: …)` (the views of the first screen; `nullptr`
  and `0` for none), copied into native memory like any input
  (`amboss_shell_open(message, len, views, views_len, …)`); the path is a
  field of the app's open type, not an argument of the call. The answer's
  bytes are an `OpenAnswer` with status `0` (and the handle) or `1` (no
  handle: read its constants and `OpenOutcome_Failed` to show the
  failure – its `reason` says why, `may_open_again` whether "try again"
  may work); `17` is the reason the open was not made. Read the answer
  with the typed layer's `OpenAnswer(bytes)`, then give the token back.
  After a failed open, `amboss_shell_set_aside` – synchronous, a leaf call
  like `amboss_shell_call` – sets the state aside for a fresh start;
  refused, its status is the kind (`32` no state, `33` no free name, `34`
  not renamed) and the bytes the text.
- Start each `PulledView` named from its `OpenedView`: the value read
  from `bytes` with the view's reader, the digest held `digest` – its
  first eight bytes and its last eight, each big-endian, are the halves a
  pull sends –, not dirty. Then `amboss_shell_listen` before
  `amboss_shell_start` and the first emit: the `stale` listener runs on
  the isolate's loop after the open's callback, and no notice of a step
  comes before the listen, as no step runs before it.
- The leave is synchronous (`Int32 Function(Pointer<AmbossShell>,
  Pointer<AmbossHandedBytes>)`, `amboss_shell_leave`, called in
  `AppLifecycleListener`'s own callback, before any `await`), as the resume
  is; the save takes a `context` and a `done` listener
  (`amboss_shell_save`), like a query, after the queued events were emitted.
- Inputs may be freed (`calloc.free`) right after the call returns.
- `bool` is `Bool`, `size_t` is `Size`, the digest halves `Uint64`; the
  statuses are the header's `#define`s.
- A shell function's call is the one synchronous lookup:
  `lookupFunction<Int32 Function(Uint16, Pointer<Uint8>, Size,
  Pointer<Uint8>, Size, Pointer<AmbossHandedBytes>), …>('amboss_shell_call',
  isLeaf: true)` – a leaf call, it never calls back into Dart. Keep one
  native block for the arguments, one buffer and one `AmbossHandedBytes`
  for the isolate; copy the arguments in, call, and hand the typed layer's
  `ShellCall` a `Uint8List` copied from `out.ptr` (`Uint8List.fromList(
  out.ptr.asTypedList(out.len))`), then give a non-null token back at
  once. A view over the buffer without the copy is valid only until the
  next call – the typed layer reads its result before it returns, but a
  value that keeps the bytes (a lazily read table) must not outlive it.

## The JNI entries (feature `android`, `src/android.rs`)

Kotlin's `NativeShell` (`androidlib/`), after `amboss_ffi_android`'s
convention: an entry returns its value (`null` = unchanged) or throws
`NativeShellFailure(status, bytes, message)`. Open, pull, query and the
save do their work on the calling thread – `AmbossShellRuntime` calls them
on its IO dispatcher –; an emit's event is received – numbered – before it returns, its answer
and the stale notices are up-calls from the runtime's threads (attached
through `amboss_ffi_android`'s JVM, kept at `open`) on objects the library
handed in. `NativeShell.open(message, views, handle, token)` returns the
open's answer – a failed open's too, with the handle 0 – and throws only
an open that was not made. A pull's, a query's and the open's bytes are a
direct `ByteBuffer` over the runtime's buffer, their token written to an
out-array;
`AmbossShellRuntime` wraps it read-only and little-endian and gives the
token back (`NativeShell.freeBytes`) once that buffer is unreachable – a
phantom reference per buffer, one daemon thread (`java.lang.ref.Cleaner`
needs Android 13; the library runs from Android 7). Keep the buffer
handed, not a slice of it, while anything reads it: on Android a slice
does not keep its parent reachable.

`NativeShell.leave(shell)` is told on the caller's thread – the main one,
as `resume` –; `NativeShell.save(shell)` waits for the events emitted before
it ran and writes on the calling thread. `NativeShell.background(shell)` is
the save of a shell not moved, waiting for no event: `AmbossShellRuntime`'s
`background` tells the leave before it suspends, then calls it on its IO
dispatcher.

`NativeShell.call(kind, args)` is a shell function's call: no handle, on
the caller's thread, its result a `ByteArray` of the JVM's own (one copy
out of the thread's kept builder, nothing to give back). A refusal throws
`NativeShellFailure` as every entry; `AmbossShellRuntime.call` – what
`ShellFns` is made over – throws it as a `ShellFailure`.

`NativeShell.setAside(dbPath, atMs)` sets the state aside on the caller's
thread, no handle ([above](#setting-the-state-aside)): the set-aside
database's path, or `NativeShellFailure` with the kind's status and the
text; `AmbossShellRuntime.setAside` throws it as `NotSetAside(kind,
reason)`.

## The libraries

Both mirror Dart's `PulledView`: a stale notice marks a view dirty and it
pulls off the main thread; a notice during a pull makes exactly one more
pull follow; each pull sends the digest held, and an unchanged answer keeps
the value; a failed pull – or bytes the view's reader cannot read – keeps
the value and pulls again at the next notice.

- Swift (`swift/`, tools 6.2, iOS 17, macOS 14): `AmbossViews` –
  `ShellTransport`, `ShellFailure`, `ViewDigest`, `ViewBytes`,
  `PulledView<Value>` (`@Observable`, `@MainActor`, read off the main
  actor; `init(_:_:digest:…)` starts it from the open's answer,
  `ViewDigest(bytes:)` reads an answer's digest) – and `AmbossShell` –
  `AmbossShellRuntime` (async calls on continuations – `emit` and `save`
  on the caller's actor until they suspend (`nonisolated(nonsending)`), so
  the runtime hears them in the order the main actor calls them –,
  `open(message:views:)` taking the `Data` of the typed layer's
  `ShellOpen.message(open:)` and `ShellOpen.views(views:)` and answering
  a `ShellOpening`, `listen()` → `ShellNotices` of
  `AsyncStream`s finished at `release`, `Data` without a copy; the
  static, synchronous `call(_:_:)` for shell functions, its result taken
  in a buffer on the stack up to 1024 bytes; the static
  `setAside(dbPath:at:)`). The app links its Rust library.
- Kotlin (`androidlib/`, minSdk 24): `ShellTransport`, `ShellFailure`,
  `ViewDigest`, `ViewBytes`, `PulledView<T>` (a `StateFlow`; `digest =`
  starts it from the open's answer), `AmbossShellRuntime` (suspend calls,
  `open(message, views)` taking the `ByteArray`s of the typed layer's
  `ShellOpen.message(open)` and `ShellOpen.views(views)` and answering a
  `ShellOpening`, `listen()` →
  `ShellNotices` of Flows closed at `released()`, `close()` once no call
  holds the handle; the companion's synchronous `call(kind, args)` for
  shell functions and `setAside(dbPath, atMs)`).
  The app's Gradle includes it as it includes the capabilities'
  libraries (the main README's "Native code in an app": every `amboss_`
  crate of the Android build with an `androidlib/`), and the app loads
  its Rust library before the first call. It brings
  `com.google.flatbuffers:flatbuffers-java` 25.2.10 as an `api`
  dependency, the runtime the app's Kotlin typed layer writes with: the
  app's Gradle names no version of it.

## Why

- No binding generator (UniFFI or the like): the messages are already bytes the
  schema's typed layers write and read in each language, so a binding
  generator would carry `Vec<u8>` and add a runtime of its own. Fourteen
  functions, one header and one JNI class are the whole surface.
- Callbacks, not blocking calls: `dart:ffi` cannot await a native call,
  and a blocking pull on the UI isolate or the main thread freezes the UI.
  A callback with a context is what Swift's continuations, Dart's
  `NativeCallable.listener` and plain C all take.
- A stale notice per kind (`uint16_t`), not a list: a list would be a
  pointer the callback must copy before it returns, which an asynchronous
  Dart listener cannot.
- The leave apart from the save: a call that does both answers from a
  thread of its own, after the shell emptied its queue, so a return told
  meanwhile was heard first and the app counted as away in the foreground,
  its jobs paused until the next leave and return.
- One free taking one pointer: the token is a box of the runtime's buffer,
  so the shell reads the bytes where the runtime wrote them and frees them
  with what a finalizer or a deallocator can call.
- The header is written by hand – no cbindgen in the build – and
  `tests/header.rs` holds it to the exports: each exported function bound
  to the header's function type, the same names and parameter counts, the
  same statuses, compiled as C.

## Tests

`cargo test -p amboss_shell_ffi` (add `--features android` for the JNI
layer's build): `tests/c_abi.rs` drives the exported functions and their
callbacks on the runtime's byte fixture (open with its open message – the
constants and the views named in the answer, equal to later pulls –,
malformed, refused and unloadable ones answered with the constants and
the error, each reason from a real failure – a folder where the database
belongs, a read-only folder, a file of other bytes, a full storage, a
state of a newer build, a panic –, an open after a failed one, the state
set aside and the next open empty, emit, pull changed and unchanged, a
worded value pulled as its phrase, query, stale notices, the
lifecycle, the bytes freed by their token under a watching allocator); `tests/c_abi_lifecycle.rs` the
leave, the return and the save in every order, each thread held at a gate
(on a bridge that moved to the two calls and on one that did not);
`tests/c_abi_refusals.rs` on a stub that
panics or drops an answer; `tests/c_abi_call.rs` the synchronous call on
the flat fixture's shell functions (a result in the shell's buffer and one
handed, a refused argument's error, what is not made; ignored, the
measurement above); `tests/header.rs` the header. The Swift views and the
native transport's synchronous call and open – over the C ABI in C
(`Tests/AmbossShellStub`), no Rust library linked –, the calls whose order
counts and setting aside:
`swift test` in `swift/`; the Kotlin library: its Gradle unit tests (`testDebugUnitTest`)
in an app's build.
