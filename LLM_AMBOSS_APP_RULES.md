# LLM_AMBOSS_APP_RULES.md — rules of every app on Amboss

## What this file is

- The constraints every app built on Amboss follows, for LLM coding
  agents. Loaded in every session of every app. Mandatory.
- `app_core/`, `app_wiring/`, the bridge (`<app>_shell_bridge`, or
  `<app>_bridge` of a bridge macro), `shells/shell_*` and
  `tests/shell_integration_tests/` are the APP's paths. `README.md`,
  `generator/readme.md`, `runtime/`, `core/`, `capabilities/` are
  Amboss's, beside this file.
- The app's own docs add its facts. A stricter app rule wins; a
  contradiction is surfaced, never picked silently. Amboss's code and
  `README.md` are the truth for every mechanism.
- A request that breaks a hard rule: refuse and explain why.
- Patterns per area: `LLM_AMBOSS_APP_PATTERNS.md` (table at the end).

## Hard architectural rules

- `app_core` (with its sub-crates) is the single source of truth for
  domain state, business rules, domain types and the persisted schema.
- `app_core` is platform-agnostic. It MUST NOT:
  - perform IO, use `async` or access platform APIs;
  - read the clock or any system state itself – a command that needs
    now takes `clock: &impl ClockEffects`;
  - depend on `app_wiring`, a bridge, a shell, or a capability's
    implementation.
- Anything that needs a device feature – hardware or software – is a
  **capability**: a trait (the contract) with implementations.
  - `app_core` names contracts only: `amboss_capabilities` with the
    capability's feature, never `impl`.
  - **The shell decides which implementation of a capability it
    uses.** The crates that run the app (a bridge, a CLI, the
    integration tests) take `impl` and build the implementations – the
    devices' in an app, mocks in a CLI and in tests – and hand them to
    `app_wiring`. `app_wiring` names contracts only and never picks.
  - A capability is app-independent by definition: it is built in
    Amboss, generic, with a mock – never in an app.
- **Sub-crate rule.** A sub-crate of `app_core` is a pure library:
  values in, values out. No domain model, no `EventOutcome`, no effect
  trigger, no generated error enum, no `#[persist]` – a type a model
  stores may be a validated type (`#[amboss::validated]`), to keep its fields private. `app_core` (root) owns the models that hold its values and
  the commands that call it.
- **The domain is modelled, not stored** (domain-driven design): state
  is algebraic types that cannot hold a faulty value, raw primitives are
  newtypes with validating constructors, names are the domain's words.
  The general design rules apply in full; `LLM_AMBOSS_APP_PATTERNS.md` →
  *Types* says what Amboss adds.
- **What the user is told is model state**: a typed field, a view, a
  command that clears it; the shell words it from the catalog
  (`README.md` → *Localization*). No second channel to a shell.
- **The domain makes no sentence.** A text is a phrase of the app's
  catalog, worded by the shell – never a string put together in a model.
- **A secret is never printed.** A type that holds one is marked
  `#[amboss::withheld]` and derives no `Debug`: every event is logged with
  its arguments (`README.md` → *A withheld type is printed as its name*).
- **Shells are UI only.** No domain logic, no business rule, no domain
  state beyond the last pulled view. A shell emits events – an event
  names one command and carries its arguments; the runtime receives it
  and calls the command (`receive_event` / `receive`, `call_command`,
  `process_event`), a
  shell never calls one directly –, asks queries, pulls views, renders.
- **Generated code is never edited** (a temporary edit while debugging
  is fine). A permanent fix – a lint warning at the app's
  `#[generate_…_api(…)]` too – goes into the domain code or the
  generator (`amboss_generator`, the Amboss repository).
- `EventOutcome` is the ONLY output of a command: no callbacks, no
  injected trait objects, no capability stored on a model.

## Layers

