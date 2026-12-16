# LLM_AMBOSS_APP_PATTERNS.md — patterns of every app on Amboss

Per-area patterns that realise `LLM_AMBOSS_APP_RULES.md` (beside this
file, always loaded). Read the section of the area your task touches.
Only what holds for ANY app on Amboss stands here; the app's own docs
add its models and product rules.

Mechanisms are explained in `README.md` (`R`) and `generator/readme.md`
(`G`), beside this file. This file gives the rule and points at the
chapter by its heading. The paths `app_core/`, `app_wiring/`,
`<app>_bridge`, `shells/shell_*`, `tests/shell_integration_tests/` are
the app's. Examples use invented names (`TodoModel`, `add_item`).

| Area | Section |
|---|---|
| `app_core/src/domain/` | Domain patterns |
| `app_core/<sub_crate>/` | Sub-crate rule |
| `app_wiring/`, `<app>_bridge` | Boundary patterns |
| `app_wiring/i18n/`, a text of a shell | Texts |
| `#[generate_core_api]`, the bridge macro | Generator patterns |
| a persisted field, a migration | SQL schema generation |
| `tests/shell_integration_tests/` | The integration-test harness |

---

## Domain patterns (`app_core/src/domain/`)

### Method signatures

- One model per file: a struct deriving `amboss::Model` (the `api`
  module implements `DomainModel` for it; the file has `DomainModel` in
  scope, which the derive's handout names), and ONE
  error enum whose name contains `Error` (`TodoModelProcessingError`).
  Every command and query of the model returns it.
- Command: `pub fn add_item(&mut self, …) -> Result<EventOutcome, TodoModelProcessingError>`,
  or by the fields it needs: `pub fn add_item(#[field] items: &mut Vec<Item>, …)`
  (the `impl` marked `#[amboss::model]`), or borrowing nothing
  of its model.
- Query: `pub fn item(&self, …) -> Result<T, TodoModelProcessingError>`,
  `T` anything but `EventOutcome`; `&` fields instead of `&self` alike.
- Visibility is the API boundary. Every `pub fn` of the model's `impl`
  is a command or a query; any other `pub fn`, or a model without one of
  either, fails the build. Helpers are `pub(crate)` or private; the
  generator never looks at them, so they may borrow anything.
- Arguments:
  - owned → the payload of the generated enum's variant
    (`TodoModelCommand::AddItem(String)`): `String`, never `&str`;
  - `&OtherModel` / `&mut OtherModel` → handed in by the generated
    dispatch under a read / write lock, not part of the enum;
  - `#[field] name: &T` / `&mut T` → the own model's field `name`,
    `#[field(OtherModel.name)] alias: &T` another model's; each model
    locked once, a read lock when nothing of it is `&mut`. A model is
    borrowed whole or by fields, never both; a field once;
  - `&impl SomeEffects` → a capability's inline methods, handed in;
  - `run: &JobRun` → a job run's command only.
- A function that needs two models lives in the model where one would
  look for it; that model is `self`.
- Calling another model's command directly: take `&mut OtherModel`,
  call the method, `outcome.merge(&mut other_outcome)`. One step, one
  set of flags.
- A command that changes nothing is a query; one that changes only
  another model is that model's command.
- Reference: R *Commands and queries*; G *Commands*, *Queries*,
  *Commands and queries needing more than one model*.

### EventOutcome

- What a command changed is not its to say: every model it borrows
  `&mut` – `self` included – counts as changed once it returns `Ok`
  (saved, its views stale), and every field it borrows `&mut` by the
  field's flag (`UpdatedModelsFlag::TodoModelItems`). There is no flag to
  set. A borrow it does not change is a `&`. A command that changes only
  an ephemeral field borrows that field (`#[field] seen: &mut u32`): its
  change is shown, never saved, and holds no `follow_up_events_once_saved`
  back – `&mut self` counts as a change of the saved model.
- No call, no follow-up → `EventOutcome::no_further_follow_ups()`; calls
  → `EventOutcome::plan().trigger_…(…)…no_further_follow_ups()`.
- Combining sub-step outcomes: `outcome.merge(&mut step_outcome)`.
  Always merge, never replace.
- Follow-ups without a call: `follow_up_events_in_sequence([…])`,
  `follow_up_events_in_parallel([…])`, `follow_up_events_once_saved([…])`.
  One event is `in_sequence([e])`.
- After a trigger the builder demands `on_result(…)` or
  `fire_and_forget()` before `no_further_follow_ups()`.
- A follow-up gets what it needs as command arguments and hands them
  on. No implicit context.
- Declared follow-ups: mark the command `#[follows(next_step,
  OtherModel::cmd)]`, return `Result<EventOutcome<TodoModelAddItemFollowUps>,
  _>` and begin the outcome on that type
  (`TodoModelAddItemFollowUps::follow_up_events_in_sequence([TodoModelAddItemFollowUps::NextStep(id)])`,
  `…::plan()`); the `on_result` closure returns the same type. A helper
  of the command returns the command's outcome type; merge it with
  `outcome.merge(&mut helper(…))`. Typed merges into untyped, never the
  other way.
- The runtime asks the jobs' checks after every step, flagged or not.
  A step that only made something due needs no flag – but a change a
  view shows or the store keeps does.
- Reference: G *Commands* (key ideas), *When and how to add follow-up
  events* (which of the six ways fits, the execution order).

### Effects

- A capability is never stored on a model and never a trait object. A
  function takes only the capabilities it uses.
- Kinds, where each runs and what the domain gets: the table in
  G *Declaring effects*. In short:

  | Kind | How the domain uses it |
  |---|---|
  | `inline` | argument `&impl ClockEffects`, called inside the command, query, view or job check |
  | `read` | `.trigger_read__<trait>__<method>(…)`; `on_result` gets a `ReadEnd<Result<…>>` |
  | `action` | `.trigger_action__<trait>__<method>(…)`; `on_result` gets an `ActionEnd<Result<…>>` |
  | `write` | `.trigger_write__<trait>__<method>(run, …)` in a job run; `on_result` gets the method's `Result` |
  | `runtime` | the runtime's own call (the app state's store); no trigger |

