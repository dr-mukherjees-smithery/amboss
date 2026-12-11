## Overview
`#[generate_core_api]` is a procedural macro that assembles your domain models into a single application API. It
produces strongly typed command and query enums, an umbrella `Effects` enum, an `AppState` that stores every model, a
unified `ProcessingError`, and each model's SQL schema with its save and load code. A runtime executes commands, makes
the calls they ask for, schedules follow-up events and persists the state without touching the domain internals.

This file is the reference: the signatures, the rules, every macro argument. What each mechanism is for, with a
running example and what the generator refuses, is in
[`README.md` → *The mechanisms*](../README.md#the-mechanisms).

## Using it from another repository
```toml
amboss = { package = "amboss_generator", git = "…", rev = "…" }   # features = ["frb"] for a flutter_rust_bridge shell, ["uniffi"] for a UniFFI one
```
The dependency is named `amboss`: the derives and marks read `#[derive(amboss::Model)]`, `#[amboss::view]`,
`#[amboss::internal]`. (Amboss's own fixtures, in this crate, name it `amboss_generator`; README.md quotes them.)
While working on the generator and a consumer together, point the consumer at a checkout – every Amboss package, not
the generator alone: the list is in [`README.md` → *Using it*](../README.md#using-it).

The generated code names these crates, so the crate that invokes `#[generate_core_api]` depends on them:
`serde`, `log`, `thiserror`, `parking_lot`, `bincode` (with `serde`), `rusqlite`, `amboss_core` (the generated API
implements it, so the Amboss runtime can run the app), `amboss_capabilities` (the generated `APP_ID` is an
`amboss_capabilities::AppId`; each Amboss contract an entry names needs its feature), and `uuid` when a model has a
`Uuid` field.

The macro scans the crate it is called in: every `.rs` file below `CARGO_MANIFEST_DIR` that lies in a `src/`
directory – the crate's own and its sub-crates' (`app_core/trust/src/contact.rs`) –, `target/` and hidden directories
skipped, and so is a file outside a `src/` (a build script, an integration test). A file's module follows from its
path: what comes after `src/` is the module path (`mod.rs` is its folder's module, `lib.rs` the crate's root); the
folder before `src/` names the crate – `trust/src/contact.rs` is `trust::contact` (a sub-crate's directory is named
as the crate) –, and with no folder before it, it is the invoking crate (`src/domain/todo_model.rs` is
`crate::domain::todo_model`). What an item is, the item says: a model is a struct deriving `Model`, a view a function
marked `#[view]`, a type the persistence reads any struct or enum of the scan or of an Amboss contract the crate's
files name (`use amboss_capabilities::secure_hardware::PublicKey`). Two types of one name are an error, naming both
files, once the generator reads one of them – which is meant it cannot know; two models of one name always.

An `effects:` entry is either a file of your own (`"capabilities/…/x_effects.rs"`) or the module path of an Amboss
contract (`"amboss_capabilities::persistence"`) — the generator carries those (each capability crate's
`src/contract.rs`), so they need no file in your tree; the crate then turns that capability's feature on
(`amboss_capabilities = { features = ["persistence"] }`, contracts only: the implementations are the shells' `impl`).
The bundled contracts: `amboss_capabilities::{apple_peer_wifi, background_wake, clock, crypto, device_info, document_folder,
download_staging, hotspot, media_library, nearby, pdf, persistence, private_files, random, secret_store,
secure_hardware, store, text_measure, text_recognition, wifi_aware, wire}`. A contract file may hold
several effect traits (`media_library`: `MediaLibraryEffects` and `MediaLibraryPrompts`); each becomes a capability
of its own. An app that uses one of them names it by its path
(`"amboss_capabilities::media_library::MediaLibraryEffects"`): the contract's types come along, its other traits
do not, so `AppCapabilitiesImpl::new` takes no implementation of them (`tests/one_trait_tests.rs`). A name that is
no trait of the contract is refused, naming its traits.

File paths in the macro arguments (`effects:`, the shell macros' lists, `scan:`): `src/…` and `tests/…` are the
invoking crate's own; a path starting with `..` is relative to the invoking crate's directory; anything else starts
at the workspace root (the first ancestor with a `Cargo.lock`).

## Quick Setup
1. Put each domain model in its own file and derive `amboss::Model` on the struct.
2. Add a domain specific processing-error enum in the same file.
3. Expose command/query functions with the signatures described below.
4. Optionally declare effect traits and list the files in the macro call; mark each view function `#[amboss::view]`.
5. Annotate your API enum with `#[generate_core_api(...)]`.

## Domain model requirements
### Mark the model
```rust
use crate::api::DomainModel; // named by what the derive hands out

#[derive(Clone, Debug, Default, Serialize, Deserialize, amboss::Model)]
pub struct TodoModel {
    #[persist]
    pub items: HashMap<ItemId, TodoItem>,
}
```
The struct implements `Debug`, `Default`, `Serialize` and `Deserialize` – the generated `DomainModel` asks for them –
and `Clone` (its snapshot, and a job run's step, clone it). It derives `amboss::Model` – what makes it a model: the
generated `api` module writes `impl DomainModel for TodoModel {}`, a hand-written one is refused; the derive's handout
names `DomainModel`, so the model's module has it in scope. The derive makes
`#[persist]` and `#[ephemeral]` legal and asks one of them of every field: the `#[persist]` fields are kept, in one of
four shapes, the `#[ephemeral]` ones never written. A field with neither or both, or a model in no shape, is a compile error. The fields may be private: the derive hands them to the generated code
(`amboss_fields(key)`, `amboss_fields_mut(key)`) behind the `api` module's `FieldKey`, which no other module makes. A type
the model stores is marked `#[amboss::validated]` to keep its fields private too –
[`README.md` → *Persistence shapes*](../README.md#persistence-shapes).

### Processing error
Provide exactly one error enum whose name contains `Error` (for example `TodoModelProcessingError`) and implement
`std::error::Error` (you can use `thiserror::Error`). All commands and queries of this domain must return this error type.

### Visibility
Only `pub fn` items of the model's `impl` blocks are inspected: a `pub fn` returning
`Result<EventOutcome, YourProcessingError>` is a command, any other `pub fn` returning `Result<T, YourProcessingError>`
is a query, and every other `pub fn` is a compile error (as is a model without a single command or query). `pub(crate)`
and private fns are helpers the macro never looks at.

### Commands
Functions returning `Result<EventOutcome, YourProcessingError>` are treated as commands. A command borrows its model
whole (`&mut self`, `&self`), only the fields it needs (`#[field]` parameters, below), or nothing of it; one taking its
model by value (`self`) is a compile error. What it borrowed `&mut` is what it changed: the generated dispatch names it
once the command returned `Ok` – the model's flag for `&mut self` or `&mut OtherModel`, the field's flag for a `&mut`
field. Commands mutate what they borrowed and then describe the work that needs to happen next by building an
`EventOutcome` plan.

```rust
use crate::{AccountsModelCommand, EventOutcome, Events};

pub fn create_account(
    &mut self,
    user_id: UserId,
) -> Result<EventOutcome, AccountsModelProcessingError> {
    // Apply state changes immediately.
    self.accounts.create(user_id.clone())?;

    // Describe the calls and what follows them. The change ends here: the
    // calls run after it, off the model's lock.
    Ok(EventOutcome::plan()
        .trigger_action__crypto_effects__generate_key_pair(user_id.clone())
        .trigger_read__profile_effects__fetch_profile(user_id.clone())
        .on_result(move |(key, profile)| {
            // An action hands an `ActionEnd<Result<…>>`, a read a `ReadEnd<Result<…>>`.
            match (key.returned(), profile.returned()) {
                (Some(Ok(key_pair)), Some(Ok(profile))) => vec![
                    Events::from(AccountsModelCommand::KeyReady(user_id.clone(), key_pair)),
                    Events::from(AccountsModelCommand::ProfileLoaded(user_id.clone(), profile)),
                ],
                // the action returned an error, or did not return: timed out, panicked, already running
                (Some(Err(_)), _) | (None, _) => {
                    vec![Events::from(AccountsModelCommand::KeyNotGenerated(user_id.clone()))]
                }
                (_, _) => vec![Events::from(AccountsModelCommand::ProfileNotFetched(user_id.clone()))],
            }
        })
        .no_further_follow_ups())
}
```
The generated items live in the module that carries the macro – here the crate's root. The commands the closure names
(`key_ready`, `profile_loaded`, …) are commands of the model, marked `#[internal]`.

Commands may also take borrowed dependencies that are injected by the generated dispatcher and therefore do not appear
in the public command enum payload:
- other models as `&OtherModel` or `&mut OtherModel` (never by value: the event would carry the model)
- fields – the own model's or another's – as `#[field]` parameters, the model's `impl` block marked
  `#[amboss::model]` (it takes the marks off the parameters, where Rust allows no other attribute):

  ```rust
  #[amboss::model]
  impl TodoModel {
      pub fn add_item(
          #[field] items: &mut Vec<Item>,                // the own model's field `items`
          #[field(SettingsModel.limit)] limit: &usize,   // another model's field, any parameter name
          text: String,                                  // the event's payload: `TodoModelCommand::AddItem(String)`
      ) -> Result<EventOutcome, TodoModelProcessingError> { … }
  }
  ```

  Each model is locked once – a read lock when nothing of it is borrowed `&mut`, in the same order as every lock –
  and its fields are handed in out of the guard. A `&mut` field is named changed by its own flag
  (`UpdatedModelsFlag::TodoModelItems`), a `&` field not at all. A function borrows a model whole or by its fields,
  never both, and each field once; a field of no model, or a model of no app, is a compile error at the parameter
  (`` `TodoModel` has no field `itms` – its fields: items, filter ``). A `#[two_phase]` command borrows its model
  whole. A query, a job's check and a view (*Views*) take `&` fields only
- capabilities as `&impl SomeEffectsTrait` or `&mut impl SomeEffectsTrait` – only one with an `#[effect(inline)]`
  method (the clock, a text measure, a hash): it is called inside the domain call, under the model's lock, so it must
  be fast and ask nobody. A trait whose every method is inline is taken as it is (`&impl ClockEffects`); one with
  methods of other kinds too only by its **inline view** (`&mut impl InlineCryptoEffects`), which
  `#[amboss::capability]` on the trait makes in a module beside it
  (`amboss_capabilities::crypto::inline_crypto_effects::InlineCryptoEffects`): it has the inline methods only, so
  calling a read, write or action under the lock does not compile (`no method named … found`). The trait itself as
  the argument is refused, naming the view. Every implementor of the trait is its view – mocks included. Everything
  else of a capability is triggered (see *Declaring effects*)
- the run of a job's step as `run: &amboss_core::JobRun` (see *Jobs*)

Key ideas:
- `trigger_read__*` / `trigger_action__*` / `trigger_write__*` return a builder that keeps every requested call's handle so you can keep chaining more triggers. A step's calls run after its change – the model's lock given back, the shell answered –, one after the other in trigger order; only afterwards any scheduled events are executed, no matter if an `.on_result()` call is written in between.
- `.in_parallel()` after a chain of triggers runs those calls at the same time instead (each blocking call on its own thread; async ones still one after the other): for calls that do not depend on each other, e.g. a Bluetooth send beside a hotspot join. Their order is gone — calls whose order matters (frames on one wire) stay outside a group.
- `follow_up_events_in_sequence([...])` and `follow_up_events_in_parallel([...])` append direct follow-up events without requiring an effect first — the first runs them one after the other (each with its own follow-ups), the second at the same time.
- `follow_up_events_once_saved([...])` names events that run once this step's change is in the app's store (`amboss_core::FollowUp::OnceSaved`): the runtime keeps them in memory until a write of the app state landed that holds the change, then runs them one after the other in the order named, in no job run – so none of them may take `&JobRun`. With nothing unsaved they follow the step at once. A kill before the write loses the change and the events with it. `EventOutcome::merge` carries them as it carries the others.
- `on_result` is only available after at least one trigger. It fires once all pending calls ended and hands you each one's end in trigger order: a read's `ReadEnd<Result<Ok, Err>>`, an action's `ActionEnd<Result<Ok, Err>>`, a write's `Result<Ok, Err>`. The command it schedules is `#[internal]`: it has no turn, runs when the result is there and meets the model as it is then – other changes may have run meanwhile, so it merges or validates, never assumes.
- The builder enforces that you either consume the pending handles with `on_result` or intentionally drop them via `fire_and_forget` (which still executes the effects but schedules no follow-up events) before finishing with `no_further_follow_ups`.
- Tuples are supported up to three effects; extend the pattern if you need more.
- The macro also emits `AppCapabilitiesImpl`: a struct with one field per effect trait (the trait's name in snake
  case, a lock around its implementation), generic over the implementations, with `new(…)` taking one of each, and the
  trait `AppCapabilities` the generated dispatch reaches them by. Shell code builds it with its capability
  implementations and hands it to the runtime, so the right effect is called without dynamic dispatch.

### When and how to add follow-up events
1. Event needs a fast lookup immediately (the time, a measure): add the capability as a parameter (`&impl ClockEffects`) and call its `#[effect(inline)]` method inside the command. This keeps the whole operation in one synchronous state transition.
2. Event needs data from another model: add that model as a parameter (`&OtherModel` or `&mut OtherModel`) and use it directly. This is still a single event and returns one `EventOutcome`.
3. Event needs to call another model's command directly: add that model as a parameter, call its command method, and merge the returned outcomes with `EventOutcome::merge`.
4. Event can defer work to later events without a call: use `follow_up_events_in_sequence([...])` (dependent) or `follow_up_events_in_parallel([...])` (independent). No trigger is required first.
   Work that must wait until this event's change is saved – a word to another device that it may forget what it sent – is `follow_up_events_once_saved([...])`.
5. Event wants to schedule follow-ups after a read or an action ended: use `trigger_read__*` / `trigger_action__*` and return `Vec<Events>` from `on_result` – or the command's follow-up type, when it declares its follow-ups (below).
6. Something outside has to be brought up to the model (a file, a setting, the radio): no command writes it. The model says what is due and by when; the write is a step of the job's run (see *Jobs*).

Example of directly calling another command and merging the outcome:

```rust
pub fn create_everything(
    &mut self,
    other_model: &mut OtherModel,
) -> Result<EventOutcome, MyProcessingError> {
    let mut outcome = self.create_local_state()?;
    let mut other_outcome = other_model.create_related_state()?;
    outcome.merge(&mut other_outcome);
    Ok(outcome)
}
```

Follow-up execution order (`FollowUp::InSequence` / `FollowUp::InParallel`, returned by `run_calls`):
- a step's follow-ups run in the order they were added (chained calls, merged outcomes, `on_result` continuations in trigger order)
- an in-sequence event finishes — including everything it schedules itself — before the next follow-up starts
- an in-parallel group runs all its events at once (one thread each); the next follow-up starts once all of them finished
- what a follow-up schedules runs right after it (depth first), not at the end of a global queue

### Declared follow-ups (`#[follows(…)]`)
A command may declare which commands may follow it – its own model's by the function's name, another model's as
`Model::function`. It then returns an outcome of its **follow-up type**, `EventOutcome<<Model><Command>FollowUps>`:
```rust
#[amboss::model]
impl LedgerModel {
    #[amboss::follows(note, BellModel::ring)]
    pub fn tally(value: u32) -> Result<EventOutcome<LedgerModelTallyFollowUps>, LedgerModelProcessingError> {
        Ok(LedgerModelTallyFollowUps::follow_up_events_in_sequence([
            LedgerModelTallyFollowUps::Note(value),
            LedgerModelTallyFollowUps::Note(value + 1),
        ])
        .follow_up_events_in_parallel([LedgerModelTallyFollowUps::BellModelRing])
        .no_further_follow_ups())
    }

    #[amboss::follows(note)]
    pub fn ask(value: u32) -> Result<EventOutcome<LedgerModelAskFollowUps>, LedgerModelProcessingError> {
        Ok(LedgerModelAskFollowUps::plan()
            .trigger_action__ui_effects__display_alarm(format!("note {value}?"))
            .on_result(move |_shown| [LedgerModelAskFollowUps::Note(value)])   // a settle is a follow-up too
            .no_further_follow_ups())
    }
}
```
- The generated type is an enum with a variant per command named – the own model's by the command (`Note(u32)`),
  another's prefixed with its model (`BellModelRing`), each with the command's event arguments –, `From<…> for Events`,
  the constructors that begin its outcomes (`plan`, `no_further_follow_ups`, `follow_up_events_in_sequence`,
  `…_in_parallel`, `…_once_saved`) and `IntoFollowUps` for itself, its `Vec` and its arrays – what an `on_result`
  closure of the outcome returns. A follow-up of any other command does not compile there (`E0277`: it is no
  follow-up of that type). `#[follows()]` declares that nothing follows.
- `EventOutcome<F = Events>`: a command without the mark returns `EventOutcome` and names any event; its constructors
  (`EventOutcome::plan()`, …) stay as they are. `merge` takes an outcome whose follow-ups the merging one may name
  (`G: Into<F>`): a declared type's into `EventOutcome`, never `EventOutcome`'s into a declared type. A helper of a
  declaring command returns the command's outcome type. The dispatch erases the type: every step ends as an
  `EventOutcome`, the runtime sees no difference.
- Refused, naming the command: a name that is no command of the app (`` `BellModel::rings` is a query: only a
  command follows ``, `` `BellModel` has no command `chime` ``, `` `ShelfModel` is no model of this app ``), a command
  named twice, two names making one variant, a marked function that is no command or does not return
  `Result<EventOutcome<LedgerModelTallyFollowUps>, _>`, the mark without its list, and a command returning an outcome
  of a follow-up type without the mark.

### The cycle check (`#[cycle_ends(…)]`)
The macro checks the graph of the app's commands: a **watch** edge from every command whose `&mut` borrows cover what
a watcher watches to that watcher, a **follow-up** edge from a command marked `#[follows(…)]` to each it names – a
**settle** edge where that one takes a call's end (`Result`, `ReadEnd`, `ActionEnd`).
- A cycle of watch edges alone is a compile error always – no mark excuses it.
- A cycle holding a follow-up or settle edge is a compile error unless one of its commands is marked
  `#[amboss::cycle_ends("why it ends")]`, the reason the condition the command reads. A mark on a command of
  no such cycle, without its reason or with an empty one, or on a query is refused.
- Each error tells the cycle step by step (`` `BellModel::ring_on` names `BellModel::ring` as its follow-up;
  `BellModel::ring` changes `BellModel.rings`, which `BellModel::ring_on` watches ``).
- **Only declared edges are checked.** A command without `#[follows]` has no follow-up edges: its follow-ups are
  unknown, a cycle through them is not seen. The runtime's bound on a watcher's chain (`amboss_runtime::STEPS_A_RUN`,
  [`README.md` → *Watching*](../README.md#watching)) guards those and the marked cycles through a watcher; a cycle of
  follow-ups with no watcher in it has no bound at run time.

### Queries
Any function of the form `Result<T, YourProcessingError>` with a non-`EventOutcome` `T` is treated as a query. Queries
run against an immutable `&AppState`. The macro wraps each query result in a per-model
`*QueryOutcome` enum and then lifts it into the global `QueryOutcome`.

### Commands and queries needing more than one model
Put such a function in one model's implementation – the one where you would look for it; that model is `self`. Another
model is an argument anywhere in the list (`other_model: &OtherModel` to read it, `&mut OtherModel` to write it), a
capability's inline methods likewise (`clock: &impl ClockEffects`, `crypto: &mut impl InlineCryptoEffects` – see
*Commands*).

The generated `process` of the events and queries takes the locks the function needs (`read()` or `write()`) and hands
the models in; capability arguments come from the runtime's `AppCapabilities`. The locks are always taken in the
alphabetical order of the models' type names, so two steps cannot deadlock.

The API surface – `enum <Model>Command`, `enum <Model>Query` – holds neither the models nor the capabilities: the
caller does not see them and does not provide them.

## Declaring effects
Effects live in Rust traits located in the files you list under `effects`. Every method says what kind of effect it
is – an unmarked method is a compile error:
```rust
use amboss::effect;

pub trait ShopEffects {
    /// Fast, asks nobody, reads nothing another writer changes.
    #[effect(inline)]
    fn currency(&self) -> String;
    /// Changes nothing outside.
    #[effect(read, timeout = "30 s", retries = 2, pause = "200 ms")]
    fn offer(&self, product: ProductId) -> Result<Offer, ShopError>;
    /// Brings the outside to a state; doing it again is harmless.
    #[effect(write)]
    fn remember(&self, product: ProductId, owned: bool) -> Result<(), ShopError>;
    /// Happens once; cannot be repeated or undone.
    #[effect(action, by_id = product, timeout = "10 min")]
    fn purchase(&self, product: ProductId) -> Result<Purchase, ShopError>;
}
```

| kind | when it runs | what the domain gets |
|---|---|---|
| `inline` | inside the domain call, under the model's lock: the capability is a command's, query's or view's argument (`&impl ShopEffects`) | the method's value; it may borrow and return any type |
| `read` | after the change, off every lock, any time, in parallel with everything; retried `retries` times after an error, given up after `timeout` | `trigger_read__shop_effects__offer(product)` → `ReadEnd<Result<Offer, ShopError>>`: `Returned`, `TimedOut`, `Panicked` |
| `write` | only inside a job run – one run per thing, so two writes of one thing never cross | `trigger_write__shop_effects__remember(run, product, owned)` → `Result<(), ShopError>`; without a `&JobRun` it does not compile |
| `action` | after the change, at once; at most one in flight per id (`by_id` names the parameters that make it – one or a tuple; without it the method has one id); never retried; it always ends | `trigger_action__shop_effects__purchase(product)` → `ActionEnd<Result<Purchase, ShopError>>`: `Returned`, `TimedOut`, `Panicked`, `AlreadyRunning` |
| `runtime` | the runtime's own call (the app state's store, `PersistenceEffects`) | no trigger |

`ReadEnd` and `ActionEnd` have `returned()` (the method's result, if there is one) and `returned_or_else(|fault| …)`
(a `CallFault` turned into the method's own result). A `timeout` or `retries` is for a blocking method: the call then
runs on a thread of its own, and a late result is dropped. The kind is a promise of the capability's author – the
generator cannot see the implementation.

The macro parses every trait and creates an `Effects` enum where each variant is `<TraitName><MethodName>` in
PascalCase, for the methods the domain triggers (reads, writes, actions). Parameters (excluding the receiver) become
the variant payload and must be owned. Every effect file is also `use`d so its traits and helper types stay in scope
for the shell.

If you omit the `effects` section, the generated `Effects` enum is empty.

## Jobs (`jobs: [...]`)
A job brings one kind of thing outside – a todo list's file, a gallery item, the radio's state – up to the model.
**No command triggers it.** A command changes the model; after every change the runtime asks the model what is
due and by when, and starts a *run* for each thing that is due and has none running: read, merge, write, record.
```rust
#[generate_core_api(effects: […], jobs: [list_file])]

impl TodoListsModel {
    /// What is due, and by when – derived from the model's state. The pace lives here.
    #[amboss::job_check(list_file)]
    pub fn list_files_due(&self) -> Result<Vec<JobDue<ListId>>, TodoListsError> {
        const EDITS: Pace = Pace::new(Duration::from_secs(3), Duration::from_secs(10)); // quiet, latest
        Ok(self.unsynced.iter()
            .map(|(list, unsynced)| JobDue::new(list.clone(), EDITS.due_ms(unsynced.first_ms, unsynced.last_ms)))
            .collect())
    }

    /// A run: asked until it names no step. The one place that chooses what comes next – from the model's state,
    /// never from a call's result. It stands directly under its check.
    #[amboss::job_run(list_file)]
    pub fn run_list_file(&mut self, list: ListId, run: &JobRun) -> Result<EventOutcome, TodoListsError> {
        match self.next_step(&list) {
            // Not read yet in this run: read the file …
            Step::Read => Ok(EventOutcome::plan()
                .trigger_read__document_folder_effects__read(list.file_path())
                .on_result(move |read| [Events::from(TodoListsModelCommand::FileRead(list.clone(), read.into()))])
                .no_further_follow_ups()),
            // … merged with the model as it is now, and it differs: write – a write takes the run …
            Step::Write { expected, bytes } => Ok(EventOutcome::plan()
                .trigger_write__document_folder_effects__write_if_unchanged(run, list.file_path(), expected, bytes.clone())
                .on_result(move |written| [Events::from(TodoListsModelCommand::Written(list.clone(), bytes.clone(), written.into()))])
                .no_further_follow_ups()),
            // … nothing left: no step named, the run ends.
            Step::Rest => Ok(EventOutcome::no_further_follow_ups()),
        }
    }

    /// The read's result, recorded: what the file holds, merged into the model. It names no step.
    #[amboss::internal]
    pub fn file_read(&mut self, list: ListId, read: FileRead) -> Result<EventOutcome, TodoListsError> { … }

    /// The write's result, recorded: synced, unless the model changed meanwhile. It names no step.
    #[amboss::internal]
    pub fn written(&mut self, list: ListId, written: Vec<u8>, outcome: Written) -> Result<EventOutcome, TodoListsError> { … }
}
```
- `#[job_check(name)]`: one per job; it reads state only, as a query – `&self`, other models by `&`, a capability's
  inline view (`clock: &impl ClockEffects`, for a deadline that needs the time) – and takes no value: the runtime has
  none to hand it; answers every thing that is due with its due time on the
  app's clock (`amboss_core::Pace::due_ms`: `quiet` after the last change, at most `latest` after the first one not
  synced yet – a thing changed without a pause is still synced). A thing that failed for good is left out; one to try
  again later is named with a later time. The id is one value or a tuple (`()` for a job of one thing) and shall be
  an identifier: stable, `Hash`. It is no query of the shell.
- `#[job_run(name)]`: one per job, the item directly under its `#[job_check(name)]` function in the same `impl` –
  the check first, the run next; any other order, something between the two or one of them missing is a compile
  error that names the job, what was found and the shape. The mark makes the command internal by itself: no shell
  fires it, `#[internal]` beside it is refused (delete the word), and so is `#[ordered]`. It takes the id (none for
  `()`) and `run: &JobRun`. The runtime
  starts it when the thing is due and no run is on its way for it. The command **orchestrates** the run: it names ONE step –
  a call with the internal command on its result – and that command only records: it names no call and no follow-up.
  When all the step led to has run, the runtime asks the run's command again (the same event, the model as it is
  then – a change made meanwhile is in it), until its outcome names no step (`CoreOutcome::names_a_step`: no call, no
  follow-up); flags alone end the run. So the decision *what comes next* is in one function, and a step's result
  cannot choose. What a run has done so far is the model's to hold (a read's result, a write that failed and its
  retry time): asked again, a command that reads no such state names its first step again. It is one run for the
  floor below, whatever its steps; a step's error or panic ends it as failed; a command that still names a step
  after `amboss_runtime::STEPS_A_RUN` (32) askings is ended as failed with
  `ProcessingError::RunWithoutEnd { job, steps }`. The mark names the job, nothing else.
- A command taking `run: &JobRun` – a run's command – is handed the run inside one and refused outside
  (`ProcessingError::OutsideJobRun`). Every `trigger_write__…` takes it – that is what keeps a write inside a run.
- Never two runs for one thing; different things run at the same time. A change made while a run is on its way is in the
  model: when the run ended the model is asked again and names the thing once more – one more run, with the state
  as it is then. So the command recording a write compares what was written with the model as it is, never assumes.
- What the runtime does with them – who starts the runs, a flush, a pause, the floor against a spinning job, a
  stale answer – is in [`README.md` → *Jobs*](../README.md#jobs).
- A step of a run that panics is caught inside the generated dispatch (`amboss_core::run_step`): its model is put
  back as it was before the step – the model is cloned before each step of a run –, so it is not poisoned and not
  reloaded from the store, which would drop every ephemeral field (what other things have not synced yet). Only the
  command's own model is put back; a second model the step took `&mut` is left as the step left it. What the app
  must guarantee: its models are `Clone` (they are already, for snapshots) and cheap enough to clone once per step
  of a run.
- A step outside a run that panics poisons its model, and the runtime reloads it from the store: the app's
  recovery plan, [`README.md` → *Facts*](../README.md#facts).
- A domain unit test calls a run's steps itself with `JobRun::begin(JobKey::by_id("list_file", &list))`.

The app state's store (`PersistenceEffects`) is the first job and the runtime's own:
[`README.md` → *Saving the app state*](../README.md#saving-the-app-state).

## Watching (`#[watch]`)
A function **watches** the fields it borrows `&` – a model whole (`&self`, `&OtherModel`) all of that model's
fields, a `#[field]` parameter its field. A view watches by nature (`ViewKind::watches`, its stale notice); a
command marked `#[amboss::watch]` is a **watcher**, fired by the runtime after a step whose flags cover
what it watches. Its `&` parameters are the list; what it borrows `&mut` it changes and never watches.
```rust
#[amboss::model]
impl WatchModel {
    /// Notes the total of the counts, whenever they changed – whoever changed them.
    #[amboss::watch]
    pub fn note_total(
        #[field] counts: &HashMap<u64, Count>,   // watched
        #[field] totals: &mut Vec<u32>,          // changed, never watched
    ) -> Result<EventOutcome, WatchModelProcessingError> { … }
}
```
- Generated from the marks: `amboss_core::CoreEvent::watchers_of(changed)` – the watchers whose watched flags one
  of a step's flags covers (`UpdatedModelsFlag::covers`), in the order of the models' names and a model's file, each
  as an `amboss_core::Watcher { name: "WatchModel::note_total", event }`. The runtime notes them after every step
  and fires them where the jobs run; what it does – the coalescing, the floor, the bound that cuts a cycle, a reload
  – is in [`README.md` → *Watching*](../README.md#watching).
- The mark makes the command internal: neither `generate_frb_api` nor `generate_uniffi_api` offers it, and
  `#[internal]` beside it is refused (delete the word); so are `#[ordered]`, `#[job_run]`, `#[job_check]` and
  `#[platform_event]`. A watcher is a command (`Result<EventOutcome, _>`), takes no event argument – the runtime
  has none to hand it – and no `run: &JobRun`, and borrows something `&`. `#[watch]` takes nothing.
- A watcher's own change never fires it: a field is borrowed once, a model whole or by fields, so what it borrows
  `&mut` never covers what it borrows `&`. A cycle of watchers is a compile error (*The cycle check*).

## Facts and platform events

A fact – the app started, came back, left the foreground; a platform observed a file change, a frame, a purchase
settled elsewhere – is a command, `#[internal]`, in the model it mutates; no model is made to hold facts
([`README.md` → *Facts*](../README.md#facts)). The app's thin layer over the runtime fires it:

```rust
// the start, once – only `activate()` makes the `AppStart`
runtime.report_start(app_start, TodoListsModelCommand::AppStarted(device_name), &publisher).await?;
// any other lifecycle fact
runtime.process_event(TodoListsModelCommand::AppResumed, &publisher).await?;
```

A capability's **platform events** need no code of the app's but the command and its mark:

```rust
#[amboss::platform_event(document_folder)]
pub fn folder_changed(
    &mut self,
    events: Vec<DocumentFolderEvent>,
    clock: &impl ClockEffects,
) -> Result<EventOutcome, TodoListsModelProcessingError> { … }
```

- The mark names the capability: one of Amboss's by its name (`document_folder` is
  `amboss_capabilities::document_folder`, a feature of the domain crate's dependency – its contract, no `impl`), or a
  module of the app's own by its path (`crate::platform::keys`). Either holds
  `platform_events::install(Sink<TheirEvent>)`.
- The command takes its platform events as its one value argument, a `Vec<T>`, beside its models and capabilities: a
  burst queued while the worker was busy is one command. `T` is the capability's platform event type or a type of the
  app's with `From` of it. A mark naming several capabilities (`#[platform_event(wire, nearby)]`, `T: From` of each)
  takes all their platform events as one `Vec`, in the order they came – for a model whose rule spans them.
- It is internal: only the core fires it; the shell macros leave it out. It cannot be `#[ordered]` and takes no
  `run: &JobRun`. A capability's platform events go to one command; two marked commands cannot share a name.
- Generated: `pub enum PlatformEvent` – one platform event, a variant per marked command (`PlatformEvent::FolderChanged(
  DocumentFolderEvent)`) – and `impl amboss_core::CorePlatformEvents for AppCore`: the installs, and a batch as
  commands.
- `runtime.start_platform_events(publisher, on_reported)` (the runtime in an `Arc`) starts the one queue and its worker
  and installs the sink in every named capability's registry, in the order named – each replays what arrived before, in
  order. A platform's thread only enqueues. The worker takes everything queued and fires **one command per marked
  command with platform events in the batch, in the order of their models' names** (a model's commands in its file's
  order), not interleaved by platform event: a rule that needs two capabilities' platform events in one order takes both
  in one command. Each runs as a fact (`run_fact`): its own step and its follow-ups on the worker, before the next
  command and the next batch; what those follow-ups schedule runs detached, so a step that re-arms itself never holds
  the worker.
- A test harness or a shell without threads: `runtime.report_platform_events(vec![PlatformEvent::FolderChanged(…)],
  &publisher).await` – the same commands in the same order, each with all it leads to, on the caller. It installs
  nothing: the registries are the process's, a second runtime's install would replace the first's sink.
- `start_platform_event_worker(handler, …)` stays for an app that maps platform events by hand: `handler` names the
  commands of a batch (`Vec<Events>`).

## Annotating your API enum
Attach the macro to the enum that represents your external API. Its name must contain `Api` (the macro checks this),
and it derives `Debug`, `Serialize` and `Deserialize`.
```rust
#[generate_core_api(
    effects: [
        "app_core/src/effects/ui.rs",
        "amboss_capabilities::persistence",
    ],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum AppCoreApi {
    NoOp,
}
```
The sections, each at most once:

| section | what it lists |
|---|---|
| `effects:` | the effect trait files and Amboss's contracts by module path (*Declaring effects*, *Using it from another repository*) |
| `jobs:` | the jobs' names (*Jobs*) |
| `order_groups:` | every named order group with its count of commands (*Ordered*) |
| `scan:` | what is read instead of the crate – files, directories and Amboss contracts by module path; for Amboss's own fixtures, which share one test crate: an app writes none |

The models, the views and the types are no section: the macro scans the crate (*Using it from another
repository*). `domain_models:`, `referenced_types:` and `views:` are refused, the error saying so.

How a path is read is said under *Using it from another repository*. The macro appends two variants (`Events`,
`Queries`) to this enum and implements the routing traits described below.

## Generated API surface
For every domain file the macro emits:

- `MyModelCommand` enum plus an `Event` implementation that forwards to your command functions. Note that the tuple variants contain all function parameters except models (such as `self` or other referenced models), fields (`#[field]`) and capabilities.
- `MyModelQuery` enum and `MyModelQueryOutcome` enum plus a `Query` implementation that forwards to your query functions. Note that here as well no model or field parameters are contained.
- `MyModel::SQL_SCHEMA`, `sql_save` and `sql_load`.

And once:

- `UpdatedModelsFlag` enum with one variant per model and one per field of a model, and `ModelKind` with one per
  model (`UpdatedModelsFlag::containing_model`). `UpdatedModelsFlag::covers(&changed)`: whether a change reaches what
  a flag names (*Views*); `UpdatedModelsFlag::persisted_model()`: the model whose saved state a change reaches – a
  model with a `#[persist]` field whole, or a persisted field; `None` for an ephemeral field or a model of ephemeral
  fields only. The runtime saves – and holds what waits for the save (`follow_up_events_once_saved`) – only for a
  change that reaches saved state.
- `Events`, `Queries`, `Effects`, and `QueryOutcome` umbrella enums with `From` impls. `Events` boxes each model's
  command (`Events::TodoModelCommand(Box<TodoModelCommand>)`): an event is a pointer wide whatever a command carries, so
  no app needs `#[allow(clippy::large_enum_variant)]`. Build one with `Events::from(command)`; a match on it derefs
  (`Events::TodoModelCommand(command) => match command.as_ref() { … }`).
- `EventOutcome` struct plus the `OutcomePlan` builder and runtime helpers.
- `AppState` struct containing every model behind a lock (`pub(crate)` fields), with `new`, per model
  `<model>_snapshot()` and `set_<model>(model)`, and what the runtime saves and loads it by: `sql_load`,
  `sql_save_dirty` (the models named dirty only), `recover_poisoned_models`; beside it `declared_schema()`, every
  model's schema in one string. Which model is dirty, and when it is saved, is the runtime's to know
  ([`README.md` → *Saving the app state*](../README.md#saving-the-app-state)).
- `AppCapabilitiesImpl` and the trait `AppCapabilities` (*Commands*).
- `ProcessingError` enum wrapping each model error and adding:
  - `NotPersisted { error: String, url: String }`
  - `TraitNotImplemented { trait_name: String }`
  - `ShutdownError { reason: String }`
  - `ModelRecovering { model: String }` – the model is being reloaded after a step panicked
  - `StepPanicked { message: String }`
  - `OutsideJobRun` – a step of a job run fired outside a run
  - `RunWithoutEnd { job: String, steps: u32 }` – a job run the runtime ended at its bound
  - `NotOpened { reason: String, error: String }` – the app did not open: its store, its load, its
    migrations or its open's panic; `reason` the `OpenFailure`'s name
- `impl DomainModel for <Model> {}` for every model.
- `APP_ID`, the app's id from the root `Cargo.toml`; `ORDER_GROUPS` (*Ordered*); with views `ViewsQuery`,
  `ViewKind` and `dirty_views` (*Views*); with `jobs:` `jobs_due`, what is due and by when; with a `#[platform_event(…)]`
  command `PlatformEvent` (*Facts and platform events*).
- `AppCore` and the implementations of `amboss_core`'s traits on the generated types – what lets the Amboss runtime
  run the app.

The macro also defines the `Event`, `Query`, and `DomainModel` traits, and adds `use` statements for each
model, view and effect file.

## Ordered: the shell's events in the order emitted
A command whose result depends on the events the shell emitted before it – a position set while a slider is dragged,
a turn, an undo – is marked `#[amboss::ordered]`, and keeps its order in a group:
- `#[ordered]`: a group of the command's own – its repeats run in the order emitted;
- `#[ordered(edits)]`: the group `edits` – every command so marked shares one order, in whichever model it is (an
  add and a remove of an item, an undo and a redo);
- `#[ordered(edits, by_id = list)]`, `#[ordered(by_id = list)]`: one order per id – one list's edits never wait
  for another's. `by_id` names the command's argument, or several as a composite id (`by_id = (list, item)`, as a
  database's key); what orders is the value, hashed when the runtime receives the event, so two commands' arguments may be
  named apart. It shall be an identifier – stable for the thing it names; the runtime cannot check that. The
  arguments are ones the shell hands in (not a model or a capability the call is given) and are `Hash`. A group
  orders all its commands by one id type – the same types in the same order –, or all by nothing – else a compile error naming two that differ (types compared as written: `ListId` and
  `ids::ListId` differ);
- `superseded` last, for a command that sets the complete new value of one thing (`#[ordered(edits, by_id = list,
  superseded)]`): an event the same command follows at once on its id is superseded – answered Ok without a change –,
  so a slider dragged runs its last position only. Never on a command whose every event counts (a turn, a toggle, an
  undo, a keystroke), and never across commands: no command supersedes another, and nothing debounces or caps
  commands.

The generated `CoreEvent::ordered_on` names the event's `OrderKey` (the group, and a hash of the id: a collision
orders more than needed, never less); the runtime gives the event its *turn* when it receives it (`Runtime::receive`,
`Runtime::receive_event`, on the shell's thread, in the order the shell emits) and makes one key's changes one after
the other in that order (`Runtime::call_command`), whatever thread each runs on. A turn ends when the command's change is made – its domain
call, the shell answered, the changed views told: it never waits for a call. Unordered events and internal commands
never wait. The order is the shell's fact – what the user did after what –, which no model state shows. An
`#[internal]` command cannot be ordered: only the core fires it, it has no turn.

Each named group is declared with its count of commands in `generate_core_api` – required as soon as a group is
named, a bare `#[ordered]` is never declared:
```rust
#[generate_core_api(
    order_groups: [edits = 9, lists = 3],
)]
```
A command marked into a group by mistake, or one left out, fails the build: the error lists the group's commands, so
the one too many or too few is found at once (``Order group `edits` has 10 commands, `order_groups:` says 9:`` and a
line per command). Without the section, the error proposes it with the counts found and lists every group – check
them before copying it. A declared group no command names (a typo in a mark) is refused too.

The generated `ORDER_GROUPS: &[amboss_core::OrderGroup]` lists every group – its name, the type it orders by, its
commands (`Model::command`, the argument, `superseded`); an `OrderGroup` prints as one line for the group and one per
command.

## Two-phase commands: compute under the read lock, write under the write lock
A command holds its model's write lock for its whole call: while it runs, no view, no query, no other command reaches
the model. For a command with a heavy computation – parsing a large imported file – that blocks the UI.
Mark it `#[amboss::two_phase]` and put `commit!` where the computation ends and the writing starts:
```rust
#[amboss::two_phase]
pub fn import_items(&mut self, list: ListId, bytes: Vec<u8>)
    -> Result<EventOutcome, TodoModelProcessingError> {
    let items = TodoItem::parse_all(&bytes);   // computing phase: reads only, heavy
    commit!(always);
    self.add_items(list, items?)               // writing phase: short
}
```
The computing phase runs under the model's READ lock – views and queries read the model meanwhile; other commands
of the model wait, as for any command (a writer needs the readers gone). The writing phase runs under the WRITE lock.

**The two modes.** Between the two phases the read lock is released and the write lock taken; in that short gap
another step may write the model. What then?
- `commit!()` – *checked*: the writing runs only if no model the command reads was written since its computation read
  it. Otherwise the whole command runs again (with a clone of its arguments); after `amboss_core::TWO_PHASE_TRIES`
  (3) such tries it runs once wholly under the write lock, so a model written all the time cannot starve it. Use it
  when what is written is computed from the state read (a sum, a merge, a position).
- `commit!(always)` – the writing runs whatever was written meanwhile. Use it when the writing does not depend on the
  state read, or checks itself what it needs ("is the list still there?") – an import landing file by file.

**What the generator does with it.** The attribute rewrites the function where it stands (the core generator only
reads the domain files, so it cannot): `&mut self` becomes `&self`, every reference argument gets the lifetime
`'prepared`, and the code below `commit!` becomes a `move` closure over `this: &mut Self` (each `self` there is
renamed `this`), returned as `amboss_core::Prepared`. The compiler, not the generator, then works out which values
cross the marker and their types. `generate_core_api` reads the mark and generates the dispatch: capabilities locked
for both phases, the call under read locks, the own model's write lock, `prepared.commit(&mut model)`.

**The revision.** For `commit!()` every model has a generated, ephemeral counter (`AppState.revisions`,
`ModelRevisions`): every step that takes the model's write lock raises it, and so does a model replaced (a reload
after a panic). The checked dispatch reads the counters of every model the command locks, with its computation, and
compares them under the write lock. Coarse on purpose: any write counts, related or not – the price is a recompute
now and then; hashing the model instead would cost more than the recompute saves.

**Rules, each a compile error when broken:**
- one `commit!`, at the top level of the body (not in an `if` or a loop); anywhere else `commit!` does not compile;
- above the marker the model is only read (`&self`); finishing early there is `?` with an error – a `return Ok(…)`
  does not type-check; to end without writing, go on to the marker and write nothing;
- a value borrowed from the model cannot cross the marker (it would outlive the read lock): compute an owned value or
  clone it;
- only the command's own model is written: another model may be read (`&OtherModel`), `&mut OtherModel` is refused;
- the command is written as any command: `&mut self`, returning `Result<EventOutcome, ItsError>`; the shell macros
  (`generate_uniffi_api`, `generate_frb_api`) see it so. `#[internal]` and `#[ordered]` combine with it.

**Calling one directly** (a domain unit test): the rewritten command returns its writing phase, so run both –
`model.import_items(list, bytes)?.commit(&mut model)`; a test of the gap between the phases computes, changes the
model, then commits.

Tests: `runtime/tests/runtime.rs` – `concurrent_checked_two_phase_adds_lose_none` (sixteen threads adding at once,
none lost), `concurrent_unchecked_two_phase_adds_may_lose_some` (the same with `always`: what the check prevents),
`a_two_phase_computation_lets_queries_read`, `a_failing_two_phase_computation_writes_nothing`.

## Views (`#[amboss::view]`)
A view is what a part of the UI needs to know, made from the models. It is a free `pub fn` of the crate marked
`#[amboss::view]` – the scan finds it by the mark; a function without it is none:
```rust
// app_core/src/views/dashboard.rs
pub struct DashboardView { pub open_items: usize, pub lists: usize, pub at_ms: i64 }

#[amboss::view]
pub fn dashboard(todo: &TodoModel, lists: &TodoListsModel, now_ms: i64) -> DashboardView { /* ... */ }
```
- A view borrows the models it reads (`&Model`, never `&mut`), or only the fields of them it reads:
  `#[field(TodoModel.items)] items: &Vec<Item>` – the mark takes the field marks off the parameters; never `&mut`, and never a bare `#[field]` (a view has no model of its own). It may also borrow a capability for its
  `#[effect(inline)]` methods – a fast lookup under the read locks (`clock: &impl ClockEffects`, never `&mut`; a trait
  with methods of other kinds too by its inline view, as a command – see *Commands*): the generated dispatch hands it
  in, it is no part of the query. A view (or a query) that borrows no model holds no model lock and may read: it
  takes the capability's read view (`&impl ReadCoverStoreEffects`, `&mut` allowed – `#[amboss::capability]` makes
  `read_<trait>::Read<Trait>` for a trait with an `#[effect(read)]` method), bound for the call by the capability's
  lock; a read view beside a borrowed model is refused ("if a query takes a model lock, only quick capabilities can be
  called"). A view may also borrow the saving's standing, `saving: &SaveStanding`, and its unsound spell,
  `spell: &UnsoundSpell` (the runtime's, no lock; stale by `UpdatedModelsFlag::SaveStanding`). Every other argument is owned and travels in the query — what only the shell
  knows (a time zone, a selection).
- It returns its view directly; a projection does not fail.

Generated:
- `ViewsQuery` (one variant per view function, carrying the owned arguments), `ViewsQueryOutcome`, and
  `ViewsQuery::<view>(runtime, args) -> Result<View, ProcessingError>`. A view's query read-locks exactly the models
  its function borrows, in model order, and locks the capabilities it borrows.
- `ViewKind` (one variant per view function) with `ViewKind::depends_on() -> &[ModelKind]` (the models it is made
  from), `ViewKind::watches() -> &[UpdatedModelsFlag]` (what it reads: a model borrowed whole by the model's flag, a
  field by the field's), and `dirty_views(&[UpdatedModelsFlag]) -> BTreeSet<ViewKind>`: the views a step's flags make
  stale – a flag that reaches what a view watches (`UpdatedModelsFlag::covers`: the same flag, a field of a model
  watched whole, the whole model of a field watched). A view of `TodoModel.items` is not stale when a step changed
  only `TodoModel.filter`. Both are exported from `runtime_api`. The dependency of a view is what its function
  borrows — nothing to maintain by hand.

In `#[generate_frb_api]`'s `types:`, an Amboss contract is named the same way, by its module path without quotes
(`types: [..., amboss_capabilities::download_staging]`), so its types are mirrored for Dart.

With `#[generate_frb_api]`, list the views' files under `views:` (their `#[view]` functions are the views) to get one async bridge method per view
(`views__dashboard`, in Dart `viewsDashboard`), and under `types:` so the view structs are mirrored.

## Shell functions (`#[amboss::shell_fn]`)
A shell function is a pure function of the core a shell calls synchronously on its own thread – a gesture's geometry,
a layout –, without the runtime and without a lock. It is a free `pub fn` in a **model-free sub-crate** of the core,
marked `#[amboss::shell_fn]`; the scan finds it by the mark:
```rust
// app_core/shelf_geometry/src/lib.rs
#[amboss::shell_fn]
pub fn scaled(point: Point, by: Scale) -> Point { /* ... */ }
```
- The mark refuses, on the function alone: not `pub`, `async`, `unsafe`, generic, a method, a pattern for a parameter,
  a `&mut` parameter, no value returned, and a body naming `static`, `thread_local`, `rand`, `SystemTime` or `Instant`
  (a shallow token check – a guard, not a proof: what the body calls is not read).
- `generate_core_api` refuses, knowing the crate: a shell function in the core crate's own modules or in a sub-crate
  that holds a model; a parameter that is a model or `#[field]`; a capability other than an inline view
  (`clock: &impl ClockEffects`, a trait with methods of other kinds by its inline view); two shell functions of one name.
- Every other parameter travels in the call – owned, or borrowed (`&T`, `&str`, `&[T]`: the dispatcher reads the owned
  value and lends it). It returns a schema type or `Result<_, E: Display>`.

Generated (for every app – one without shell functions has an empty `ShellFnKind`, without `repr`, and its
dispatcher answers every kind `Malformed`, so a bridge hands on to it whatever the app holds):
- in the schema, `ShellFnArgs_<Function>` (none for a function without parameters) and
  `ShellFnResult_<Function> { value }`; `Schema::shell_fns` lists each function with its kind and its tables;
- `ShellFnKind` (`#[repr(u16)]`, by name; `ALL`, `from_u16`, `to_u16`, `name`);
- `call_shell_fn_with(kind, args, <a capability per trait the functions take>, take) -> Result<Taken, ProcessingError>`
  and `call_shell_fn(…) -> Result<Vec<u8>, ProcessingError>`: the arguments read (`Malformed` for bytes that are none,
  `RefusedArgument` named `ShellFns::<function>.<parameter>` where a `validated(by = …)` type's function refuses), the
  function called, `Err` as `ProcessingError::ShellFnFailed { function, reason }` (a variant every app's
  `ProcessingError` holds), the value written with the thread's kept builder and lent to `take`;
- in each typed layer (`emit_dart`, `emit_kotlin`, `emit_swift`, `emit_rust`), `ShellFns` over a `ShellCall` – the kind
  and the arguments' bytes in, the result's bytes out –, a typed function per shell function.

A capability is a parameter of the dispatcher, not a lock of the runtime's: the caller – the bridge's
`BytesRuntime::call` – lends the instance it holds. The fixture is `flat_fixture/shelf_geometry`; tests
`flat_tests/tests/shell_fns.rs`, `amboss_schema/tests/shell_fn_tests.rs`.

## The open's answer and the constants (`#[amboss::shell_start]`)
The app's constants – what every shell takes from the core before it shows anything – are the value of ONE function
marked `#[amboss::shell_start]`, in a model-free sub-crate as a shell function is:
```rust
// app_core/shelf_geometry/src/constants.rs
#[amboss::shell_start]
pub fn constants() -> ShelfConstants { /* ... */ }
```
- The mark refuses what it refuses of a shell function (the same check) and besides: a parameter, a `Result`, a return
  type that is not a struct or an enum named by its path. `generate_core_api` refuses it outside a model-free sub-crate,
  and two marks, naming both files.

Generated for every app:
- in the schema, `OpenAnswer { constants, outcome: OpenOutcome }` – `constants` only with the mark –,
  `OpenOutcome { Opened { views: [OpenedView { kind, args_digest?, bytes, digest }] }, Failed { error: ProcessingError,
  message, reason: OpenFailure, may_open_again: bool } }` – `OpenFailure` the fieldless enum of
  `amboss_core::OpenFailure`, why the open failed, `may_open_again` its `may_open_again()` –, and the incoming
  `OpenViews { views: [OpenView { kind, args }] }`;
- `open_answer_to_flat(&OpenOutcome) -> Vec<u8>` (the constants computed for every answer, a failed open's too;
  `OpenOutcome::Failed` carries the `OpenFailure` and whether opening again may work beside the error),
  `open_views_from_flat(&[u8]) -> Result<Vec<OpenView>, ProcessingError>` (no bytes name none) and `CoreFlat`'s
  methods over them, which `amboss_runtime`'s `Runtime::open_answer` and `failed_open_answer` call;
- in each typed layer, a reader of `OpenAnswer` and of the constants' type, and `ShellOpen.views` beside
  `ShellOpen.message`.

The transport's side – the bridge's open, the first views, the ordering of the notices – is
[`runtime/shell_ffi`](../runtime/shell_ffi/README.md#the-opens-answer). The fixture is
`flat_fixture/shelf_geometry/src/constants.rs`; tests `flat_tests/tests/rust_layer.rs`, `tests/kotlin_layer.rs`,
`amboss_schema/tests/schema_tests.rs` (`the_open_answer_holds_the_constants_and_the_outcome`).

## flutter_rust_bridge shell macro (`#[generate_frb_api]`)
Behind the cargo feature `frb` — a shell without flutter_rust_bridge leaves it off:
`amboss = { package = "amboss_generator", git = "…", rev = "…", features = ["frb"] }`.

`#[generate_frb_api]` emits the flutter_rust_bridge side of the generated API: mirrors of your domain and query types
and of `ProcessingError`, the commands Dart may emit an event for, and an async bridge method per query and view. You can pass your
models in three ways:
- File path only (base path derived): `types: ["app_core/src/domain/todo_model.rs"]`
- File path with an explicit module path to mirror/re-export: `types: ["app_core/src/domain/todo_model.rs": app_wiring::api::shell_api::domain]`
- Module path only (file path derived as `<root>/src/.../<file>.rs`): `types: [app_core::domain::todo_model]`

Optional: `cqrs_module: app_wiring::api::shell_api::cqrs` forces CQRS enums to be imported/mirrored from that module
instead of their source file’s module path; `processing_error:` names the `ProcessingError` to mirror when it is not
`runtime_api::ProcessingError` beside that module's `shell_api`; `views:` lists the view files (*Views*).

The commands Dart emits events for are the bridge's own, as `generate_uniffi_api`'s `Event`: per model an enum under
the core's name with the commands a shell may emit only (no `#[internal]` command), `From` into the core's, and `Events` over them
(`From` into the runtime's `Events`). A command with a `Result` among its arguments (a capability's answer) must carry
the mark, the macro refuses it otherwise, as `generate_uniffi_api` does. They are no mirror – FRB checks a mirror against the real enum exhaustively, and
the core's holds the internal commands too –, so Dart sees the same types as before.

It stands on the runtime struct of the bridge crate:

```rust
#[generate_frb_api(
    cqrs_module: app_wiring::api::shell_api::cqrs,
    types: [
        "app_core/src/domain/todo_model.rs" : app_wiring::api::shell_api::domain::todo_model,
        "app_core/src/domain/todo_lists_model.rs" : app_wiring::api::shell_api::domain::todo_lists_model,
        "app_core/src/domain/todo_item.rs" : app_wiring::api::shell_api::domain::todo_item,
        amboss_capabilities::clock,
        amboss_capabilities::download_staging,
    ],
)]
pub struct FlutterRuntime {
    // ...
}
```

The macro still emits a `QueryBridge` trait plus a `QueryMeta` struct, and every generated query wrapper calls
`QueryBridge::process_query` (which in turn invokes `on_query`) before running your CQRS helper. Implement that trait
on your runtime to log/measure every query just where you want it.

## UniFFI shell macro (`#[generate_uniffi_api]`)

Feature `uniffi`. For a shell bound by UniFFI (Swift, Kotlin): the model's commands as event objects, the views and
queries as async exported functions, every view a shell shows first as one seed, the view kinds for the stale notices.
Put it on an inline module of the bridge crate that brings the core's types into scope under the names the domain files
use:

```rust
#[generate_uniffi_api(
    bridge: MyRuntime,                                  // the `#[derive(uniffi::Object)]`, in the module's scope
    cqrs_module: app_wiring::api::shell_api::cqrs,
    error: crate::BridgeError,                          // a `uniffi::Error`, `From<ProcessingError>`
    models: ["../../app_core/src/domain/todo_model.rs"],
    skip: { TodoModel: [seed_launch] },                 // optional
    views: ["../../app_core/src/views/dashboard.rs"],
    supplied: { now_ms: crate::now_ms() },              // optional
)]
mod generated {
    use app_core::domain::todo_model::{ItemId, TodoItem};
    use app_core::views::dashboard::DashboardView;
    use crate::MyRuntime;
}
```

`runtime_api:` (optional) names the module of `Events`, `ProcessingError`, `ViewKind` and `dirty_views` when it is
not `runtime_api` beside the `cqrs_module:`'s `shell_api`.

What crosses is read from the signatures; nothing is listed but what is skipped:
- every command crosses, except one marked `#[internal]` (`amboss::internal`): a command only the core
  fires – one scheduled on a call's result, a step of a chain or of a job run, a lifecycle or platform fact's
  command – or `#[platform_event(…)]`, which is internal by itself. A command with a `Result`
  among its arguments (a capability's answer) must carry the mark, the macro refuses it otherwise: UniFFI carries no
  `Result` in a value, and no shell has an answer to give;
- every query crosses, except one answering a domain model itself (the snapshot);
- `skip:` leaves out more, by name: a command whose argument type does not cross, a query that must not take a lock.
  Skipping a function the model does not have is an error.

Generated into the module:
- `ToShell` / `FromShell`: what crosses the bridge for a core type (`type Shell`). Plain types (`bool`, the integers
  and floats UniFFI knows, `String`), `Vec<T>` and `Option<T>` are implemented; the bridge implements them for every
  other type a signature names (`impl FromShell for ItemId { type Shell = String; … }`), usually onto a
  hand-written `uniffi::Record`. A missing one is a compile error naming the type.
- per model a `uniffi::Enum` `<Model without "Model">Command`: a variant per command, its owned arguments as named
  fields (borrowed arguments — models, capabilities — are injected by the core), the doc comment kept. `Event` wraps
  them; `TryFrom<Event> for Events` converts every field and fills the `supplied:` arguments (a clock the shell does
  not pass).
- `ViewKind` (the core's, by name) and `dirty_views(&[UpdatedModelsFlag]) -> Vec<ViewKind>`: the stale notice the
  bridge's `ModelUpdatePublisher` tells its listener after a step.
- `QueryBridge` (the bridge implements `process_query`: the ask runs off the caller's thread, a query waits for its
  model's lock) and `#[uniffi::export] impl <bridge>` with `async fn views_<view>(…)` per view function and
  `async fn <model>_<query>(…)` per query, each returning `Result<<Output as ToShell>::Shell, error>`.
- `ViewSeed` (a `uniffi::Record`, a field per view the shell passes nothing to) and `async fn view_seed()`, reading
  them in one ask.

Not generated: the records mirroring the view types, and the functions that run an event (`process_event`): the bridge
writes them over `Events::try_from(event)`.

## Running the generated API
The Amboss runtime (`amboss_runtime`) runs it – `process_event` for a CLI and a test; for a shell, which emits an
event, `receive_event` (or `receive` for a typed event), `call_command` and `process_outcome`; `process_query` for a query, and
everything beside them:
[`README.md` → *The mechanisms*](../README.md#the-mechanisms).

A command that returns `Err` ends its step with that error. To fail and go on, return `Ok` and name an explicit
failure command as a follow-up.

## Troubleshooting and tips
- **Macro panics:** the annotated enum must contain `Api` in its name and derive `Debug + Serialize + Deserialize`. The
  macro also refuses a crate in which no struct derives `Model`.
- **A `pub fn` refused:** every `pub fn` of a model's `impl` is a command or a query – it returns
  `Result<_, YourProcessingError>`, one error enum for the whole model. A helper is `pub(crate)` or private.
- **Effect naming collisions:** two traits with the same method name still produce unique variants because the trait
  name is prefixed (e.g. `UiEffectsDisplayAlarm` vs `ToastEffectsDisplayAlarm`).
- **Trait routing errors:** calling `.process()` on a variant that is neither `Events` nor `Queries` returns
  `ProcessingError::TraitNotImplemented { trait_name }`.
- **Accessing generated items:** all generated types live in the module where you apply the macro. With the macro at
  the crate's root, a domain file names `crate::Events`, `crate::EventOutcome`, `crate::UpdatedModelsFlag` and the
  models' command enums.
- **`amboss_<name>` in the `.fbs` or in flatc's code:** a field or a shell function's parameter whose name flatc
  25.9.23's code of a shell does not compile with – a union named as a keyword flatc's Swift or Dart escapes, a Dart
  getter `fb`, a member of `Object`, a private one – is renamed in the `.fbs` (`amboss_schema`'s `flatc_names`); the
  bytes hold it at its slot, and every typed layer names it as the app does. A field that takes the renamed name in
  one of flatc's spellings is refused, naming the field to rename.
- **A refused name:** a name with which flatc's Dart or Swift or a typed layer does not compile and which no rename
  mends (a field `reader`, a variant `Max`, a newtype `Event`), and any type whose first letter is lower case – a
  struct, an enum, a newtype, a model, whether it compiles or not –, is refused when the schema is built
  (`amboss_schema`'s `refused_names`), by the macro as by the codegen step: a compile error a name, all at once, each
  with the languages, its place in the app's source and why (the README shows some). A merged part's names – the
  phrases' – are told without a place. The list is recognised, not complete: a name it misses is told by the shell's
  compiler, and is added then, with a scenario of `flat_tests/tests/names.rs`, which compiles what is refused.
- **A name spelled raw:** one that need not be raw (`r#Held`, `r#lend`) is read without its `r#`
  (`parse_rust_file_macro`'s `parse_source`, by which every file is parsed). A command, a query, a view or a parameter
  may be named as a keyword: `r#move` stays raw where its name stands alone in the generated Rust
  (`ShelfModelQuery::r#match(…)`), is without the `r#` as a part of a name (`Move`, `expect_shelf_model_match`) and in
  the schema, and each shell names it as its language wants it (`SnakeCaseIdent`). A capability's method likewise.
- **A reference among the arguments:** only a model (`&Model`, `&mut Model`), a capability's inline methods
  (`&impl …`) and a run (`&JobRun`) are borrowed – the generated dispatch hands them in. Every other argument becomes
  the payload of an enum variant and is owned: `String`, not `&str`.

With these pieces in place, the shell runtime can orchestrate your domain through a single generated API surface while
the macro keeps the boilerplate aligned with your models and effect declarations.