| Layer | Holds | Never holds |
|---|---|---|
| `app_core/` | models, commands, queries, views (`src/views/`), the one `#[generate_core_api]` call; pure sub-crates beside `src/` | IO, async, platform code |
| `app_wiring/` | the app's thin layer over `amboss_runtime`: which command each fact fires and what the runtime does around it, which command recovers which reloaded model, the start of the jobs and of the platform events' worker | business rules, UI |
| `app_wiring/migrations/` | the SQL migrations and the function that applies them (`RuntimeConfig::new(migrate)`) | a dependency on a workspace crate |
| `app_wiring/i18n/` | the app's texts (`locales/*.ftl`, one file per language) and the mapping from a value the domain tells to its phrase | a text put together from parts, a translation in a shell |
| `<app>_shell_bridge` | the shells' byte transport over the runtime (`amboss_shell_ffi`'s `BytesRuntime`, exported with `export_shell!`: one C ABI for Swift and Dart, JNI for Kotlin), the publisher that tells stale views, the capability wiring; a bridge bound to one UI technology instead takes `#[generate_frb_api]` or `#[generate_uniffi_api]` | domain logic |
| `shells/shell_*` | a UI (or a CLI) over the bridge or the wiring | domain logic, domain state |
| `tests/shell_integration_tests/` | the real core on the real runtime, the outside played by Amboss's mocks | a second implementation of a rule |

## Dependency rules

| Crate | May depend on |
|---|---|
| a sub-crate of `app_core` | other sub-crates (downward, no cycle), `amboss_capabilities` contract features, `amboss` (the generator, `package = "amboss_generator"`; for `#[amboss::validated]` on a stored type, and in a model-free sub-crate `#[amboss::shell_start]` and `#[amboss::shell_fn]`), `amboss_core`'s types a shell function takes (`OpenFailure`), plain crates – never `app_core` |
| `app_core` | its sub-crates, `amboss_core`, `amboss` (the generator), `amboss_capabilities` contract features, the crates the generated code names (`README.md` → *Using it*) |
| `app_wiring` | `app_core`, its own crates, `amboss_runtime`, `amboss_core`, `amboss_capabilities` contract features |
| the app's `i18n` crate (`app_wiring/i18n/`) | `app_core`, `amboss_i18n`; as a build dependency `amboss_i18n_catalog` |
| the app's `xtask` | `amboss_i18n_catalog` (it writes the shells' text files) |
| bridge, shells, integration tests | `app_wiring` for the domain, and `amboss_capabilities` with `impl` for the implementations they choose |

- Two rules, not one: a shell reaches the DOMAIN only through
  `app_wiring` and the generated API (commands, queries, views), never
  by a model's method; it chooses the OUTSIDE itself.

## Event & data flow

- **Command**: `pub fn` of a model, returns
  `Result<EventOutcome, <Model>ProcessingError>`; it borrows its model
  whole (`&mut self`, `&self`), only the fields it needs (`#[field]`
  parameters, the `impl` marked `#[amboss::model]`), or
  nothing of it – never by value. **Query**: `pub fn`, any other
  `Result<T, <Model>ProcessingError>`, reads only – `&self`, `&` fields.
  Every other `pub fn` of a model does not build: helpers are
  `pub(crate)`.
- An `EventOutcome` names the calls to make (triggers) and the commands
  that follow. It carries no return value: what a command produced for
  the shell is model state, pulled as a view.
- A command may **declare its follow-ups** (`#[follows(cmd,
  OtherModel::cmd)]`): it returns `EventOutcome<<Model><Command>FollowUps>`,
  and only the commands named compile as its follow-ups and its settles.
  A command without the mark returns `EventOutcome` and names any event.
- **No cycle without an end.** A cycle of watchers alone does not
  compile; a cycle through declared follow-ups compiles only with
  `#[cycle_ends("why")]` on the command whose condition ends it. The
  check sees declared edges only – declare the follow-ups of a chain to
  have it checked; an undeclared cycle through a watcher is cut by the
  runtime (`RunWithoutEnd`), one of follow-ups alone not at all.