- **Inline.**
  - A trait whose every method is inline is taken as it is; a mixed
    trait only by its inline view (`&impl InlineSomeEffects`, made by
    `#[amboss::capability]` on the trait, in a module beside
    it). Import the view's module, not the trait beside the full one, so
    method names do not become ambiguous.
  - It runs under the command's locks: every other command and query on
    those models waits. Only what returns fast and asks nobody is inline.
    That buys read, call, write in one atomic step.
  - A query, a view and a job check may take an inline capability by
    `&impl …` only; it is bound from the runtime's capabilities and is no
    argument of the shell's.
- **Bytes a shell needs from a capability** – a cover, a thumbnail, a
  photo's preview – are a view that borrows no model and takes the
  capability's read view (`&impl ReadSomeEffects`, `&mut` where the read
  takes `&mut self`; made by `#[amboss::capability]` when the trait has
  an `#[effect(read)]` method). If a query or a view takes a model lock,
  only quick capabilities can be called – a read view beside a borrowed
  model is a compile error. Such a view holds no model lock, watches
  nothing (pulled when shown) and is never cached in a model; the read is
  not retried or timed out (that is a triggered read's). A `&mut` read
  holds the capability alone for the view's call: a command's inline call
  on it waits. The bytes cross once copied in Rust.
  - A capability (or a shell's implementation behind it) never queries
    or fires into the runtime from inside an inline call: its caller
    holds the locks it would wait for.
  - What a capability needs from the core is handed to it as an
    argument.
- **The clock.** Now is `clock: &impl ClockEffects`, the only time
  source. Read it once at the start of a command (one step, one now) and
  hand the instant on to helpers as `now_ms: i64`. A settle command
  takes an instant it needs as data, or the clock again. A job's check
  names its due times on the same clock. No `Default` impl reads the
  time.
- **Read and action.**
  - The command returns at once; the call runs after the change, off
    every lock. Its `on_result` closure names the settle command(s):
    `[Events::from(TodoModelCommand::ItemsFetched(id, result))]`.
  - The settle command is `#[internal]`. It has no turn and meets the
    model as it is then: it merges or validates, never assumes.
  - `ReadEnd` is `Returned`, `TimedOut` or `Panicked`; `ActionEnd` adds
    `AlreadyRunning`. Use `returned()` or `returned_or_else(|fault| …)`
    to turn a fault into the capability's own failure. Every end gets a
    defined behaviour in `app_core`: retry later, a state change, a
    notice. An error nobody handled is a bug to fix with a failure path.
  - Several calls of one step run in trigger order; `.in_parallel()`
    after the chain runs them at once – only for calls that do not
    depend on each other.
  - An action is for what happens once: a purchase, a send, a dialog.
    What waits on a human is an action, and that it waits is model state
    the settle clears.
  - `timeout`, `retries`, `pause`, `by_id`: on the capability's method,
    G *Declaring effects*.
- **Write.** Only a job run's command names one (below). A settle of a
  write compares what was written with the model as it is now.
- Trigger parameters are owned (they become an enum variant's payload).
  An inline method may borrow and return anything.
- A capability method takes `&self` unless it changes the capability's
  own state.
- Reference: R *Effects and their kinds*; G *Declaring effects*.

### Jobs

- Use a job for everything outside that follows the model: a file, a
  setting, a radio's state. Also for timed model work: a job whose run
  writes nothing.
- Declare it in `jobs: […]`. The pair stands together in one `impl`:

  ```rust
  #[amboss::job_check(todo_file)]
  pub fn todo_files_due(&self) -> Result<Vec<JobDue<ListId>>, TodoModelProcessingError> { … }

  #[amboss::job_run(todo_file)]
  pub fn run_todo_file(&mut self, id: ListId, run: &JobRun) -> Result<EventOutcome, TodoModelProcessingError> { … }
  ```

- The check reads state only (`&self`, `&OtherModel`, an inline
  capability) and names every thing due with its due time
  (`Pace::due_ms` for quiet / latest). A thing that failed for good is
  left out; one to try again later is named with a later time. The id is
  stable and `Hash`; `()` for a job of one thing.
- The run's command is internal by its mark: no `#[internal]`, no
  `#[ordered]` beside it.
- **One chooser.** The run's command picks ONE next step from model
  state – best as a pure function tested as a table (`next_step(&self,
  id) -> Step`) – and names it. The runtime asks again after the step,
  until the outcome names no step. Flags alone end the run.
- **Settles only record.** The command on a step's result stores the
  result in the model and names no call and no follow-up. A new case is
  a new row of the chooser, never a branch in a settle.
- What a run did so far is model state (usually ephemeral): asked
  again, a command that reads no such state names its first step again.
- Keep due and step in agreement: derive both from the same state.
  Test both directions (due ⇒ a step; no step ⇒ not due). A thing still
  due after its run gets run after run; a command that never stops
  naming steps is ended as failed at `STEPS_A_RUN`.
- A retry is the model's: record the failure and a retry time; the
  check names the later time, the run names nothing before it.
- Timed work that must run while the device sleeps (an Android phone's
  deep sleep stops the job thread's wait): the run arms a background
  wake for the due time (`trigger_write__background_wake_effects__wake_at`,
  one name per kind of work) and records it; the wake's platform event is
  a fact whose plan does the work; arming the next ends the device's
  hold. A `NotSupported` answer (iOS) lasts: record it, arm no more.
- A model reaches another model's job through that model's `#[internal]`
  command.
- A change made while a run is on its way is in the model; the thing is
  due again when the run ended. Never guard against it by hand.
- Models must be cheap to `Clone`: a run clones its model before each
  step, so a panicking step leaves the model as it was.
- Reference: R *Jobs* (who starts runs, flush, pause, the floor, a
  stale answer); G *Jobs*.

### Watchers

- A watcher is the command for "whenever X changed, do Y" – whoever
  changed X:

  ```rust
  #[amboss::watch]
  pub fn count_open(
      #[field] items: &Vec<TodoItem>,   // watched
      #[field] open: &mut usize,        // changed, never watched
  ) -> Result<EventOutcome, TodoModelProcessingError> { … }
  ```

- Borrow `&` exactly what the decision reads: every `&` borrow fires the
  watcher. A model taken whole fires it on any change of that model.
- It takes no event argument: it finds out itself, from the models, how
  much there is to do. It may be fired once for many changes.
- A value is corrected where it is set (the setting command, the type's
  validating constructor), never by a watcher of the field it would set:
  a watcher never watches what it borrows `&mut`.
- A watcher that changes, through a follow-up, what it watches is a
  cycle. Declare the follow-up (`#[follows]`), let the cycle end by a
  condition the watcher reads, and say so:
  `#[cycle_ends("names nothing once the queue is empty")]` – the
  generator refuses the cycle without it. Two watchers that change what
  the other watches never compile: make them one command. The runtime cuts what the check cannot see after
  `STEPS_A_RUN` firings in a chain (`RunWithoutEnd`).
- Test a watcher as any command (call it on a model); test that it is
  fired through the runtime (`run_due_jobs` after the change).
- Reference: R *Watching*; G *Watching*.

### Facts

- A fact's command is `#[internal]`, on the model it concerns. It calls
  the model's own rule and names other models' commands as follow-ups.
- A fact that only schedules – it must run commands that each lock
  other models mutably, in a fixed order – returns
  `follow_up_events_in_sequence(<list>)`; keep the list a function
  returning `Vec<Events>` so a unit test can pin it.
- A new lifecycle fact = the command + one method in `app_wiring` that
  fires it (Boundary patterns).
- Platform events: the command marked
  `#[amboss::platform_event(<capability>, …)]` takes ONE value
  argument, `Vec<T>`; `T` is the capability's event type or a type of
  the app's with `From` of each named capability's.
  - A capability's events go to one command.
  - Two marked commands of two models run a mixed batch in the order of
    the models' names, not of the events. A rule that needs one order
    across capabilities takes them in one command.
  - The command takes a burst as one step and does no IO: it records
    what is due, the jobs read. Keep its own follow-ups few and fast –
    they run on the events' worker before the next batch.
  - Payloads stay small: an event says what happened, the domain reads
    the content by effect.
- Reference: R *Facts*, *Platform events*; G *Facts and platform events*.

### What the user must be told or asked

- It is model state: an ephemeral, typed field, a view over it, and a
  command with which the shell clears it once shown or answered.
- The same for what a command produced for the shell (a created item,
  what an undo restored): a view, never a return value.
- A command that changed such a field flags its model, else no stale
  notice makes the shell pull.
- New surfaces read the same views. Do not add channels.
- The model holds what is told as a typed value, never a sentence: the
  shell words it from the app's catalog (R *Localization*). Mark that
  type `#[amboss::worded]`: a view holding it crosses its phrase
  (`CorePhrase`) to the shells, worded by the bridge's `Phrasing`; it
  never is a command's argument or a query's result (refused). R *A
  worded type crosses as its phrase*.
- No capability tells the user: that is a second channel past the
  views, and no query or scenario sees what was told.
- The cost is the one every screen pays: one stale notice, one view
  query.

### Types

- The general design rules hold (unrepresentable state: ADTs, validating
  constructors, transforming functions). What Amboss adds:
- A model's persisted state IS an ADT: the four shapes ask for it
  (R *Persistence shapes*). Distinct lifecycle states are distinct
  variants with their own payload, never `Option<bool>` or a string tag.
- `Variant(Struct)` is for persisted shapes. A derived or view-side enum
  carries its payload directly and is named by what the payload means.
- Wrap raw primitives in newtypes with `try_new(…) -> Result<Self, …>`;
  a pure derivation is infallible. A map's key is a newtype, never a
  bare `String` or integer.
- `PartialOrd` / `Ord` only where a domain ordering drives an algorithm;
  say so at the impl.
- A lookup index is a private map on the model, kept by one insert /
  remove pair; nothing edits it directly.
- A struct a shell reads or sends whose fields are all fixed-size
  (integers, floats, `bool`, fieldless enums, arrays `[T; N]` of them,
  such structs, a newtype over one) crosses as a FlatBuffers `struct`,
  inline, with no mark: the shape for many small values – a drawing's
  points cost no table each. Its layout is its fields: before a release
  change it in place; after it, a changed struct is a new type. R
  *Structs inline*.
- A type that holds a secret – a key, a sealed root, a recovery phrase –
  is marked `#[amboss::withheld]`: the mark writes its `Debug` (derive
  none, write none), and the Rust, the Swift and the Kotlin layer print
  its name and "withheld", in whatever holds it. Mark the innermost type
  a shell may read on its own. Compare two with `assert!(a == b)`. R *A
  withheld type is printed as its name*.
- A field, a shell function or its parameter takes any name Rust takes
  (`r#in`, `left`, `fb`): where flatc's code of a shell does not compile
  with it, the `.fbs` names it `amboss_<name>` and every typed layer
  names it as the app does. Rename only what the build refuses, "the name
  `reader` is taken by the generated Dart code and has to change", with
  its file, line and column and why: a field taking a renamed one's
  `.fbs` name (`amboss_in` beside `r#in`), and a name nothing mends – a
  field `reader`, a variant `Max`, a newtype `Event`, any type or model
  whose first letter is lower case. R *Structs inline*.

### Errors

- One `enum <Model>ProcessingError` per model file, `thiserror::Error`
  plus the derives the generated `ProcessingError` asks for.
- Structured, named fields: `{ id: ItemId }`, not `(ItemId)`.
- A sub-crate's error is wrapped as a variant, not re-declared.
- An `Err` ends the step: no flags, no calls, no rollback. Refuse
  before changing.
- The generated `ProcessingError` adds the runtime's cases
  (`ModelRecovering`, `StepPanicked`, `OutsideJobRun`, `RunWithoutEnd`,
  …): G *Generated API surface*.
- A shell reads an error as its `ErrorMessage`: the error, and its
  `Display` text as `message` – what a shell shows of an error that is
  no refusal it answers. So the `#[error("…")]` text is read by users.

### Tests

- Unit tests: `#[cfg(test)] mod tests` at the file's bottom, helpers
  inside. The scenario is a comment above the test.
- A command with an inline capability: hand in a double (every
  implementor of a trait is also its inline view). For exact deadlines
  use a clock that stands until moved: `MockClock::standing(start_ms)`
  (`MockClock::new` runs on with real time after its start).
- A triggered call is not made by a unit test. Drive it as the runtime
  does: call the command, then the settle command with the result the
  double would give. Keep such a driver as a helper beside the tests.
- A job run: `JobRun::begin(JobKey::by_id("todo_file", &id))`, call the
  run's command, the settle, the run's command again, until it names no
  step.
- A two-phase command returns its writing phase:
  `model.import(args)?.commit(&mut model)`.
- A fact's command: assert the model's change and the follow-up count
  (`outcome.follow_up_plan().continuations().len()`); a plan does not
  show its events, so compare the list function. Which command follows
  at runtime is an integration scenario.
- Cross-model and runtime behaviour: the integration harness (below).

---

## Sub-crate rule (`app_core/<sub_crate>/`)

- A sub-crate is a pure library: values in, values out. No
  `DomainModel`, no `EventOutcome`, no trigger, no generated
  `ProcessingError`, no `#[persist]`, no knowledge of a shell or a
  capability's implementation.
- It may name a capability's contract types (`amboss_capabilities` with
  that one feature) to build the values a capability takes.
- A function that needs a model's answer takes a closure or the value,
  never the model.
- Errors are the crate's own `thiserror` enums; the model wraps them.
- Prefer transforming functions (`fn with_item(self, …) -> Self`) over
  in-place mutation; document the exception.
- Dependencies only downward between sub-crates. Never a cycle, never
  `app_core`.
- The directory name equals the crate name: the generator derives a
  file's module path from the folder before `src/`
  (G *Using it from another repository*).
- A type of a sub-crate that a persisted field names is read by the
  generator's scan of `app_core` (sub-crates included), no list. It
  is marked `#[amboss::validated]` to keep its fields private (the
  sub-crate depends on `amboss` for it).
- `app_core` may re-export a sub-crate's items so shells and generated
  code name one path. A `From` between a sub-crate type and a model
  type lives in `app_core` (orphan rule).
- A pure function a shell needs within a frame (a gesture's geometry, a
  layout) is a shell function: `#[amboss::shell_fn]` on a `pub fn` of a
  model-free sub-crate – only there. Values in, a value out; no `&mut`,
  no `static`, no clock or random source of its own; a capability only by
  its inline view. A value the shell holds between calls is passed in and
  handed back changed (`fn edited(base: Base, …) -> Edited`), with
  `#[amboss::validated(by = …)]` when its fields are private. Never for a
  constant, never for what a view can carry (G *Shell functions*).
- What every shell takes from the core before it shows anything (a
  palette, a margin, a format) is the app's constants: ONE function
  marked `#[amboss::shell_start]`, `pub`, no parameters, a value of the
  schema out, in a model-free sub-crate – a shell function's rules. The
  open's answer carries its value, a failed open's too; no shell keeps a
  copy of a constant (`runtime/shell_ffi/README.md` *The open's answer*).
- Scope: a task inside one sub-crate needs that crate only, unless its
  public API changes. Verify with `cargo test -p <crate>` – no runtime
  needed.

---

## Boundary patterns (`app_wiring/`, `<app>_bridge`)

### The runtime's configuration

- The runtime is Amboss's (`amboss_runtime::Runtime`). A runtime change
  is a change in Amboss. `app_wiring` wraps it thinly and adds only what
  is the app's.
- Boot is three phases, enforced by types (R *Facts*):
  1. `LoadedRuntime::new(RuntimeConfig::new(migrate), capabilities)` –
     migrate, load the state; fails with an `OpenFailed { reason, error }`.
     `migrate` returns a `MigrationFailure`: refinery's runner through
     `amboss_runtime::run_refinery` (feature `refinery`), so a state of a
     newer build is `NewerVersion`, not a generic error;
  2. `activate()` – hands out the `Runtime` and the one `AppStart`;
  3. `report_start(app_start, <the start's command>, &publisher)`.
  Between 2 and 3 the shell wires its listeners and reads its first
  views; report the start once the UI can take its work.
- A bridge over the byte transport (`BytesRuntime::open(message,
  views)`) answers the open between 2 and 3: `open_from_flat`, then
  phases 1 and 2, then `runtime.open_answer(views)` – the views the
  shell named, pulled, with the constants – as
  `ShellOpening::Opened`; a failure of any of them as
  `ShellOpening::Failed { answer: failed_open_answer::<AppCore>(failed) }`,
  an `OpenFailed`: `OpenFailed::shell_mistake` for `open_from_flat`'s
  error, `amboss_runtime::store_failed(&error)` for a store that did not
  open, `LoadedRuntime::new`'s own; `panicked_open` answers an open that
  panicked (`amboss_runtime::panicked`). Never classify a failure in the
  shell: the reason crosses typed, and whether opening again may work is
  `OpenFailure::may_open_again`, which the answer carries
  (`OpenOutcome_Failed.may_open_again`); the error of a store, a load, the
  migrations or a panic is `ProcessingError::NotOpened { reason, error }`.
- "Start fresh" after a failed open is setting the state aside, never a
  delete: `amboss_persistence::set_aside_state(db_path, now_ms)` (a Rust
  bridge's own sync function), or the transport's
  `AmbossShellRuntime.setAside` – then open again. Refused, it says its
  kind typed (`NotSetAside`: no state, no free name, not renamed – the
  C ABI's statuses 32 to 34). The words of the start-failed screen are the
  app's catalog.
- "Delete all data" while the runtime runs is a deletion at the next
  open – a runtime is not closed and reopened in the process: the shell
  asks for it (`AmbossShellRuntime.deleteAtNextOpen(dbPath)`, a marker
  beside the database) and ends the process or asks the user to; the
  app's `BytesRuntime::open` calls
  `amboss_persistence::delete_if_asked(db_path, also)` – `also` the app's
  own folders of the state, such as a staging folder – before its store
  opens, and fails the open where a file is not deleted (`NotDeleted`, the
  marker kept).
  The open starts nothing that steps the runtime (no jobs, no platform
  events): that waits for `start`, so the answer's views stay current
  until the shell listens.
- Capabilities: the bridge (or CLI, or harness) builds the generated
  `AppCapabilitiesImpl::new(…)` with one implementation per effect trait
  – devices' in a shell, mocks in a CLI and in tests.
- The app's id: `[workspace.metadata.amboss] app_id` in the root
  `Cargo.toml`; stored data and key labels derive from it. Never change
  it after a release (R *Using it*, *Native code in an app*).

### The thin layer's duties

| Duty | How |
|---|---|
| a lifecycle fact | one method per fact: `process_event(<the fact's command>, &publisher)`; the start through `report_start` |
| jobs | `start_jobs(now_ms, publisher, on_failed_run)` once; `now_ms` reads the clock the commands stamp on |
| a shell without the job thread (CLI, harness) | `run_due_jobs(now_ms, &publisher)` after its events; never beside `start_jobs` |
| the leave (`BytesRuntime::leave`) | on the shell's thread, at once: note that the app is away under a lock of the layer's own – no write, no wait, no model's lock; a fact's command, where the models must know, gets its place in the order here and is called on a thread of the layer's, the return's after it; nothing is refused after the leave |
| the save after it (`save`) | once the leave's fact is made: a command that makes due what waits for its pause, if there is one, then `flush_jobs`, then `flush_persistence_now` – whether a return came meanwhile or not; `pause_jobs` only if nothing of the app works in the background, and only where the app is still away, checked under the leave's lock; no wait for events: the transport waits |
| coming back (`resume`) | on the shell's thread: no longer away, `resume_jobs` if paused, the fact's command on a thread of the layer's, after the leave's |
| platform events | `start_platform_events(publisher, on_reported)` once per process |
| recovery | `on_models_recovered(plan, publisher)` once, after the activation |
| the saving's standing | `app_state_save()` at the start, `on_app_state_save_changed(listener)` after |

- **Recovery table.** `plan(&[ModelKind]) -> Vec<Events>`: for each
  reloaded model the commands that put back what the start put into its
  ephemeral fields. Each is a command of a reloaded model. Keep the
  table in one function; a new ephemeral field the start fills gets its
  row.
- A failed run (`on_failed_run`) and an error of `process_outcome` nobody
  handled go to one unhandled-error channel: shown in development
  builds, logged in release.
- The save listener is called while the runtime tells: it hands the
  fact on and returns. It never pauses or resumes the saving itself.
  The standing crosses to the shell typed (`SaveStanding`), never as a
  sentence. Details: R *Saving the app state*.
- The core reaches the saving without the bridge: a view borrows the
  standing (`saving: &SaveStanding`; stale on each change of it, by the
  flag `UpdatedModelsFlag::SaveStanding`) and its unsound spell
  (`spell: &UnsoundSpell`): an answer about the trouble – "Solved" that
  did not solve it – is kept with the spell's serial the event carried
  back and is shown while the standing is of that spell; nothing clears
  it. The problem bar's "Pause"
  / "Resume" / "Solved" are commands whose outcome asks it
  (`EventOutcome::pause_app_state_saving()` / `resume_app_state_saving()`
  / `check_app_state_saving()`; a check on a paused saving tries nothing).
  The `Runtime` calls stay for a bridge that keeps its own.

### The shell's duties

- **Events.** A shell emits an event; the runtime receives it (decodes
  it, numbers it on its order key), calls its command, then processes the
  outcome. `receive_event(event_bytes)` – or `receive(event)` for a typed
  event – synchronously
  in the order the user acted, on the shell's thread; then
  `call_command(received, &publisher)` off the UI thread – the shell is
  answered here; then `process_outcome(changed, &publisher)` on a thread
  of its own. A CLI or test uses `process_event`, which waits for all the
  command leads to.
- No entry the UI thread calls may wait unbounded: a step's calls can
  block for seconds, and queries must stay answerable meanwhile. Run
  each runtime entry off the caller's thread.
- **Views.** Implement `ModelUpdatePublisher`: map each step's flags
  with `dirty_views`, tell the shell once per step that made a view
  stale. The shell marks those views dirty and pulls the ones on
  screen; a notice during a pull makes one more pull follow. Read the
  first frame's views in one ask (the generated `ViewSeed`).
- No read-your-writes: a flow that needs the value its own command made
  awaits the change, then pulls the view.
- Which view depends on which model – or which field of it
  (`#[field(Model.name)]`) – is the view function's signature, never the
  shell's knowledge.
- A view field says what the screen shows or offers (an enum, a flag, a
  sorted list). The shell maps it to words, icons, colours.
- A value that turns with time alone is carried as its boundary
  instant; the shell compares. A stale notice comes only with a model
  change.
- A refusal the screen answers in place is read from the command's
  typed error. The rule stays the core's; the shell words it. A value a
  `validated` type's function refused as the core read the shell's bytes
  is worded from that function's error (`RefusedArgument.refusal.error::<E>()`),
  mapped to the phrase the command's own refusal of it has: moving a
  check into a validated type keeps the words.
- UI-only state (selection, gesture, scroll) stays in the shell and
  never duplicates what a view carries.
- **Shell functions.** What the core computes of that state within a
  frame is called synchronously through the typed layer's `ShellFns`,
  made once over the transport's call (`AmbossShellRuntime.call`,
  `amboss_shell_call`): on the shell's own thread, no runtime needed. A
  failed call is a bug or a refused argument, not a state to show.
- **The open.** A shell opens with its open message and names the views
  of its first screen (`ShellOpen.views`); the answer holds the app's
  constants and those views' bytes and digests, and each `PulledView`
  named starts from them (`digest`) – no first screen waits for a pull.
  The shell listens before its first call that does work (start, an emit,
  resume, leave, save). A failed open is shown with the answer's error;
  its constants are there all the same.
- **Leaving the foreground.** Where the platform says so, the shell calls
  `leave()` synchronously, before any queue, task or background time – as
  it calls `resume()` on the return; then it emits what it has queued,
  then `save()`, holding the process until it is answered. It awaits no
  event's answer for it.
- **A save before a restart or a move of the data tells the leave first.**
  `leave()`, `save()`, then the copy and the restart; a return told
  meanwhile is held back until then, and told only where the app goes on.
  A save alone pauses no job: one writes into the old folder after the
  save, and the write is missing in the new one. An app that pauses no
  jobs while it is away pauses them for the move itself.
- A shell's mock of the bridge skips the domain's validation: UI that
  depends on a domain rule also needs an integration scenario.
- Native code, Gradle and Swift setup, the JNI start-up:
  R *Native code in an app*.

---

## Texts (`app_wiring/i18n/`)

- One set of texts for every shell, two files per language in
  `locales/`: `<tag>.core.ftl` and `<tag>.shell.ftl`, English the
  source. No shell holds a translation; the generated files of a shell
  are never edited.
- **Two kinds of text, the file says which.** A *phrase* is told by the
  core (a notice, a reason) and may cross in a view: a message of
  `<tag>.core.ftl`. A *shell text* is named by a shell alone (a title, a
  button): a message of `<tag>.shell.ftl`. `en.shell.ftl` is required;
  `en.core.ftl` is there where the core tells something. A language has
  either file or both, a text translated in the file its English text is
  in; a plain `<tag>.ftl` is refused, and so is an id in both files of a
  language. Put every text no told value maps to in the shell's file:
  `Phrase` and the union `CorePhrase` hold phrases only.
- **At most 255 core texts**, because a FlatBuffers union's type tag is
  one byte. Shell texts are not limited.
- **Adding a text**: `id = English text` in the English file of its
  kind; for a phrase the crate's `build.rs` (`build_phrases`) makes the
  `Phrase` variant, its arguments typed. Then the app's `xtask`, then the
  shell's own generation.
- **Naming a shell text**: by the platform's own files, which hold both
  kinds (`String(localized:)`, `R.string.<id>`, `AppLocalizations`), or –
  a Swift or Kotlin shell on its typed layer – by the generated
  `ShellPhrase` (`ShellPhrase.tabHome.text`,
  `ShellPhrase_TabHome.text(context)`), shaped as `CorePhrase`: moving a
  text between the kinds changes the type's name at the call alone.
- **One phrase per whole sentence.** No sentence from translated parts,
  no stand-in word where a value is missing: each case is a text of its
  own, so a language orders it as it wants. A count is ONE choice on the
  number.
- A value the domain tells gets its phrase in ONE exhaustive `match` of
  this crate (told value → `Phrase`): a new value does not build until
  it has a text. Names and other values are arguments, shown as given.
- A told value a view holds is marked `#[amboss::worded]` in the core.
  The bridge implements the generated `runtime_api::Phrasing` with that
  `match` and the phrase's writer (`phrase_of(value).write_flat(fbb)`)
  and hands it as the capabilities' last argument; the `xtask` merges the
  catalog's `schema_part()` into every shell's files. A shell reads
  `CorePhrase` and words it with the catalog's generated `text`.
- The three writers (`write_apple`, `write_android`, `write_flutter_typed`)
  are called by the app's `xtask`: each writes one platform's files and
  the wording of a `Phrase` there. The bridge mirrors `Phrase` with
  `for_each_phrase!`. Rust words with `text(language, &phrase)`.
- A text a language lacks shows in English and warns; `I18N_STRICT=1`
  refuses it, naming the file that lacks it.
- Reference: R *Localization*.

---

## Generator patterns

### `#[generate_core_api]` (`app_core/src/api/mod.rs`)

- On an enum whose name contains `Api`, deriving `Debug`, `Serialize`,
  `Deserialize`. Nothing hand-written beside it.
- Sections: `effects:`, `jobs:`, `order_groups:` – G *Annotating
  your API enum*. The models, views and types are no list: the macro
  scans `app_core` (every `.rs` in a `src/`, sub-crates included); a
  model is a struct deriving `Model`, a view a `#[view]` function. Two
  types of one name are an error once the generator reads one.
- Paths: `src/…` is the invoking crate's; `..` is relative to it;
  anything else starts at the workspace root. An Amboss contract is
  named by module path (`"amboss_capabilities::clock"`) and needs its
  feature on; one trait of a contract of several by its path
  (`"amboss_capabilities::media_library::MediaLibraryEffects"`), so the
  capabilities ask no implementation of the others. G *Using it from
  another repository*.
- The generated items live in the module that carries the macro. What
  is generated: G *Generated API surface*.
- The marks – which goes where, and why: R *The marks: where each goes,
  and why*; the refusals: R *The mechanisms*.
- A new command: write the function. Then decide: does a shell emit an
  event for it? No → `#[internal]`. Yes, and its result depends on what
  the shell emitted before (a decision and its undo, a start and its stop, a
  slider) → `#[ordered]` in the group it must keep its order with, the
  group's count raised in `order_groups:`. `superseded` only on a
  command that sets the complete new value of one thing.
- A setting is one command per field, never a whole payload rebuilt
  from a view: that undoes a change the view has not shown yet.
- A generator bug or missing shape is fixed in Amboss, with its tests
  (R *Building and testing*), next to the app's change.

### The bridge macro

- It reads the shell surface (which commands and queries cross, which
  arguments travel, which views are read first). Crossing rules:
  - every command but an internal one (`#[internal]`, `#[job_run]`,
    `#[platform_event]`);
  - a command with a `Result` among its arguments is refused unmarked;
  - a command a shell emits an event for takes only what a shell can give;
  - list the view files under `views:` of the bridge macro too.
- **UniFFI** – `#[generate_uniffi_api]` on an inline module of the
  bridge crate, feature `uniffi`: the shell's `Event`,
  `TryFrom<Event> for Events`, async `views_<view>` and
  `<model>_<query>` exports, `ViewSeed`, `ViewKind`, `dirty_views`.
  - Hand-written: the records mirroring view types, `ToShell` /
    `FromShell` for each core type a signature names (the compiler
    names a missing one), the function that runs an event, the
    lifecycle calls, the error type (`From<ProcessingError>`).
  - Never a core type in an exported signature.
  - `skip:` leaves a function out by name; `supplied:` fills an argument
    the shell does not pass.
  - After every change of the surface rebuild the library and run the
    bindings generator; judge the bridge's health only then.
  - Reference: G *UniFFI shell macro*.

---

## SQL schema generation

Rules: `LLM_AMBOSS_APP_RULES.md` → *Persistence*. The four shapes:
R *Persistence shapes*. Which field types each takes: the module docs
in `generator/generate_sql_schema_macro/src/`.

- Leaf columns everywhere: scalars, newtypes (unwrapped to their inner
  column), `Option<_>`, unit-only enums (TEXT with a `CHECK`),
  `Vec<u8>`, fixed arrays, `Uuid`, `FileBytes` (a nullable TEXT column
  naming its file; the bytes in `<db>-files/`, written by the save, read
  after the start). Any other `Vec<T>` is not a column.
- Singleton payload: leaf columns; a field of a struct with two or more
  fields flattens to prefixed columns (a one-field struct is a newtype
  leaf); a top-level `HashSet<_>` or `HashMap<K, V>` field becomes a
  child table. A `HashSet` inside a group is refused.
- Hashmap of struct: a main table keyed by `K`; a child table per
  `HashSet<_>` or `HashMap<K2, _>` field of the element; a field typed
  `K` is filled from the key; a payload enum as a field flattens to
  `<field>_kind` plus nullable `<field>_<variant>_<inner>` columns,
  recursively.
- Hashmap of enum: a discriminator column plus nullable columns per
  variant.
- Child map values: a struct, a leaf or a unit-only enum as NOT NULL
  columns; a payload enum as kind plus nullable per-variant columns.
- The schema generator reads a type of the crate's scan or of an Amboss
  contract the crate's files name (`amboss_capabilities::<contract>`).
- A changed persisted type changes `SQL_SCHEMA`: bring the owning
  migration to exactly that schema (column order included) in the same
  commit, and run the app's schema tests.
- A model in no shape: change the model's types first; extend the
  generator (with its expected-schema tests) only when no shape can say
  it.

---

## The integration-test harness (`tests/shell_integration_tests/`)

- It runs the real `app_core` on the real runtime through `app_wiring`,
  with Amboss's mocks (`amboss_capabilities` with `impl`) as the
  outside. It asserts through queries and views, never through a model's
  method.
- No job thread: after each event the harness calls `run_due_jobs` on
  the clock the commands use. `process_event` waits for all a command
  leads to.
- **Two clocks** (R *The clock*):
  - the app's (`ClockEffects`): a double the test sets and advances –
    `MockClock::standing`, so no real time leaks into a scenario.
    The jobs' floor counts on it – to get a thing's next run at rest,
    move the clock a second, do not sleep;
  - the runtime's own (`RuntimeConfig::with_clock`): what the saving's
    pace counts on. Move it past `PERSISTENCE_PACE` to let the state be
    saved. It must not go back.
- **Randomness is seeded per scenario**: each app a `MockRandom` of its
  own, its key store `SoftwareSecureHardware::drawing_from` a seeded one,
  the seeds counted within the scenario, never across the process – so a
  scenario draws the same alone and among all. What depends on two keys'
  order (which of two calls stands) gets a scenario per order.
- **The words are cheap in a test**: the app names its production
  `FingerprintCost` always (never a cheaper one behind a feature – feature
  unification could ship it); each app's `MockCrypto` is set to
  `set_cheap_fingerprints`, which computes the fingerprint v2 at no more
  than 64 KiB and one pass whatever is asked. Both sides of a scenario
  alike, or their words differ.
- The app state is saved only when the harness asks (`run_due_jobs`
  past the pace, `flush_jobs`). Follow-ups once saved run then.
- Platform events: take them from the mock (`take_events`, a
  `reporting_to` listener; a wake: `MockBackgroundWake::fire_due(now_ms)`
  after the clock moved) and hand them in with
  `report_platform_events(vec![PlatformEvent::…], &publisher)`. Never
  install a registry's sink in a test: the registries are the
  process's.
- Waiting: close a mock's gate (`…Hold`), let the app go on, wait for
  what the test needs to know (`wait_for_calls`, `wait_until_at_rest`).
  No test sleeps. Take the gate's handle before handing the mock to the
  app.
- Failures: `fail_next_…` / `fail_…` on the mock, passing or lasting;
  `FailingPersistence` in the place of the store for failing saves, a
  full storage, a held write.
- A panic's recovery is tested with the same plan the shells install.
- `cargo test` stops at the first failing test binary: use
  `--no-fail-fast` to see all.
- Reference: R *The mocks*, *The clock*, *Saving the app state*; each
  mock's knobs in R *What is in this repository*.