- **What a command borrowed `&mut` is what it changed.** The generated
  dispatch names it once the command returned `Ok` – a model borrowed
  whole by its flag, a field by the field's – and the flags drive the
  stale notices and the saving. Borrow `&` what is only read, and only
  the fields a command needs.
- A command that returns `Err` publishes no flags and makes no calls;
  nothing it wrote before is rolled back. Check first, then change. To
  fail and go on, return `Ok` and name a failure command as follow-up.
- A command only the core fires is `#[internal]`: a settle command (it
  takes a call's result), a step of a chain, a fact's command. No shell
  is offered it.
- **A fact** – the app started, came back, left the foreground; a
  platform observed something – is an `#[internal]` command of the
  model it concerns. One that concerns several models lives in the
  model doing most of the work and names the others' commands as
  follow-ups. No handler outside the models, no model made to hold
  facts. The shell reports it through `app_wiring`; the start once.
- A capability's platform events reach the one command marked
  `#[platform_event(…)]`, as one `Vec`. Events whose order against each
  other matters are taken by ONE command.
- Timed domain work is a job. No shell timer, no loop of the app's.
- **A view** is a free `pub fn` marked `#[amboss::view]`, anywhere in
  `app_core`: the generator scans the crate and finds it by the mark. It
  borrows the models it reads (`&Model`) or only their fields it reads
  (`#[field(Model.name)] alias: &T`),
  takes what only the shell knows as owned arguments, may take an inline
  capability, and returns its view – it does not fail. A view of a field
  is stale only when that field (or its whole model) changed. Projection lives there, never in a
  shell.
- **Watching.** A function watches the fields it borrows `&` (a model
  whole all its fields): a view by nature, a command marked `#[watch]`
  as a **watcher**, which the runtime fires after any step that changed
  what it watches – coalesced, paced as a job, internal by its mark. Its
  `&` parameters are the list; it takes no event argument. What must
  follow a change whoever made it is a watcher, not a call added to
  every command that makes the change.
- **Stale notice, then pull.** After every step the bridge's
  `ModelUpdatePublisher` gets the step's flags and maps them with the
  generated `dirty_views`; the shell pulls the views it shows. No data
  is pushed.
- Events run in parallel. A command whose result depends on the events
  the shell emitted before it is `#[ordered]`, its named group declared with
  its count in `order_groups:`. Never a queue in a bridge or a shell.

## Async & concurrency

- No `async` in domain code. The dispatch and all locking are
  generated; never lock by hand.
- A command is atomic: it holds every lock its signature names (models
  and capability arguments) for its whole call.
- Every capability method has a kind; an unmarked one does not build.
  - **inline**: the only kind called inside a command, query or view,
    on a capability argument (`&impl …`; `&mut impl …` takes the
    capability's write lock). It returns fast and asks nobody. A
    capability never calls back into the runtime: the locks are not
    reentrant.
  - **read** / **action**: named in the `EventOutcome`
    (`trigger_read__…`, `trigger_action__…`), run after the change, off
    every lock. An action happens once, one in flight per id, never
    retried; a call that waits on a human is an action.
  - **write**: only inside a job's run (`trigger_write__…(run, …)`). A
    user command never writes the outside: it changes the model, the
    job's check names the thing due, the run writes.
- **A settle command re-checks the state it lands in.** Other commands
  ran meanwhile: merge or validate, never assume. Every end of a call –
  an error, timed out, panicked, already running – is handled in
  `app_core`.
- **Jobs**: the check (`#[job_check]`) stands directly above its run
  (`#[job_run]`). The run's command alone chooses the next step, from
  model state, one step per asking; it is asked again until it names
  none. The command taking a step's result only records.
  What is due must lead to a step, and a finished thing is no longer
  due – else its runs spin or end as failed.
- State a flow needs between two events is model state. What must
  survive a kill is `#[persist]`ed: an ephemeral field is lost at a kill
  and at a reload after a panic (the app's recovery plan refills it).
- Follow-ups run only in the order declared (`…_in_sequence`,
  `…_in_parallel`, `…_once_saved`). Parallel only what is independent.
- A heavy computation in a command is `#[two_phase]`.
- A UI shell is answered when the change is made; the change's calls
  run on a thread of their own.

## Persistence

- A model is a struct deriving `amboss::Model` – the generator scans
  the crate and finds it by the derive; its `api` module implements
  `DomainModel` for it (a hand-written impl is refused). It marks every
  field `#[persist]` or `#[ephemeral]` – a field with neither or both
  does not build. Its `#[persist]` fields match one of the four shapes
  (singleton, hashmap of enum, hashmap of struct, composite) – else it
  does not build.
- A model's fields may be private: the generated code takes them
  through what `Model` hands out, behind the `api` module's key,
  which no other module makes. The model is `pub`. A type a model
  stores keeps private fields by being marked `#[amboss::validated]`; a type a
  bridge macro mirrors (`#[generate_frb_api]`, `#[generate_uniffi_api]`)
  keeps them `pub`.
- An `#[ephemeral]` field is never written: `Default::default()` at
  every load and at a reload after a panic. A model of `#[ephemeral]`
  fields only has no table – for state that churns and is lost at a
  kill anyway.
- BLOB columns are for raw bytes only (`Vec<u8>`, a fixed array, a
  `Uuid`). Enums, structs, sets and maps become columns or child
  tables. Never serialise a value into a blob to make a shape fit:
  change the type or extend the generator.
- Many or large byte values (thumbnails) are `FileBytes`, not
  `Vec<u8>`: kept in a file beside the store, the row names it, read
  after the start (`Loading` until then – neither missing nor shown).
  Never `Option<FileBytes>`; `Absent` is the none. README → *Values kept
  in files*. An app with them leaves `<db>-files/` out of its Android
  backup rules.
- Order is never persisted (maps and sets): re-derive it.
- The migrations are the app's. They create exactly what the generated
  `declared_schema()` asks for; a test of the app pins that.
- **Before the first release** the owning migration is edited in place
  – a new field folds into its model's migration. **After it** shipped
  migrations are frozen: a change is a new migration.
- Saving is the runtime's job: no command and no shell writes the app's
  store. As the app leaves the foreground the shell tells it the leave at
  once, in order with the return, and asks for the save after it. A save
  before a restart or a move of the data tells the leave first. What may
  only be said once a change is saved is `follow_up_events_once_saved`.
- After a domain, enum or persistence change: regenerate what the
  shells read the core with – the schema's typed layers, or a bridge
  macro's bindings – and run the app's schema tests.

## Where to read more

`P` = `LLM_AMBOSS_APP_PATTERNS.md`, `R` = `README.md`,
`G` = `generator/readme.md` (all beside this file).

| For… | Read |
|---|---|
| a command, a query, their arguments, a domain type | P *Domain patterns* · R *Commands and queries* · G *Commands* |
| calling a capability, settle commands | P *Effects* · R *Effects and their kinds* · G *Declaring effects* |
| a job, timed work | P *Jobs* · R *Jobs* · G *Jobs* |
| lifecycle facts, platform events, recovery | P *Facts* · R *Facts*, *Platform events* |
| ordered shell commands, a heavy computation | R *Ordering*, *Two-phase commands* · G *Ordered*, *Two-phase commands* |
| a view, stale notices, the shell's duties | P *Boundary patterns* · R *Views and stale notices* · G *Views* |
| a new pure library; the runtime's configuration, the saving | P *Sub-crate rule*; P *Boundary patterns* · R *Facts*, *Saving the app state* |
| the macros' arguments, the bridge generators | P *Generator patterns* · G *Annotating your API enum*, the two shell macro chapters |
| a persisted field, a migration | P *SQL schema generation* · R *Persistence shapes* |
| tests on the runtime, mocks, clocks | P *The integration-test harness* · R *The mocks*, *The clock* |
| a text, a language, the phrase of a told value | P *Texts* · R *Localization* |
| a capability's contract, mock, native code; dependencies, the app id | R *What is in this repository*, *Native code in an app*, *Using it* |
