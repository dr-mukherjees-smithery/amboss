# Amboss

*Amboss* is German for anvil: the solid base the work is shaped on.

Amboss is a way to build apps whose logic is written once, in Rust, and
runs under any user interface — and the tooling that makes this cheap.
You describe the domain; Amboss generates the API, the state handling,
the persistence and the bindings around it.

It follows the functional-core idea of Elm and Crux, with domain-driven
design and CQRS on top.

## The idea

```
        UI shell (Flutter, SwiftUI, CLI, tests)
              │ commands, queries          ▲ "these views changed"
              ▼                            │
        ┌──────────────── runtime ────────────────┐
        │ makes a change, runs its calls and jobs  │
        └──────────────────────────────────────────┘
              │ calls                      ▲ EventOutcome
              ▼                            │
        ┌──────────────── core ───────────────────┐
        │ domain models: pure, synchronous Rust    │
        │ commands · queries · views               │
        └──────────────────────────────────────────┘
              │ effects (as data)
              ▼
        capabilities: keys, Bluetooth, files, SQLite …
```

- **The core is pure.** A domain model is a plain struct with methods. A
  command changes it and returns an `EventOutcome`: which models changed,
  which effects to run, which commands follow. No IO, no async, no
  callbacks, no platform types.
- **Effects are data.** The core names a capability as a trait and asks
  for a call; the runtime makes it and feeds the result back as an
  internal command. Every capability method says what kind of effect it
  is – `inline`, `read`, `write`, `action` –, and the runtime runs each
  kind its own way (below).
- **Nothing queues behind the outside.** A command changes the model and
  is answered. What is outside – files, the store, the radio – is brought
  up to the model by a job, which the model asks for by being changed.
- **Reads are queries and views.** A query answers a question about one
  model. A view is what a part of the UI needs to know, made from one or
  more models — a function, not stored state.
- **A shell holds no logic.** It emits events – an event names one
  command and carries its arguments. A shell emits an event; the runtime
  receives it (decodes it, numbers it on its order key), calls its
  command, then processes the outcome (`receive_event(event_bytes)` –
  `receive(event)` for a typed one –, `call_command`, `process_outcome`;
  `process_event` all in one, for a CLI and a test). A
  shell never calls a command itself; it pulls the views it shows when
  told they changed, and renders. A second shell — another UI
  toolkit, a CLI, a headless test — reuses everything below it.
- **Locks are generated.** Every command and query takes exactly the
  locks its signature names, always in the same order. No hand-written
  locking, no deadlock by ordering.
- **Persistence is generated.** A model marks the fields to keep; the
  SQL schema and the save / load code come from the types.

## How it runs: the teppanyaki restaurant

A teppanyaki restaurant has one cook at each table. That is how the
runtime treats the world outside the model.

- **The order book is the model.** The waiter writes every wish into it
  at once, in the order it was spoken. Each table has its own numbered
  slips. The guest never waits for the kitchen: "no onions", "actually,
  with onions", "and a salad" are three quick entries.
- **One cook per table is the job.** He does not start at the first
  word: he waits until the guest was quiet for a moment (*quiet*), but
  never longer than a fixed time (*latest*). Then one cooking: he looks
  at the table (read), at the book, brings the table to the book (write)
  and notes what he served (record). The guest changed the order while
  he cooked? The book has it; he finishes, then looks again. Never two
  cooks at one table – and the other tables have their own cook, at the
  same time.
- **An errand is a read.** A runner goes to the cellar to see what wine
  there is. He comes back whenever he does; the waiter notes the answer
  into the book as the book is then – the guest may have switched to
  beer meanwhile.
- **Charging the card is an action.** It happens once. Nobody repeats it
  on his own, nobody merges it with another, and it always ends with an
  answer: paid, declined, the terminal timed out.
- **Someone else puts a dish on the table** – another device wrote the
  file. The cook sees it at his next look and sorts it out with the book:
  the merge.

Nobody queues behind the kitchen. The only order kept is the order of the
guest's words.

| In the picture | In Amboss |
|---|---|
| the order book | the model – a command's domain call is a **change** to it |
| a table's numbered slip | a **turn**: a shell command's place in the order of its group and id (`#[ordered(group, by_id = …)]`); it ends when the change is made |
| the cook of a table | a **job** for one thing (`jobs: […]`, `#[job_check]`: what is due, and by when – **due**) |
| one cooking | a **job run**: read, merge, write, record (`#[job_run]`, the command directly under its job's check, internal by that mark; `&JobRun`) – the run's command names one step and is asked once more when it has run, until it names none |
| the runner to the cellar | a **read** (`#[effect(read)]`): any time, in parallel; its answer lands as an internal command on the model as it is then |
| charging the card | an **action** (`#[effect(action)]`): once, one in flight per id, always an answer |
| bringing the table to the book | a **write** (`#[effect(write)]`): only inside a job run |
| a glance at the clock on the wall | an **inline** call (`#[effect(inline)]`): inside the change |

What the runtime does, in four sentences:

1. A shell command takes a turn number for its group and id, waits its
   turn on its own thread, makes its change under the model's lock,
   answers the shell, tells the changed views and gives the turn back.
2. Each read and action the command asked for starts after the change,
   off every lock; its result runs an internal command, which has no turn.
3. After every change the runtime asks the models what is due, and
   by when.
4. When a thing is due and no run is on its way for it, one starts; writes
   exist only inside it; when it ended and the model changed meanwhile,
   the thing is due again. Never two runs for one thing, different
   things at the same time.

The app's own stored state (SQLite) is the first job, and the runtime's:
one thing, one writer, a run of one write
([Saving the app state](#saving-the-app-state)).

## What you write, what you get

You write – the models, and one call of the macro:

```rust
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model)]
pub struct TallyModel {
    #[persist]
    pub tallies: HashMap<u64, Tally>,
    #[ephemeral]
    pub primed: bool, // … kept in memory only
}

impl TallyModel {
    // a command: changes the model (what it borrows `&mut` and returns
    // `Ok` for is saved and its views stale – nothing to flag)
    pub fn count(&mut self, key: u64) -> Result<EventOutcome, TallyModelProcessingError> { /* … */ }

    // a query: answers from the model
    pub fn tally(&self, key: u64) -> Result<u32, TallyModelProcessingError> { /* … */ }
}

impl OutsideModel {
    // a job's check: what is due, and by when …
    #[amboss_generator::job_check(outside)]
    pub fn outside_due(&self) -> Result<Vec<JobDue<u64>>, OutsideModelProcessingError> { /* … */ }

    // … and, directly under it, the run of one thing that is due
    #[amboss_generator::job_run(outside)]
    pub fn run_outside(&mut self, key: u64, run: &JobRun) -> Result<EventOutcome, OutsideModelProcessingError> { /* … */ }
}
```

```rust
#[generate_core_api(
    effects: ["amboss_capabilities::persistence", "tests/outside_effects/mod.rs"],
    order_groups: [tally = 2, rounds = 1, outside = 2],
    jobs: [outside, ledger],
)]
#[derive(Debug, Serialize, Deserialize)]
pub enum AppCoreApi {}
```

The macro scans the crate it is called in – every `.rs` file below
`CARGO_MANIFEST_DIR` in a `src/` directory, its sub-crates' too –
and reads what each item is: a model is a struct deriving `Model`, a
view a function marked `#[view]`, a type any struct or enum. No list
names them. The models are those of the runtime's fixture app, as it is
compiled and run by `cargo test -p amboss_runtime`: the call in
[`runtime/tests/runtime.rs`](runtime/tests/runtime.rs), the models in
[`runtime/tests/tally_model/mod.rs`](runtime/tests/tally_model/mod.rs) and
[`runtime/tests/outside_model/mod.rs`](runtime/tests/outside_model/mod.rs)
(the bodies left out here; the second job, `ledger`, is there too). Amboss's
fixtures share one test crate, so their calls name what is read instead
(`scan: ["tests/tally_model", "tests/outside_model"]`); an app writes no
`scan:`.

A view – what a part of the UI shows, from any models – is a function
marked `#[amboss_generator::view]`, as in the generator's fixture
([`generator/tests/views_file/mod.rs`](generator/tests/views_file/mod.rs)):

```rust
#[amboss_generator::view]
pub fn item_counts(good: &MyGoodDomainModel, second: &MySecondDomainModel, now_ms: i64) -> ItemCounts { /* … */ }
```

You get:

- `TallyModelCommand`, `TallyModelQuery` and their outcome types —
  serialisable enums, one variant per method;
- `ViewsQuery`, `ViewKind` and `dirty_views(flags)`: which views a step
  made stale, derived from what each view function borrows;
- `AppState` with one lock per model, and the lock-taking code;
- `EventOutcome` with a trigger per call – `trigger_read__…`,
  `trigger_action__…`, `trigger_write__…` (which takes the job run) –,
  the effects enum and the capability plumbing;
- `jobs_due`: what the runtime asks the models after every change;
- one `ProcessingError` over all model errors; a shell reads it as an
  `ErrorMessage` – the error, and its display text as `message`;
- the SQL schema, `sql_save` and `sql_load` for every model;
- for a UniFFI shell, with the `uniffi` feature `#[generate_uniffi_api]`
  – the shell's `Event`, an exported async function per view and query,
  `ViewSeed`, `ViewKind` and `dirty_views`. It offers a shell no internal
  command.

### The marks: where each goes, and why

The generator reads the app's source, not its types: a mark is how a
piece of code tells it what that code is. An app names the generator
`amboss` (`amboss = { package = "amboss_generator", … }`), so the marks
read `#[amboss::…]`; the examples above quote Amboss's fixtures, which
spell it `amboss_generator`. What carries no mark needs none: a type
reached from a model, a command, a query or a view is found by that
reach, and a struct whose fields are `pub` is read and built by them.

| Mark | Where | Why – what the generator does with it |
|---|---|---|
| `#[derive(amboss::Model)]` | a model's struct | it is a model: a lock in `AppState`, its commands and queries, its SQL; `impl DomainModel` generated. Its fields are handed to the generated code behind the `api` module's key, so they may be private |
| `#[persist]` / `#[ephemeral]` | every field of a model | kept in the store, in one of the [persistence shapes](#persistence-shapes) / in memory only, `Default` at every load. One of the two on every field, so no field is lost at a kill by being forgotten |
| `#[amboss::validated]` | a type with private fields that a model stores or a view shows | it is made only by its own functions: the generated code reads its fields through a handout, and the SQL code builds it from them in their order |
| `#[amboss::validated(by = try_new)]` | such a type that a shell sends – a command's or a query's argument | the reader of a shell's bytes builds it with that function – the stored fields' values in their order, owned; it returns the type, or `Result<_, E>`, `E: Display + Send + Sync + 'static`, whose refusal is the shell's `RefusedArgument`, naming the parameter, the error kept in its `refusal` for the app's wording – [A refused argument is worded as its command's refusal](#a-refused-argument-is-worded-as-its-commands-refusal). A value a shell made up never skips the check |
| `#[amboss::view]` | a `pub fn` anywhere in the crate | a view: its query, its `ViewKind`, its stale notice from what it borrows – models, fields, the saving's standing (`&SaveStanding`) and its unsound spell (`&UnsoundSpell`); one that borrows no model may read a capability (its read view) – [Views](#views-and-stale-notices) |
| `#[amboss::shell_fn]` | a `pub fn` in a model-free sub-crate of the core | a pure function a shell calls synchronously, on its own thread, also once per frame: its `ShellFnKind`, its arguments and its value in the schema, the dispatcher `call_shell_fn`, a typed function in every layer's `ShellFns` – [Shell functions](#shell-functions) |
| `#[amboss::shell_open]` | one struct or enum of the crate | what a shell opens the app with – the database's path, and what else the start needs from the platform: rooted in the schema's `OpenMessage { open }`, written by every typed layer's `ShellOpen.message(open:)`, read back by the generated `open_from_flat` (in `runtime_api`) in the bridge's `BytesRuntime::open` – [the transport](runtime/shell_ffi/README.md#the-open-message). Its values cross as a command's arguments: a `validated(by = …)` type's refusal is `RefusedArgument` |
| `#[amboss::shell_start]` | one `pub fn` in a model-free sub-crate of the core, no parameters | the app's constants – what every shell takes from the core before it shows anything (a palette, a margin, a format): its return type joins the schema as `OpenAnswer.constants`, and the generated `open_answer_to_flat` calls it for every open's answer, a failed one's too. A shell function's purity and place, refused alike; no `Result`. Without the mark the answer has no `constants` field – [the open's answer](runtime/shell_ffi/README.md#the-opens-answer) |
| `#[amboss::worded]` | a struct or an enum of the core that a view holds – a notice, a reason | it crosses as its phrase: wherever a view holds it the schema holds the union `CorePhrase` of the phrases' part, every typed layer reads the layer's `CorePhrase`, and the core's writer words it with the app's `Phrasing`, which the bridge hands with the capabilities (`AppCapabilitiesImpl::new`'s last argument – a bridge without one does not compile). In what a shell sends, a query's or a shell function's result, refused, naming where – [A worded type](#a-worded-type-crosses-as-its-phrase) |
| `#[amboss::withheld]` | a struct or an enum whose values are never printed – a key, a sealed secret, a recovery phrase | it writes the type's `Debug` (`SealedRoot(withheld)`), so whatever holds it – an event the runtime logs – prints it so; every typed layer prints the same: Rust's `Debug`, Swift's `description`, `debugDescription` and `customMirror`, Kotlin's `toString`. Equality, bytes and schema are as without it – [A withheld type](#a-withheld-type-is-printed-as-its-name) |
| `#[amboss::model]` | a model's `impl` block whose functions take fields | makes `#[field]` legal on parameters, where Rust allows no attribute of its own |
| `#[field]` / `#[field(Model.field)]` | a parameter of a command, a query or a view | the function borrows one field – its own model's, or another's – not the model: the dispatch locks it once, a field borrowed `&mut` and `Ok` counts as changed. The model is named because a type does not name it (two models may hold fields of one type) |
| `#[amboss::internal]` | a command | only the core fires it: no shell is offered it |
| `#[amboss::ordered(group, by_id = arg, superseded)]` | a command a shell's event names | it runs in the order received – [Ordering](#ordering) |
| `#[amboss::job_check(job)]`, `#[amboss::job_run(job)]` | a function naming what is due, the command directly under it | a job: the runtime asks the check after every change and runs what is due – [Jobs](#jobs) |
| `#[amboss::platform_event(capability, …)]` | one command | it takes the named capabilities' platform events – [Platform events](#platform-events) |
| `#[amboss::two_phase]` with `commit!()` | a command | it computes under the read lock, then commits – [Two-phase commands](#two-phase-commands) |
| `#[capability]`, `#[effect(inline \| read \| write \| action)]` | an effect trait, each of its methods (Amboss's contracts, an app's own) | where a call runs: under the lock, off it, in a job's run; `#[capability]` makes the trait's inline view (`Inline<Trait>`) and its read view (`Read<Trait>`: the inline and the read methods, for a view or a query that borrows no model) – [Effects](#effects-and-their-kinds) |

Each mark is refused with its reason when it stands where it does not
belong; [The mechanisms](#the-mechanisms) quote the refusals.

### Structs inline

What a shell reads and sends crosses as FlatBuffers: the schema the
generator emits from the scan (`FLAT_SCHEMA`, `flatc` 25.9.23 writes the
shells' readers of it), a `table` for a struct or a variant's fields. A
struct all of whose fields are fixed-size – integers, floats, `bool`,
fieldless enums (their repr), arrays `[T; N]` of those, other such
structs, a newtype over one – is a FlatBuffers `struct` instead, by
itself, no mark: written inline where a table, a vector or another struct
holds it, each field at flatc's offset (aligned to its own size, the
padding zero, the size a multiple of the largest field's), a vector of
them one block of their bytes. No table to follow, none to count: a
stroke of 50,000 dots of 20 bytes (1 MB) writes in 0.31 ms and reads
back in 0.18 ms – the core's writer and reader, release build, an Apple
M3 Max, 2026-11-28 (`generator/flat_tests/tests/inline_cost.rs`, an
ignored measurement: `cargo test --release -p amboss_flat_tests --test
inline_cost -- --ignored --nocapture`). A table per point took 5.0 ms
to write and 5.2 to read in an app's ink strokes (2026-11-27).

- A struct over 256 bytes (`MOST_STRUCT_BYTES`) stays a table, as one
  holding itself does. The bound is Amboss's choice, not flatc's: flatc
  25.9.23 takes a struct of any size (one of 72,000 bytes, for every
  shell language), and FlatBuffers bounds only the inline part of the
  table that holds it, at 64 KiB (its vtable's offsets are 16 bits). A
  struct is copied whole wherever it is held, so a value type stays
  small; a record larger than 256 bytes is a table, read field by field.
- `Option<S>` is an absent field; `Vec<Option<S>>` holds an entry table
  per element – a vector of structs holds no absent one.
- A `#[amboss::validated(by = …)]` struct is read inline, then built by
  its function; its refusal is `RefusedArgument`, as a table's.
- Every layer writes and reads the same bytes: the core's writer and
  reader (`amboss_core::flat`: `InlineStruct`, `push_struct`,
  `struct_vector`, `FlatStruct`, bounds checked, a vector's block
  once) and the Rust typed layer over them; Dart reads with flatc's
  readers and puts the fields at the builder; Swift writes flatc's
  structs and reads at the offsets; Kotlin does both at the offsets
  itself. `flatc` gives Dart, Kotlin and Swift no arrays: an array
  `[T; N]` is the fields `<name>_0` … of the `.fbs`, the same bytes.
  Their typed layers hold it as a list, so a list of another length is
  refused, never written: Swift's struct `init` throws
  `AmbossValueError.wrongLength`, Dart's and Kotlin's writers throw an
  `ArgumentError` / `IllegalArgumentException`.

A struct's layout is its fields: adding, removing, reordering or retyping
one moves its offsets, and no field of a struct can be absent. Before a
release a struct changes in place; after it, a changed struct is a new
type.

A field's name in the `.fbs` is Amboss's. Where flatc 25.9.23's code of
a shell does not compile with the app's name – a union named as a
keyword flatc's Swift or Dart escapes (`left`, `right`, `in`, `on`: its
verifier or reader names a type tag it never declares), a field flatc's
Dart names `fb` (its import of `flat_buffers`), as a member of `Object`
(`to_string`) or private (`_hidden`) –, the `.fbs` names it
`amboss_<name>`, a shell function's parameter too. The bytes hold a
field at its slot, so nothing else changes: every typed layer names it
as the app does, a keyword escaped as the language escapes it (`$in` in
Dart, `` `in` `` in Swift and Kotlin, `r#in` in Rust); the prefix shows
in flatc's code alone. A command, a query, a view or a parameter may be
named as a keyword of Rust likewise (`r#move`). A field that takes the renamed one's name in one
of flatc's spellings (`amboss_in` or `ambossIn` beside `r#in`) is
refused, naming the field to rename.

A name nothing mends is refused when the schema is built – only what
breaks what a shell compiles, flatc's Dart and Swift and the four typed
layers –, in the app's own build, whichever shells it has. All of a
build's names are told at once, a compile error each: the languages, what
is named so and its place in the app's source, and why. A language's own
word is "reserved in" it; a name Amboss's or flatc's code has is "taken by
the generated" code:

```text
error: the name `reader` is taken by the generated Dart code and has to change: field `reader` of `Loan` (app_core/src/domain/loan.rs:8:9)
         flatc's Dart reader has a `reader` of its own
 --> app_core/src/api.rs:4:1

error: the name `as` is reserved in Swift and has to change: field `as` of `Loan` (app_core/src/domain/loan.rs:11:9)
         flatc's Swift code writes Swift's keyword `as` as it is
 --> app_core/src/api.rs:4:1

error: the name `copies_length` is taken by the generated Dart and Swift code and has to change: field `copies_length` of `Loan` (app_core/src/domain/loan.rs:14:9)
         clashes with field `copies` of `Loan` (app_core/src/domain/loan.rs:12:9): flatc takes the name for what it generates of `copies`
 --> app_core/src/api.rs:4:1
```

The compiler's arrow points at `#[generate_core_api]`, which reads the
domain's files itself: a macro has no span in a file it was not called in.

| Named so | Is refused as |
|---|---|
| `reader`, `int`, `override` | any field |
| `bool`, `double` | a field of what holds such a scalar |
| `fb_builder` | a scalar or a fieldless enum of a table, any field of an inline struct |
| `as`, `await`, `precedencegroup` (`unsafe`: an inline struct) | a field; `As`, `Precedencegroup`: a variant of a fieldless enum |
| `fbb` | a field of a table or a data enum's variant, a parameter |
| `read`, `modify` | a field of an inline struct, but a fieldless enum |
| `runtime`, a name ending in one `_` | a field that is a data enum |
| `x_length`, `x_byte_vector`, `xType` | a field beside a list, a text, a data enum `x` |
| `x_count`, `has_x`; `x_segment_array`; `mutable_x` | a field beside a list; a text; an inline struct `x`, but a data enum or a list of anything but numbers |
| `x_offset` | a number, a fieldless enum or an inline struct beside an `x` that is none of them |
| `Max`, `Min`, `StateError`, the enum's own name | a variant of a fieldless enum – of `ViewKind` too, which has one a view (a view `max`) |
| `List`, `Uint8List`, `StateError` | a struct or an enum; a data enum only where a variant's table is named so (`State::Error`) |
| `Companion`, `Suppress`; `Fn` where the app has a shell function | any type |
| `_Name` | a struct, or a data enum with a variant that holds something; a fieldless enum beside the type its reader reads (`_LoanReader` beside `Loan`) |
| `Event`, `Query`, any other type of the schema's own | a newtype |
| `message` | a command, a query, or a parameter of one |
| `hash_value` | a number or a `bool` of a struct a shell sends |
| a name whose first letter is lower case (`loan`, `_kind`, `r#type`) | any type: a struct, an enum, a newtype, a model |

A variant in lower case, which rustc warns of, is refused where it is a
keyword of Rust (`r#type`), in a fieldless enum also where Dart's, Swift's
or Kotlin's enum has the name or its language takes it for a modifier
(`values`, `index`, `byteSize`, `name`, `data`, `open`), and as `val`, `of`
or `read_flat` where the Rust layer names it. A type in lower case, which
rustc warns of too, is refused whatever its name, though some compile:
whether one does depends on every field, parameter and local of the
generated code beside it.

The list is recognised, not complete: it is there so that the message comes
before a shell's compiler stops at generated code. A name it misses is told
by that compiler, and is added then. Every name on it is compiled by
`generator/flat_tests/tests/names.rs`, where the compilers are, so that none
is refused for nothing – but a type in lower case, and what begins as a
layer's own names do, whether they compile or not.
Two names that collide in one language alone, and one a typed layer keeps
for its own (`_Kind` in Swift and Kotlin, `__hidden` in Rust), are the
layers' to know, which are asked when the schema is built too.

### A withheld type is printed as its name

*For* a value that may be on no screen but its own and in no log – a
key, a sealed secret, a recovery phrase.

```rust
// app_core: the type, marked – and no `Debug` derived
#[amboss::withheld]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedRoot(pub Vec<u8>);

#[derive(Debug, Clone)]
pub enum Transfer { Idle, Sealed(SealedRoot), Failed { reason: String } }

format!("{:?}", Transfer::Sealed(root)) // Sealed(SealedRoot(withheld))
```

The mark writes the type's `Debug`: its name and "(withheld)". What
holds the type – a model, an outcome, the event a shell emitted, a
`Vec`, an `Option`, a `Result` – derives `Debug` as ever and prints it
through that one, so the lines the runtime logs of every event show no
value of it. There is one `Debug` of a type, so a derived or a
hand-written one beside the mark does not compile: nothing prints the
values by accident.

Every typed layer prints it alike, by itself and in whatever holds it:

| Layer | Prints `SealedRoot(withheld)` in |
|---|---|
| Rust | `{:?}` |
| Swift | interpolation, `print`, `debugPrint`, `dump`, `String(describing:)`, `String(reflecting:)`; a `Mirror` of it has no children |
| Kotlin | a template, `toString()`, `println`; the members of a withheld union print the union's name |

Which variant a withheld enum holds is withheld too. Equality, hashing,
the bytes, the schema and the code of every type without the mark are as
without it, so the mark may be put on and taken off at any time. Two
withheld values that differ print alike: a test compares them with
`assert!(a == b)`, as `assert_eq!` shows nothing of either.

The mark says what is printed, nothing more. A field taken out of a
withheld value is a value like any other: where the inner type may be
read on its own (`SafeKey(pub Combination)`), mark it too – a type of a
contract is marked where it is declared.
`Serialize` and `Display` write what they write – an error's text is the
app's. The
mark does not reach the Dart layer (an enum prints its case, a newtype
its inner value; a class prints none) and UniFFI's records, which print
their fields.

**Refused:**

```text
`#[amboss::withheld]` marks a struct or an enum: a type whose values are never printed
`Sealed` is marked `#[amboss::withheld]`: a withheld type takes no generic parameters
`Sealed` is marked `#[amboss::withheld]`: it holds nothing to withhold
`Sealed` is marked `#[amboss::withheld]`: it derives `Debug`, which the mark writes – leave it out of the derive
`Sealed` is marked `#[amboss::withheld]`: it is also marked `#[amboss::worded]`, which crosses as its phrase, its values in it – keep one of the two
error[E0119]: conflicting implementations of trait `std::fmt::Debug` for type `Sealed`
`Sealed` is marked `#[amboss::withheld]` under `cfg_attr`: the typed layers are written whatever the core's cfgs are – mark it always
`Sealed.description`: named `description` in Swift, as what withholds the type's values is (`#[amboss::withheld]`); rename it
```

E0119 is rustc's, for a `Debug` derived above the mark or written by
hand. The last two are the schema's and the Swift layer's (`description`,
`debugDescription`, `customMirror`).

**Detail:** [`withheld.rs`](generator/generate_core_api_macro/src/withheld.rs)
(the mark), `Schema::withheld` in
[`generator/amboss_schema/src/lib.rs`](generator/amboss_schema/src/lib.rs)
(how it reaches the layers), the flat fixture's
[`shelf_case.rs`](generator/flat_fixture/src/domain/shelf_case.rs), which
the Rust, the Swift and the Kotlin layer print in `generator/flat_tests/`,
and [`runtime/tests/withheld.rs`](runtime/tests/withheld.rs) (the
runtime's log).

## The mechanisms

Everything the generator and the runtime offer an app, in one place: what
each mechanism is for, its rule, the least code that uses it, what the
generator refuses – in its own words, the names those of the example –,
and where the detail is. The marks are `amboss_generator`'s. The examples
are this repository's test fixtures, shortened (`runtime/tests/`,
`generator/tests/`, the mocks' own tests).

| Mechanism | What it is for |
|---|---|
| [Commands and queries](#commands-and-queries) | changing a model, asking it |
| [Views and stale notices](#views-and-stale-notices) | what a part of the UI shows, and when to pull it again |
| [Effects and their kinds](#effects-and-their-kinds) | calling the outside from a command |
| [Two-phase commands](#two-phase-commands) | a heavy computation that leaves the model readable |
| [Ordering](#ordering) | a shell's events that run in the order emitted |
| [Jobs](#jobs) | bringing the outside up to the model |
| [Watching](#watching) | a command run whenever what it reads changed |
| [Declared follow-ups](#declared-follow-ups) | a command that names only the follow-ups it declares |
| [The cycle check](#the-cycle-check) | no cycle of commands without an end, at compile time |
| [Platform events](#platform-events) | what a platform observed outside a call |
| [Facts](#facts) | the start, a return, the background, the recovery after a panic |
| [Saving the app state](#saving-the-app-state) | the models in the app's store, and what a shell tells its user |
| [Persistence shapes](#persistence-shapes) | which fields are kept, as which tables |
| [Values kept in files](#values-kept-in-files) | bytes beside the store, read after the start |
| [The clock](#the-clock) | the time the paces count on, in a test's hand |
| [The mocks](#the-mocks) | the outside in an app's tests |

### Commands and queries

*For* changing a model and asking it.

A `pub fn` of a model's `impl` that returns `Result<EventOutcome,
ItsError>` is a command; one that returns any other `Result<T, ItsError>`
is a query. A command borrows its model whole (`&mut self`, `&self`), only
the fields it needs, or nothing of it; a query reads – `&self`, `&`
fields –, never `&mut`. An owned argument is the caller's – the payload
of the generated enum's variant (`TallyModelCommand::Count(u64)`); a
borrowed one – another model, a field, a capability's inline methods – is
handed in by the generated dispatch, which takes exactly those locks,
each model once, always in the same order. What a command changed is
what it borrowed `&mut` – the dispatch names it once the command returned
`Ok` –; it says which calls to make and which commands follow, and waits
for none of them.

```rust
impl TallyModel {
    pub fn count(&mut self, key: u64) -> Result<EventOutcome, TallyModelProcessingError> {
        self.tallies.entry(key).or_insert(Tally { count: 0 }).count += 1;
        Ok(EventOutcome::no_further_follow_ups())
    }

    pub fn tally(&self, key: u64) -> Result<u32, TallyModelProcessingError> {
        Ok(self.tallies.get(&key).map_or(0, |tally| tally.count))
    }
}
```

A field is borrowed by a `#[field]` parameter – the model's `impl` marked
`#[amboss_generator::model]`, which makes the mark legal: `#[field] name:
&T` / `&mut T` is the own model's field `name`, `#[field(Model.name)]
alias: &T` another model's. Its model is locked once, a read lock when
nothing of it is borrowed `&mut`; a field borrowed `&mut` is named
changed by its own flag (`UpdatedModelsFlag::TallyModelTallies`), not the
model's. A function borrows a model whole or by its fields, never both,
and a field once; it never takes a model by value.

```rust
#[amboss_generator::model]
impl TallyModel {
    pub fn count(
        #[field] tallies: &mut HashMap<u64, Tally>,
        #[field(SettingsModel.step)] step: &u32,
        key: u64,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        tallies.entry(key).or_insert(Tally { count: 0 }).count += step;
        Ok(EventOutcome::no_further_follow_ups())
    }
}
```

The runtime runs them. A CLI or a test waits for all a command leads to;
a UI shell is answered when the change is made, and what the command
asked for runs on a thread of its own:

```rust
// a test: the command with all it leads to, then a query
block_on(runtime.process_event(TallyModelCommand::Count(7), &NoPublisher))?;
let count = runtime
    .process_query(TallyModelQuery::Tally(7))?
    .expect_tally_model_tally()
    .expect("a tally");

// a shell: emitted, received in the shell's order, its command called –
// answered when its change is made –, then the outcome processed
let changed = block_on(runtime.call_command(runtime.receive(command), &NoPublisher))?;
std::thread::spawn(move || runtime.process_outcome(changed, &NoPublisher));
```

`process_event` returns every step's flags, or the first error – a
follow-up that failed does not stop the others.

**Refused:**

```text
`TallyModel::count` takes its model by value: a command or a query borrows its model – `&mut self`, `&self` – or only the fields it needs (`#[field]` parameters), or nothing of it.
`TallyModel::tally` is a query – it does not return an `EventOutcome` – but borrows `&mut`: a query only reads – `&self`, `&` fields. If it changes the model it is a command.
`TallyModel::count`, parameter `step`: `SettingsModel` has no field `steps` – its fields: step, limit
`TallyModel::count` borrows `TallyModel` whole (`self`) and its field `tallies` (`tallies`): take the fields it needs or the model, not both
`TallyModel::bump` is `pub` but neither a command (`Result<EventOutcome, TallyModelProcessingError>`) nor a query (`Result<_, TallyModelProcessingError>`). On a domain model only commands and queries are `pub`: make helpers `pub(crate)` or fix the signature.
```

**Detail:** [`generator/readme.md` → *Commands*](generator/readme.md#commands),
[*Queries*](generator/readme.md#queries),
[*Generated API surface*](generator/readme.md#generated-api-surface);
which of them a shell may emit and ask:
[*UniFFI shell macro*](generator/readme.md#uniffi-shell-macro-generate_uniffi_api).

### Views and stale notices

*For* what a part of the UI shows, and for telling the shell when to pull
it again.

A view is a `pub fn` marked `#[amboss_generator::view]`, anywhere in the
crate. It borrows the
models it reads (`&Model`) or only their fields it reads
(`#[field(Model.name)] alias: &T`), may borrow a capability for its inline
methods (`clock: &impl ClockEffects` – a fast lookup under the read
locks, handed in by the generated dispatch), takes what only the shell
knows as owned arguments, and returns its view – a projection does not
fail. If a view takes a model lock, only quick capabilities can be
called: a view that borrows a model takes a capability's inline methods
only. A view that borrows no model holds no model lock, so it may read –
take the capability's read view (`&impl ReadCoverStoreEffects`, the
inline and the read methods; `&mut` where the read takes `&mut self`):
bytes a shell needs from a capability, a cover or a thumbnail, cross as
a view's. It watches no model and is never stale; the shell pulls it
when it shows it. A write or an action is a method of neither view, so
no view reaches one. The capability is bound for the view's call alone,
by its lock as a triggered read takes it – shared for `&`, alone for
`&mut`: two pulls of a `&` read run side by side, two of a `&mut` one
after the other, and a command's inline call on that capability waits
for a `&mut` read (none waits for a model). A view may borrow the app
state saving's standing too (`saving: &SaveStanding`, the runtime's,
under no model lock), and the unsound spell it is of
(`spell: &UnsoundSpell`): it is stale whenever the standing changes
([Saving the app state](#saving-the-app-state)). From what
each view borrows the generator derives `ViewKind` – what it watches
([Watching](#watching): a command can watch too)
(`ViewKind::watches`: a model's flag for `&Model`, a field's for a field)
– and `dirty_views(flags)`: a view is stale when a flag reaches what it
watches (`UpdatedModelsFlag::covers`: the same flag, a field of the model
it watches whole, the whole model of the field it watches). A step's
flags are what its command borrowed `&mut` – a model whole, a field –
once it returned `Ok`, added by the generated dispatch; a command sets
none. After every step the runtime hands the step's flags
to the shell's `ModelUpdatePublisher`; the shell maps them to the views
they made stale and pulls the ones it shows (`ViewsQuery`). No data is
pushed.

```rust
// tests/views_file/mod.rs
#[amboss_generator::view]
pub fn item_counts(good: &MyGoodDomainModel, second: &MySecondDomainModel, now_ms: i64) -> ItemCounts {
    ItemCounts { good: good.items.len(), second: second.items.len(), at_ms: now_ms }
}

#[amboss_generator::view]
pub fn second_texts(second: &MySecondDomainModel) -> Vec<String> { /* … */ }

// stale only when a step changed the tallies – not the model's other fields
#[amboss_generator::view]
pub fn tallied(#[field(TallyModel.tallies)] tallies: &HashMap<i32, Tally>) -> usize { tallies.len() }

// generator/flat_fixture/src/views.rs: no model borrowed, a capability read
#[amboss::view]
pub fn cover_image(store: &mut impl ReadCoverStoreEffects, book: BookId) -> Vec<u8> {
    if store.holds(book) { store.cover(book).unwrap_or_default() } else { Vec::new() }
}

// runtime/tests/saving_views/mod.rs: the problem bar's line of the saving
#[amboss_generator::view]
pub fn saving_line(saving: &SaveStanding) -> SavingLine { … }
```

```rust
// a step updated the second model: both views are stale
assert_eq!(
    dirty_views(&[UpdatedModelsFlag::MySecondDomainModel]).into_iter().collect::<Vec<_>>(),
    [ViewKind::ItemCounts, ViewKind::SecondTexts]
);

// the shell's hook: every step's flags, as soon as its change is made
impl ModelUpdatePublisher<AppCore> for RecordingPublisher {
    fn publish(
        &self,
        updated_models_flag: &[UpdatedModelsFlag],
    ) -> impl std::future::Future<Output = Result<(), ProcessingError>> + Send { /* … */ }
}
```

**Refused:**

```text
view function `item_counts`, argument `good`: a view only reads a model: take it as `&Model`
view function `item_counts`, argument `clock`: a view only reads: take a capability as `&impl Trait`, not `&mut` – a view that borrows no model may take its read view `&mut`; this one borrows `MyGoodDomainModel`
view function `photo`, argument `gallery`: a view runs under the models' read locks (it borrows `MyGoodDomainModel`): `GalleryEffects` is taken by its read view (`ReadGalleryEffects`), whose reads may take their time, and it is called under the model locks: if a query takes a model lock, only quick capabilities can be called: take its inline view, `&impl InlineGalleryEffects` (`inline_gallery_effects::InlineGalleryEffects`, made by `#[amboss_generator::capability]` on the trait) – it has the inline methods only; or read in a view or a query that borrows no model – it may take the read view –, or trigger the read in a command (`trigger_read__…`)
view function `saving_line`, argument `saving`: the saving's standing is the runtime's – a view only reads it: take it as `&SaveStanding`
view function `item_counts`, argument `scope`: only models and capabilities are borrowed; any other argument is owned
view function `tallied`, argument `tallies`: a view only reads a field: take it as `&T`
`tallied`, parameter `tallies`: a view has no model of its own: `tallies` names the model of its field – `#[field(Model.tallies)]`
view function `item_counts` returns nothing; a view function returns its view
two view functions are named `item_counts`; a view's name is its query and its ViewKind
```

**Detail:** [`generator/readme.md` → *Views*](generator/readme.md#views-views-);
the stale notice of a UniFFI shell:
[*UniFFI shell macro*](generator/readme.md#uniffi-shell-macro-generate_uniffi_api).

### Shell functions

Some of what a shell shows is computed from what the shell alone holds,
at the pace of the display: the frame of a page curl under a finger, how
far a pan moves the page, a layout. It is the core's logic, but an
emitted event answers with no value and a view is pulled off the UI
thread – neither answers within a frame. A **shell function** does: a pure function of the
core, called synchronously on the shell's own thread, without the runtime
and without a lock.

```rust
// app_core/geometry/src/curl.rs – a model-free sub-crate of the core
#[amboss::shell_fn]
pub fn curl_frame(size: Size, corner: Point, target: Point) -> CurlFrame { /* ... */ }
```

- **Pure, and held to it where a macro can.** The mark refuses a function
  that is not `pub`, is `async`, `unsafe`, generic or a method, takes a
  `&mut`, returns nothing, or whose body names `static`, `thread_local`,
  `rand`, `SystemTime` or `Instant`. `generate_core_api` refuses it outside
  a model-free sub-crate (`<core>/<sub_crate>/src/…`: what holds no model
  cannot read one), and refuses a parameter that is a model, a model's
  field or a capability – but for an `#[effect(inline)]` capability view
  (`measure: &impl InlineTextMeasure`), by the views' rule. The token check
  is a guard, not a proof: it reads the function's own body, not what the
  body calls. The same arguments give the same value; that stays the
  author's promise.
- **Its arguments and its value are schema types**, as a command's and a
  view's: `ShellFnArgs_<Function>` (a field per parameter, none for a
  function without) and `ShellFnResult_<Function> { value }`. A parameter
  may be borrowed (`&T`, `&str`, `&[T]`). A `#[amboss::validated(by = …)]`
  argument is built by its function – a refusal is `RefusedArgument`,
  named `ShellFns::<function>.<parameter>`. `Result<T, E: Display>` fails
  the call with `ShellFnFailed { function, reason }`.
- **A value the shell holds between calls is passed in and handed back**
  (an editor's base: `fn edited(base: EditBase, number: u64) -> Edited {
  base, on }`), never kept in the core: a shell function has no state.
- **Not for constants** (they come with the open's answer, once:
  `#[amboss::shell_start]`) **and not for what a view can carry**: what
  depends on a model is a view's field.

Generated in the `api` module, re-exported in `runtime_api`: `ShellFnKind`
(`#[repr(u16)]`, the functions by name – the kind a shell calls by), and
the dispatcher

```rust
pub fn call_shell_fn(kind: u16, args: &[u8] /*, measure: &impl TextMeasureEffects, … */) -> Result<Vec<u8>, ProcessingError>;
pub fn call_shell_fn_with<T>(kind: u16, args: &[u8], /* …, */ take: impl FnOnce(&[u8]) -> T) -> Result<T, ProcessingError>;
```

No runtime handle, no lock. A capability the functions take is one more
parameter each, lent by the caller. `call_shell_fn_with` lends the
result's bytes out of the thread's kept builder
(`amboss_core::flat::write_lent`), so a call allocates no buffer.
Every app has them: one without shell functions has an empty
`ShellFnKind`, and its dispatcher answers every kind as no function's
(`Malformed`) – a bridge's `call` hands on to it whatever the app holds.

Every typed layer writes `ShellFns`, a typed function per shell function
over a call the app's client supplies – the same shape in all four:

| Layer | Made with | A function |
|---|---|---|
| Swift | `ShellFns(call: AmbossShellRuntime.call)` | `try fns.curlFrame(size: …, corner: …, target: …)` |
| Kotlin | `ShellFns(AmbossShellRuntime::call)` | `fns.curlFrame(size, corner, target)` |
| Dart | `ShellFns((kind, args) => /* dart:ffi amboss_shell_call */)` | `fns.curlFrame(size: …, corner: …, target: …)` |
| Rust | `ShellFns(\|kind, args\| call_shell_fn(kind, args))` | `fns.curl_frame(size, corner, target)?` |

The transport's one synchronous entry is `amboss_shell_call`
([`runtime/shell_ffi`](runtime/shell_ffi/README.md#the-synchronous-call)),
measured there: about 60 ns for a function of two scalars and 0.3 µs for
one the size of a curl's frame (368 bytes of result), writing the
arguments and reading the result not counted.

Tests: the mark's refusals as `compile_fail` doctests on `shell_fn`
(`generator/src/lib.rs`) and in `generate_core_api_macro`'s `shell_fn`
tests; `generator/flat_tests/tests/shell_fns.rs` (the Rust layer through
the dispatcher), `tests/kotlin_layer.rs` (the Kotlin layer),
`generator/amboss_schema/tests/shell_fn_tests.rs` (the schema, a golden per
layer), `runtime/shell_ffi/tests/c_abi_call.rs` (through the C ABI).

### Effects and their kinds

*For* everything outside the model: a capability is a trait, and every
method says what kind of effect it is.

An `inline` method is called inside the change, under the model's lock:
the capability is the command's argument – the trait itself when every
method is inline (`&impl ClockEffects`), else its inline view, which
`#[capability]` on the trait makes. A trait with a `read` method gets a
read view too (`read_<trait>::Read<Trait>`: its inline and read methods),
which only a view or a query that borrows no model takes – off every
model lock, `&mut` allowed ([Views](#views-and-stale-notices)); taken
under a model lock it is refused. A `read` and an `action` are named in
the command's `EventOutcome` (`trigger_read__…`, `trigger_action__…`) and
run after the change, off every lock; a `write` is named only inside a
[job](#jobs)'s run. A call's result comes back as a command of its own,
named in `on_result` and marked `#[internal]`: only the core fires it, it
has no turn, and it meets the model as it is then. What each kind
promises is in the table of [How it runs](#how-it-runs-the-teppanyaki-restaurant).

```rust
#[amboss_generator::capability]
pub trait OutsideEffects {
    #[amboss_generator::effect(inline)]
    fn name_of(&self, key: u64) -> String;

    #[amboss_generator::effect(read)]
    fn look(&self, key: u64) -> Result<Option<u32>, OutsideError>;

    #[amboss_generator::effect(write)]
    fn put(&self, key: u64, count: u32) -> Result<(), OutsideError>;

    #[amboss_generator::effect(action, by_id = key)]
    fn ring(&self, key: u64) -> Result<u32, OutsideError>;
}
```

```rust
impl OutsideModel {
    /// An inline call, under the model's lock, on the capability's inline view.
    pub fn label(
        &mut self,
        key: u64,
        outside: &impl crate::outside_effects::inline_outside_effects::InlineOutsideEffects,
    ) -> Result<EventOutcome, OutsideModelProcessingError> {
        self.ends.push(format!("{key} is {}", outside.name_of(key)));
        Ok(EventOutcome::no_further_follow_ups())
    }

    /// A read: the change ends at once, the answer lands when it is there.
    pub fn look_up(&mut self, key: u64) -> Result<EventOutcome, OutsideModelProcessingError> {
        Ok(EventOutcome::plan()
            .trigger_read__outside_effects__look(key)
            .on_result(move |looked| {
                let found = looked.returned().and_then(Result::ok).flatten();
                [Events::from(OutsideModelCommand::LookedUp(key, found))]
            })
            .no_further_follow_ups())
    }

    /// The outside's answer, merged into the model as it is now.
    #[amboss_generator::internal]
    pub fn looked_up(&mut self, key: u64, found: Option<u32>) -> Result<EventOutcome, OutsideModelProcessingError> {
        let count = self.counts.get(&key).map_or(0, |count| count.count) + found.unwrap_or(0);
        self.counts.insert(key, Count { count });
        Ok(EventOutcome::no_further_follow_ups())
    }
}
```

A command that takes a capability's answer as it came – a `Result` among
its arguments (`title_written(&mut self, written: Result<(), String>)`) –
is marked `#[internal]`: no shell has an answer to give, and the shell
macro `generate_uniffi_api` refuses it unmarked. A
command may also name commands that follow without a call
(`follow_up_events_in_sequence`, `follow_up_events_in_parallel`).

**A follow-up once the change is saved**
(`follow_up_events_once_saved`) is for what may only be said when the
store holds what the step changed – "I have your items" to the sender,
who then stops holding them for this device. The runtime keeps the
events, in memory, until a write of the app state landed that holds the
step's change, then runs them one after the other in the order named
([Saving the app state](#saving-the-app-state) says when, and what a
kill, a failing write and a reloaded model do to them). The change that
counts is the one the step's flags name: every model the command
borrowed `&mut`.

```rust
impl TallyModel {
    /// Counts `first`; once that count is saved, each of `then` arrives.
    pub fn count_once_saved(
        &mut self,
        first: u64,
        then: Vec<u64>,
    ) -> Result<EventOutcome, TallyModelProcessingError> {
        self.bump(first);
        Ok(
            EventOutcome::plan()
                .follow_up_events_once_saved(
                    then.into_iter()
                        .map(|key| TallyModelCommand::KeysArrived(vec![key])),
                )
                .no_further_follow_ups(),
        )
    }
}
```

**Refused:**

```text
`OutsideEffects::look` does not say what kind of effect it is: mark it `#[effect(inline)]`, `#[effect(read)]` (optional `timeout = "30 s"`, `retries = 2`, `pause = "200 ms"`), `#[effect(write)]`, `#[effect(action)]` (optional `by_id = parameter` or `by_id = (parameter, parameter)`, `timeout = "10 min"`), `#[effect(runtime)]`
`HotspotEffects` has no `#[effect(inline)]` method, so nothing of it may be called inside the domain call – trigger its reads and actions (`trigger_read__…`, `trigger_action__…`), its writes in a job run
`CryptoEffects` has methods that are not `#[effect(inline)]`, and none of those may be called inside the domain call: take its inline view, `&impl InlineCryptoEffects` (`inline_crypto_effects::InlineCryptoEffects`, made by `#[amboss_generator::capability]` on the trait) – it has the inline methods only; trigger the others
`JobModel::title_written` takes a capability's answer (a `Result`): mark it `#[internal]`, only the core fires it
an `#[internal]` command cannot be `#[ordered]`: only the core fires it, there is no shell order to keep
```

A write named outside a run is refused by the compiler: every
`trigger_write__…` takes the run as its first argument. So is a read, a
write or an action called on an inline view: it has no such method.

**Detail:** [`generator/readme.md` → *Declaring effects*](generator/readme.md#declaring-effects)
(the kinds, `timeout`, `retries`, `pause`, `by_id`, `ReadEnd`, `ActionEnd`),
[*Commands*](generator/readme.md#commands) (the triggers, `on_result`,
`in_parallel`, `fire_and_forget`),
[*When and how to add follow-up events*](generator/readme.md#when-and-how-to-add-follow-up-events);
the follow-ups once saved: [`runtime/src/once_saved.rs`](runtime/src/once_saved.rs).

### Two-phase commands

*For* a command with a heavy computation – a hash of every imported
item – that must not keep the model's views and queries waiting.

`#[two_phase]` splits the command at the `commit!` in its body: the code
above it only reads and runs under the model's read lock, the code below
it writes and runs under the write lock. `commit!()` writes only if no
model the command reads was written since its computation read it, else
the whole command runs again (`amboss_core::TWO_PHASE_TRIES` times, then
once wholly under the write lock); `commit!(always)` writes whatever
changed meanwhile.

```rust
#[amboss_generator::two_phase]
pub fn add(&mut self, key: u64, by: u32) -> Result<EventOutcome, TallyModelProcessingError> {
    let sum = self.tallies.get(&key).map_or(0, |tally| tally.count) + by;   // computing: reads only
    commit!();
    self.tallies.insert(key, Tally { count: sum });                         // writing
    Ok(EventOutcome::no_further_follow_ups())
}
```

**Refused:**

```text
`#[two_phase]` command `add` has no `commit!()` at the top level of its body: the marker splits the computation (above it, reading only) from the writing (below it)
`add` has more than one `commit!`: a two-phase command splits once
`#[two_phase]` command `add` writes `OutsideModel` too: a two-phase command writes its own model only – take `&OutsideModel` to read it
`commit!` takes nothing – `commit!()`: written only if the models are unchanged since the computation – or `always` – `commit!(always)`: written whatever changed
```

**Detail:** [`generator/readme.md` → *Two-phase commands*](generator/readme.md#two-phase-commands-compute-under-the-read-lock-write-under-the-write-lock).

### Ordering

*For* a shell's events whose result depends on the ones emitted before
them: a position set while a slider is dragged, a turn, an undo.

`#[ordered]` gives each event a turn when the runtime receives it
(`Runtime::receive_event` for an event's bytes, `Runtime::receive` for a
typed event, on the shell's thread, in the order the shell emits), and the runtime makes the
changes of one order in that order, whatever thread each runs on
(`Runtime::call_command`); the turn ends when the change is made. A group
(`#[ordered(tally)]`) is one order shared by its commands, across models;
`by_id` keeps one order per id; `superseded` drops an event the same
command follows at once on its id. Every named group is declared with its
count of commands in `order_groups:`. Unordered and internal commands
never wait.

```rust
/// The shell's last set or clear of a key wins: they run in the order emitted, per key.
#[amboss_generator::ordered(tally, by_id = key)]
pub fn set(&mut self, key: u64, count: u32) -> Result<EventOutcome, TallyModelProcessingError> { /* … */ }

#[amboss_generator::ordered(tally, by_id = key)]
pub fn clear(&mut self, key: u64) -> Result<EventOutcome, TallyModelProcessingError> { /* … */ }

/// A slider's position: a show the next show of the key follows at once is superseded.
#[amboss_generator::ordered(by_id = key, superseded)]
pub fn show(&mut self, key: u64, count: u32) -> Result<EventOutcome, TallyModelProcessingError> { /* … */ }

/// A composite id: one key's rounds never wait for each other.
#[amboss_generator::ordered(rounds, by_id = (key, round))]
pub fn note_round(&mut self, key: u64, count: u32, round: u64) -> Result<EventOutcome, TallyModelProcessingError> { /* … */ }
```

```rust
#[generate_core_api(
    effects: ["amboss_capabilities::persistence", "tests/outside_effects/mod.rs"],
    order_groups: [tally = 2, rounds = 1, outside = 2],
    jobs: [outside, ledger],
)]
```

**Refused:**

```text
Order group `tally` has 3 commands, `order_groups:` says 2:   (and a line per command)
Order group `tally` is not in `order_groups: [...]` of `generate_core_api`: add `tally = 2` – its commands:   (and a line per command)
Order group `tali` in `order_groups:` has no command marked `#[ordered(tali)]`
an `#[internal]` command cannot be `#[ordered]`: only the core fires it, there is no shell order to keep
```

**Detail:** [`generator/readme.md` → *Ordered*](generator/readme.md#ordered-the-shells-events-in-the-order-emitted).

### Jobs

*For* bringing one kind of thing outside – a file, a gallery item, the
radio's state – up to the model. No command does that, and none starts
it.

A job is declared in `jobs: […]`. Its check, `#[job_check(outside)]`,
reads state only and answers every thing that is due and by when
(`JobDue<Id>`); directly under it stands its run, `#[job_run(outside)]`,
a command – internal by that mark – that takes the thing's id and
`run: &JobRun`. After every change the runtime asks the checks and starts
a run for each thing that is due and has none: never two runs for one
thing, different things at the same time. A run has one shape: its
command names one step – a call, with the internal command that records
its result – and is asked again, the same event on the model as it is
then, until its outcome names no step. Every `trigger_write__…` takes the
run, so a write exists only inside one.

```rust
/// Synced once a key was left alone for 100 ms, at the latest 400 ms after its first change not synced yet.
const PACE: Pace = Pace::new(Duration::from_millis(100), Duration::from_millis(400));

impl OutsideModel {
    /// What is due, and by when: every unsynced key the outside did not refuse, at the pace.
    #[amboss_generator::job_check(outside)]
    pub fn outside_due(&self) -> Result<Vec<JobDue<u64>>, OutsideModelProcessingError> {
        Ok(self.unsynced.iter()
            .filter(|(key, _)| !self.refused.contains(key))
            .map(|(key, unsynced)| JobDue::new(*key, PACE.due_ms(unsynced.first_ms, unsynced.last_ms)))
            .collect())
    }

    /// A run for `key`, asked until it names no step. It alone chooses, from where the run is.
    #[amboss_generator::job_run(outside)]
    pub fn run_outside(&mut self, key: u64, run: &JobRun) -> Result<EventOutcome, OutsideModelProcessingError> {
        let outside = match self.passing.remove(&key) {
            // not begun: read the outside
            None => {
                return Ok(EventOutcome::plan()
                    .trigger_read__outside_effects__look(key)
                    .on_result(move |looked: ReadEnd<Result<Option<u32>, OutsideError>>| {
                        let outside = looked.returned().and_then(Result::ok).flatten();
                        [Events::from(OutsideModelCommand::OutsideLooked(key, outside))]
                    })
                    .no_further_follow_ups());
            }
            // the put is recorded: no step named, the run is over
            Some(Passing::Put) => return Ok(EventOutcome::no_further_follow_ups()),
            Some(Passing::Looked(outside)) => outside,
        };
        let Some(count) = self.counts.get(&key).map(|count| count.count) else {
            return Ok(EventOutcome::no_further_follow_ups());
        };
        if outside == Some(count) {
            // the outside holds it already: synced, nothing to write
            self.unsynced.remove(&key);
            return Ok(EventOutcome::no_further_follow_ups());
        }
        // looked, and it differs: write the model's count as it is now – the write takes the run
        Ok(EventOutcome::plan()
            .trigger_write__outside_effects__put(run, key, count)
            .on_result(move |put| {
                let put = match put {
                    Ok(()) => Put::Written,
                    Err(OutsideError::Busy) => Put::Busy,
                    Err(OutsideError::Refused) => Put::Refused,
                };
                [Events::from(OutsideModelCommand::RecordOutside(key, count, put))]
            })
            .no_further_follow_ups())
    }

    /// What the outside held, recorded for the run's command. It names no step.
    #[amboss_generator::internal]
    pub fn outside_looked(&mut self, key: u64, outside: Option<u32>) -> Result<EventOutcome, OutsideModelProcessingError> {
        self.passing.insert(key, Passing::Looked(outside));
        Ok(EventOutcome::no_further_follow_ups())
    }
}
```

What the runtime does with them:

- **Who starts the runs.** The job thread –
  `Runtime::start_jobs(now_ms, publisher, on_failed_run)`: each thing
  when it is due on `now_ms`, the clock the commands stamp their changes
  on, each run on a thread of its own; `on_failed_run` is told every run
  that ended with errors or panicked.
  `run_due_jobs(now_ms, &publisher) -> JobsRan` runs what is due at
  `now_ms` on the caller's thread, one run after the other – a test
  harness, a shell without the thread; not beside `start_jobs`.
- **A flush** – `flush_jobs(&publisher)`, for backgrounding and
  shutdown – runs everything named, now, whatever its time: a thing in a
  run is waited for, one at rest does not rest. It needs no thread, does
  not mind a pause, and returns the things still named.
- **Paused jobs** – `pause_jobs()` until `resume_jobs()`, while the app
  is in the background – start no run, neither on the job thread nor by
  `run_due_jobs`. A run in flight ends.
- **While the device sleeps** the job thread's wait stands still: it
  counts on the system's monotonic clock, which stops in a phone's deep
  sleep, so a thing due in an hour can come hours late – the thread asks
  again at the next change, whatever woke the device. Timed work that
  must not wait for the user arms a wake for its due time (the
  background wake, `wake_at` – a write, so from the job's run) and takes
  the wake's platform event as a fact; Android keeps the device awake
  until the run arms the next one.
- **No job spins.** Whatever the check answers, a thing gets at most
  `RUNS_A_SECOND` (3) runs within `RUN_REST` (1 s), and none within
  `RUN_REST` after a run that failed or panicked – when to try again is
  the model's to say, with a later due time. A thing due again at once
  after each run (a rename first, then the delete) gets its next runs at
  once – three –, then one a third of a second. A flush and one
  `run_due_jobs` call give a thing at most three runs. The floor counts
  on the clock the thing is due on, so a harness moves its clock a second
  on instead of sleeping ([The clock](#the-clock)).
- **A run without end** – a command that still names a step after
  `STEPS_A_RUN` (32) askings – is ended as failed, with
  `ProcessingError::RunWithoutEnd { job, steps }`. A step's error or
  panic ends a run as failed too.
- **A step that panics** in a run leaves its model as it was before the
  step – the model is cloned before each step of a run and put back
  (`amboss_core::run_step`): nothing another thing has not synced yet is
  lost, the run is reported and its thing is free again.
- **Outside a run** a run's command is refused:
  `ProcessingError::OutsideJobRun`.
- **A stale answer starts no run.** What a check answered is as old as
  its asking: a thing whose run ended since the checks were asked gets no
  run from that answer – that run may have brought the thing up, or found
  that it never will be –, the checks are asked again first.

**Refused** – each of the job's own with the shape to write:

```text
the job `outside`: between its check `OutsideModel::outside_due` and its run `OutsideModel::run_outside` stands `ended` – the run stands directly under its check. The shape:
    #[job_check(outside)]
    pub fn outside_due(&self) -> Result<Vec<amboss_core::JobDue<Id>>, E> { … }
    #[job_run(outside)]
    pub fn run_outside(&mut self, id: Id, run: &amboss_core::JobRun) -> Result<EventOutcome, E> { … }
the job `outside`: its check `OutsideModel::outside_due` and its run `OutsideModel::run_outside` stand in the wrong order, the run above its check – the check comes first, the run directly under it. …
the job `outside`: its check `OutsideModel::outside_due` has no run – under it stands `ended`, not a command marked `#[job_run(outside)]`. …
the job `outside`: it is declared (`jobs: [outside]`), but no function is marked `#[job_check(outside)]` and no command `#[job_run(outside)]`. …
`outsid` is no job of this app: declare it, `jobs: [outsid]`
`outside_due`: a `#[job_check]` function reads state only – `&self` or `&` fields (`#[field]`), other models by `&`, a capability's inline view (the clock) – and takes no value: the runtime has none to hand it. It answers `Result<Vec<amboss_core::JobDue<Id>>, _>`
`run_outside`: a `#[job_run]` command is internal by itself – only the runtime starts a run: delete `#[internal]`
`run_outside`: a `#[job_run]` command cannot be `#[ordered]`: only the runtime starts it, there is no shell order to keep
`run_outside`: a `#[job_run]` command takes the run it starts: `run: &amboss_core::JobRun`
```

**Detail:** [`generator/readme.md` → *Jobs*](generator/readme.md#jobs-jobs-)
(the check and the pace, the run's steps, a step that panics, a domain
unit test of a run); the job book: [`runtime/src/jobs.rs`](runtime/src/jobs.rs).

### Watching

*For* a command that must follow a change, whoever made it – a button, an
import, a settle, a job's record: a total kept up to date, the next step
of a protocol once its state moved.

A function **watches** the fields it borrows `&`: a model borrowed whole
(`&self`, `&OtherModel`) all of that model's fields, a `#[field]`
parameter its field. A view watches by nature – a change makes it stale
([Views](#views-and-stale-notices)). A command marked
`#[amboss_generator::watch]` is a **watcher**: after a step whose flags
cover what it watches, the runtime fires it. There is no list to write:
the `&` parameters are the list. What a watcher borrows `&mut` it
changes and never watches – `&mut` and `Ok` count as a change always, so
a watched `&mut` field would fire its command for ever; and since a
field is borrowed once, a watcher's own change never fires it.

```rust
// runtime/tests/watch_model/mod.rs
/// Notes the total of the counts, whenever they changed.
#[amboss_generator::watch]
pub fn note_total(
    #[field] counts: &HashMap<u64, Count>,
    #[field] totals: &mut Vec<u32>,
) -> Result<EventOutcome, WatchModelProcessingError> {
    totals.push(counts.values().map(|count| count.count).sum());
    Ok(EventOutcome::no_further_follow_ups())
}
```

- **A firing is a thing in the jobs' book**, keyed by the watcher's name
  (`<Model>::<command>`): after every step the runtime notes the watchers
  its flags cover (`CoreEvent::watchers_of`) as pending, and runs them
  where the jobs run – the job thread, `run_due_jobs` (the firings first,
  in the order noted), `flush_jobs`. Never two firings of one watcher at
  once, at most three a second, a second's rest after one that failed; a
  pause fires nothing, a flush fires what is pending.
- **Coalesced**: a watcher is pending once, however many steps covered
  it. Its firing takes the pending entry as it starts, so a change made
  meanwhile – by its own follow-ups too – fires it once more after it.
  It meets the models as they are then, as a settle does.
- **A cycle is refused, or cut.** A cycle of watchers alone does not
  compile, nor one through declared follow-ups without a marked end
  ([The cycle check](#the-cycle-check)). What the check cannot see – a
  marked cycle whose end does not come, a cycle through follow-ups no
  command declares – the runtime cuts: a firing fired by a step of
  another firing's chain – its step and all that step led to – is one
  deeper; one deeper than `STEPS_A_RUN` (32) is not run, its run fails
  with `ProcessingError::RunWithoutEnd`, the watcher's name as the job.
  Only a cycle makes a chain that long. Once-saved follow-ups and the job
  runs a firing made due are no part of its chain.
- **Loading, a reload, a kill.** Loading is no step and fires nothing; a
  reload after a panic fires nothing either – the recovery's commands do,
  by what they change. A kill loses the pending firings.
- **Internal by its mark**: neither shell macro offers a watcher.

**Refused** – each naming the command:

```text
`WatchModel::note_total`: a watcher takes no event argument – the runtime fires it with none: what it needs it borrows (`&self`, `&OtherModel`, `#[field]`)
`WatchModel::note_total`: a watcher takes no `&JobRun`: a firing is no job's run – a write is a job's (`#[job_run]`)
`WatchModel::note_total`: a watcher is internal by itself – only the runtime fires it: delete `#[internal]`
`WatchModel::note_total`: a watcher cannot be `#[ordered]`: only the runtime fires it, there is no shell order to keep
`WatchModel::note_total`: a watcher is a command – it returns `Result<EventOutcome, _>`, which the runtime fires
`WatchModel::note_total`: a watcher watches what it borrows `&` – `&self`, `&OtherModel`, a `#[field]` parameter –, and this one borrows nothing so
`WatchModel::note_total`: `#[watch]` takes nothing – what the command borrows `&` is what it watches
```

`#[job_run]`, `#[job_check]` and `#[platform_event]` beside `#[watch]` are
refused the same way.

**Detail:** [`generator/readme.md` → *Watching*](generator/readme.md#watching-watch);
the firings: [`runtime/src/watching.rs`](runtime/src/watching.rs).

### Declared follow-ups

*For* a command whose follow-ups are part of its contract: a chain of
steps, a protocol's next message. Its signature says which commands may
follow it, and nothing else compiles.

A command marked `#[amboss_generator::follows(…)]` names the commands
that may follow it – its own model's by the function's name, another
model's as `Model::function` – and returns an outcome of its follow-up
type, `EventOutcome<<Model><Command>FollowUps>`: a generated enum with a
variant per command named, whose constructors begin the outcome and
which an `on_result` closure returns. Typed and untyped coexist: a
command without the mark returns `EventOutcome` and names any event.

```rust
// generator/tests/follows_ledger_file/mod.rs
#[amboss_generator::follows(note, BellModel::ring)]
pub fn tally(value: u32) -> Result<EventOutcome<LedgerModelTallyFollowUps>, LedgerModelProcessingError> {
    Ok(LedgerModelTallyFollowUps::follow_up_events_in_sequence([
        LedgerModelTallyFollowUps::Note(value),
        LedgerModelTallyFollowUps::Note(value + 1),
    ])
    .follow_up_events_in_parallel([LedgerModelTallyFollowUps::BellModelRing])
    .no_further_follow_ups())
}
```

- **Only what it declared**: a follow-up of any other command is no value
  of the type – a compile error (`E0277`).
- **A settle is a follow-up**: the closure on a call's end returns the
  type too, so the commands that take the call's result are named in the
  mark.
- **Merging**: an outcome takes one whose follow-ups it may name – a
  declared type's into `EventOutcome`, never the other way. A helper of
  a declaring command returns the command's outcome type.
- **At run time nothing differs**: the dispatch erases the type; every
  step ends as an `EventOutcome`.

**Refused** – each naming the command:

```text
`LedgerModel::tally`: `BellModel::rings` is a query: only a command follows
`LedgerModel::tally`: `BellModel` has no command `chime`
`LedgerModel::tally`: `ShelfModel` is no model of this app
`LedgerModel::tally`: `LedgerModel::note` is named twice
`LedgerModel::tally`: a command that declares its follow-ups returns an outcome of its follow-up type: `Result<EventOutcome<LedgerModelTallyFollowUps>, _>`
`LedgerModel::tally`: only a command declares its follow-ups – it returns `Result<EventOutcome<…>, _>`
`LedgerModel::tally`: `#[follows(…)]` names the commands that may follow: `#[follows(count, OtherModel::ring)]` – `#[follows()]` when none may
`LedgerModel::tally` returns an outcome of a follow-up type but declares none: mark it `#[amboss_generator::follows(…)]` – its type is `LedgerModelTallyFollowUps` –, or return `EventOutcome`
```

**Detail:** [`generator/readme.md` → *Declared follow-ups*](generator/readme.md#declared-follow-ups-follows);
the mark's doctests (`amboss_generator::follows`).

### The cycle check

*For* finding, at compile time, commands that make each other run for
ever.

`generate_core_api` builds the graph of the app's commands from their
signatures and marks:

- a **watch** edge from every command whose `&mut` borrows cover what a
  watcher watches, to that watcher ([Watching](#watching));
- a **follow-up** edge from a command that declares its follow-ups to
  each command it names ([Declared follow-ups](#declared-follow-ups)) – a
  **settle** edge where that command takes a call's end (`Result`,
  `ReadEnd`, `ActionEnd`).

A cycle of watch edges alone is a compile error always: each change
fires the next, and nothing in it decides to stop. A cycle holding a
follow-up or settle edge is a compile error unless one of its commands
is marked `#[amboss_generator::cycle_ends("why it ends")]` – the
condition that command reads which ends the cycle. The mark on a command
of no such cycle is an error too.

```rust
// runtime/tests/watch_model/mod.rs: rings again whenever it rang
#[amboss_generator::watch]
#[amboss_generator::follows(ring)]
#[amboss_generator::cycle_ends("the fixture's cycle: it rings until the runtime's bound")]
pub fn ring_on(#[field] rings: &u32) -> Result<EventOutcome<WatchModelRingOnFollowUps>, WatchModelProcessingError> { … }
```

- **What it covers – the declared edges only.** A command that does not
  declare its follow-ups has no follow-up edges: its follow-ups are
  unknown to the check, and a cycle through them is not seen. Declare
  the follow-ups of a chain's commands to have its cycles checked.
- **What guards the rest**: the runtime's bound on a watcher's chain
  ([Watching](#watching): `STEPS_A_RUN`) – for a marked cycle through a
  watcher whose end does not come, and for one through undeclared
  follow-ups. A cycle of follow-ups with no watcher in it has no bound at
  run time: its end is the mark's reason.

**Refused** – each cycle told step by step:

```text
a cycle of watchers without an end – each change fires the next: `BellModel::chime` changes `BellModel.chimes`, which `BellModel::echo` watches; `BellModel::echo` changes `BellModel.rings`, which `BellModel::chime` watches. Nothing in it decides to stop, and no `#[cycle_ends]` can: break it – a watcher must not change, through other watchers, what it watches
a cycle of commands without a marked end: `BellModel::ring_on` names `BellModel::ring` as its follow-up; `BellModel::ring` changes `BellModel.rings`, which `BellModel::ring_on` watches. Mark the command whose condition ends it `#[amboss_generator::cycle_ends("why it ends")]`, or break the cycle
`BellModel::quieten`: `#[cycle_ends]` on a command of no cycle of declared follow-ups – the check sees the follow-ups a command declares (`#[follows(…)]`) and the watchers: declare the cycle's follow-ups, or delete the mark
`BellModel::quieten`: `#[cycle_ends("…")]` says why the cycle ends here: the condition this command reads
`BellModel::quieten`: `#[cycle_ends("…")]` with an empty reason: say why the cycle ends here
`BellModel::loud`: only a command ends a cycle – a query runs after nothing
```

**Detail:** [`generator/readme.md` → *The cycle check*](generator/readme.md#the-cycle-check-cycle_ends);
the graph: [`generator/generate_core_api_macro/src/generating/command_graph.rs`](generator/generate_core_api_macro/src/generating/command_graph.rs).

### Platform events

*For* what a platform observed outside a call: a file changed, a purchase
settled elsewhere, a frame came in.

A capability's Swift, Kotlin or Rust threads report each event into the
capability's registry (`amboss_platform_events::Registry`), which hands
it to the app's sink the moment it lands – or keeps it, the newest
`BUFFERED_MAX` (1024), until a sink is installed, and replays it then, in
order. The app writes the command that takes them and marks it
`#[platform_event(<capability>)]`: internal, the events its one value
argument, a `Vec`. `Runtime::start_platform_events` starts one queue and
one worker and installs the queue as the sink in every named capability's
registry (`<capability>::platform_events::install`); a platform's thread
only enqueues and never waits on a model lock. A burst queued while the
worker was busy is one fact: one command per marked command, each run
with its follow-ups before the next batch is taken.

```rust
// a capability of the app's own, in the shape Amboss's capabilities have
pub mod keys {
    pub mod platform_events {
        use amboss_capabilities::platform_events::{Registry, Sink};

        static PLATFORM_EVENTS: Registry<u64> = Registry::new();

        pub fn install(sink: Sink<u64>) {
            PLATFORM_EVENTS.install(sink);
        }

        pub fn report(event: u64) {
            PLATFORM_EVENTS.report(event);
        }
    }
}
```

```rust
/// The keys the platform reported, a burst as one batch: each counted.
#[amboss_generator::platform_event(crate::platform::keys)]
pub fn keys_arrived(
    &mut self,
    outside_model: &OutsideModel,
    keys: Vec<u64>,
) -> Result<EventOutcome, TallyModelProcessingError> { /* … */ }
```

```rust
// the shell, once per process – the runtime in an `Arc`
runtime.start_platform_events(NoPublisher, |_| {})?;

// a harness without the worker: the same commands, on the caller's thread
block_on(runtime.report_platform_events(
    vec![PlatformEvent::KeysArrived(7), PlatformEvent::KeysArrived(8)],
    &NoPublisher,
))?;
```

`PlatformEvent` is generated: one event, a variant per marked command.

**Refused:**

```text
`keys_arrived`: `#[platform_event(…)]` names the capabilities whose platform events the command takes: `#[platform_event(document_folder)]`, `#[platform_event(wire, nearby)]`, a module of the app's own by its path – `#[platform_event(crate::platform::keys)]`
`keys_arrived`: an `#[platform_event]` function is a command: it returns `Result<EventOutcome, _>`
`keys_arrived`: an `#[platform_event]` command takes its platform events as its one argument, a `Vec<…>` – beside its models and capabilities: `events: Vec<DocumentFolderEvent>`
`keys_arrived`: an `#[platform_event]` command cannot be `#[ordered]`: only the core fires it, there is no shell order to keep
`keys_arrived`: an `#[platform_event]` command takes no `run: &JobRun`: it is fired when its platform events land, outside every run
the platform events of `amboss_capabilities::document_folder` are taken twice, by `TodoListsModel::folder_changed` and `BackupModel::backup_changed`: a capability's platform events go to one command
```

**Detail:** [`generator/readme.md` → *Facts and platform events*](generator/readme.md#facts-and-platform-events)
(several capabilities in one command, the order within a batch,
`start_platform_event_worker` for an app that maps them by hand); the
registry: [`capabilities/platform_events/src/lib.rs`](capabilities/platform_events/src/lib.rs).

### Facts

*For* what the app is told, not what the user did: it started, came back,
left the foreground; a step panicked and a model was reloaded.

A fact is a command of the model it concerns, `#[internal]`. One that
concerns several models lives in the model doing most of the work and
names the others' commands as its follow-ups. The runtime knows no app,
so the app keeps a thin layer of its own over it: which command each fact
fires and what the runtime does around it, which command recovers which
reloaded model, and its migrations. Timed work of the domain is no fact:
it is a job, whose check names the time.

- **The start**, once. `LoadedRuntime::new(config, capabilities)` runs
  the app's migrations and loads the state – or fails with an
  `OpenFailed`, why beside the error ([why an open
  failed](runtime/shell_ffi/README.md#why-an-open-failed): the store's
  SQLite or file-system error, the migrations' `MigrationFailure`; a
  state that does not open can be [set
  aside](runtime/shell_ffi/README.md#setting-the-state-aside));
  `activate()` hands out the
  `Runtime` – which takes events from then on – and the `AppStart`;
  `report_start(app_start, command, &publisher)` runs the start's command
  with all it leads to and consumes the `AppStart`. The two are apart
  because a shell wires its listeners to the activated runtime before its
  UI can take the start's work.
- **A return, the background**: `process_event(command, &publisher)`.
  Around it the layer flushes and pauses the jobs when the app is
  backgrounded and resumes them on a return ([Jobs](#jobs)). A shell tells
  the leave at once, in order with the return, and asks for the save after
  it ([the transport's two
  calls](runtime/shell_ffi/README.md#leaving-the-foreground)): the layer
  notes the leave without a write or a wait, and pauses the jobs at the
  save only where the app is still away. A fact that another can pass – a
  leave's and a return's, each on a thread – gets its place in the order
  as it is told.
- **The recovery after a panic.** A step outside a job's run that panics
  poisons its model: the runtime reloads it from the store – what was not
  written is lost, every ephemeral field is back at `Default`. What the
  start put there – a device's name, a listing, a capability's answer –
  the app puts back with its plan:
  `runtime.on_models_recovered(plan, publisher)` (set once, after the
  activation, the runtime in an `Arc`), `plan(&[ModelKind]) ->
  Vec<Events>`, each a command of a reloaded model. They run in order on
  a thread of the runtime's – no turn and no lock waits for them –,
  published as every step, one that fails not stopping the next; a model
  reloaded again while its own plan runs is not planned again, so a plan
  that panics does not loop. The plan costs nothing until a panic;
  cloning every model before every step would cost a clone per command.
  (A step of a run that panics poisons nothing: [Jobs](#jobs).)
- `run_fact(command, &publisher)` is for a caller that must not be held
  by what a fact leads to – the platform events' worker: the command's
  own step and its follow-ups, what those schedule handed back unrun.

```rust
let (runtime, start) = LoadedRuntime::<AppCore, _>::new(RuntimeConfig::new(migrate), capabilities)?
    .activate();
block_on(runtime.report_start(start, TallyModelCommand::CountThen(10, vec![11]), &publisher))?;
```

```rust
runtime.on_models_recovered(
    move |reloaded: &[ModelKind]| vec![Events::from(TallyModelCommand::Prime)],
    publisher.clone(),
);
```

**Refused** by the types, not the generator: only `activate()` makes an
`AppStart` and `report_start` takes it, so no event runs before the
activation and a runtime reports at most one start.

**Detail:** [`generator/readme.md` → *Facts and platform events*](generator/readme.md#facts-and-platform-events);
[`runtime/src/executor.rs`](runtime/src/executor.rs) (`LoadedRuntime`,
`report_start`, `on_models_recovered`, `run_fact`).

### Saving the app state

*For* keeping the changed models in the app's store (SQLite) without a
step ever waiting for the disk – and for a shell that tells its user when
that does not work.

The app's state in its store is the runtime's own job: one thing in the
job book (`JobKey::app_state()`), whose run writes every changed model in
one transaction. A step records which models it changed and returns –
only what is saved counts: a step whose flags name ephemeral fields only
(`#[field] primed: &mut bool` of an `#[ephemeral]` field), or a model of
ephemeral fields only, leaves nothing to write, and what it names for once
its change is saved follows at once. The
state is due once nothing changed for 1 s, or 3 s after the first
unwritten change, whichever comes first (`PERSISTENCE_PACE`: its `quiet`
and `latest`, public for a harness that moves the runtime's clock past
them); the job thread
(`Runtime::start_jobs`) writes it then, as it starts every other run.
There is no persistence thread of its own: **without `start_jobs` nothing
is written until someone asks** (`run_due_jobs`, `flush_jobs`,
`flush_persistence_now`, `shutdown`).

```rust
// every changed standing, from now on – the pull, `app_state_save()`, is for the start
runtime.on_app_state_save_changed(move |save: AppStateSave| {
    heard.lock().expect("told lock").push(save.standing);
});

// the user says the storage's trouble is solved
let checked = runtime.check_app_state_saving();
```

- **A failed write** is reported to `on_failed_run` as the app state's,
  its models still pending, and is tried again by a pace of its own: a
  failure that may pass (`PersistenceError::kind`: the store busy,
  anything not known to last) after 1 s, 2 s, 4 s … up to a minute; one
  that lasts until the user acts (the storage full, the store not
  writable or read-only) every minute (`RESERVE_PACE`, or
  `RuntimeConfig::with_reserve_pace`) – a flush tries at once.
- **A full storage.** A store opened with a reserve
  (`SqlitePersistence::with_reserve`) has space to give: when the write
  is refused for lack of space, the run gives the reserve up and writes
  again at once – the write lands, the flush answers written. The reserve
  is made again by the app state's runs, tried every `RESERVE_PACE` while
  it is spent; never while a write fails.
- **What a shell tells its user** is
  `Runtime::app_state_save().standing`, a `SaveStanding`: `Sound`;
  `StorageFull` (everything is written, the reserve is spent – or could
  not be made at the open); `NotSaved` with what the failure means
  (`FailureKind`), when the first write failed (`since_ms`, the wall
  clock – it goes on while the device sleeps) and how many tries failed
  since; `Paused`, the same after `Runtime::pause_app_state_saving()`.
  `Runtime::on_app_state_save_changed(listener)` tells every change of
  the standing, each failed try included (its count).
- **The core reaches the standing.** A view may borrow it
  (`saving: &SaveStanding`, `amboss_core::SaveStanding`, re-exported by
  the runtime): bound from the app state as the runtime told it last,
  under no model lock. Such a view watches `UpdatedModelsFlag::SaveStanding`
  – a flag generated only in an app with one; it names no model
  (`containing_model()` is `None`) – and the runtime publishes that flag
  whenever the standing changes, with the next step's flags or by the job
  thread after the app state's run (`run_due_jobs` and `flush_jobs`
  likewise), and never else: the problem bar's line of the saving is a
  view like any. Beside the standing a view may borrow which unsound
  spell it is of (`spell: &UnsoundSpell`, `amboss_core::UnsoundSpell`):
  a serial counted up each time the standing told leaves `Sound` – one
  spell runs through storage full, not saved and paused, in any order,
  until it is sound again; while sound it names the spell before. The
  view shows it (`spell.serial()`), the user's answer carries it back
  (`UnsoundSpell::from(serial)`), and a command keeps the answer with it:
  a "Solved" that did not solve it is "not solved yet" while the standing
  is unsound and of that spell – a later spell has another serial, so
  nothing clears the answer. A command asks to pause, resume or check the saving in
  its outcome (`EventOutcome::pause_app_state_saving()` /
  `resume_app_state_saving()` / `check_app_state_saving()`, on the plan's
  builder too – `amboss_core::SavingRequest`, data, no callback); the
  runtime carries it out after the step, as the `Runtime` calls below do –
  a check's try on the step's thread, after the step's change is recorded
  (the try writes it too) and before the step publishes: the views are
  stale in the same step.
- **Paused by the user** (`pause_app_state_saving()`), no write of the
  app state is tried until `resume_app_state_saving()` – no flush either,
  the other jobs go on, a restart forgets it. While the jobs are paused
  (`pause_jobs`) the state is not written either; a flush still writes.
- **`Runtime::check_app_state_saving()`** is for the user who says the
  storage's trouble is solved: a failing write is tried now, then a spent
  reserve tried to be made again – outside their paces, which count on
  from this try – and the answer (`AppStateSave`) says at once how the
  saving stands; a sound saving and a paused one are left as they are.
  The problem bar's "Solved" as a command asks the same in its outcome
  (`check_app_state_saving()`); paused, it tries nothing either.
- **Follow-ups once saved.** What a step named with
  `follow_up_events_once_saved` ([Effects and their kinds](#effects-and-their-kinds))
  waits for the write that holds the step's change: every step that
  changed a model counts a number up, a write notes the number at its
  start and snapshots the models after that, and once it landed
  everything up to that number is in the store. Never early – a step
  made while a write is on its way waits for the next one, which is due
  since its change is unsaved; landed on the reserve is landed. They
  wait while the write fails and while the saving is paused. Released,
  they run one after the other in the order named, each with all it
  leads to and in no job run (a command that takes `&JobRun` is refused
  there): by the job thread on a thread of their own, by `run_due_jobs`,
  and by `flush_jobs` after its write – not while the jobs are paused,
  except in a flush. A write made elsewhere (`flush_persistence_now`,
  `check_app_state_saving`) only makes them ready. With nothing unsaved
  and none ready before them they follow their step at once, as its
  in-sequence follow-ups. They are never persisted: a kill before the
  write loses the change and the events with it, and so does a model
  reloaded after a step's panic – everything that waited is dropped, also
  what a step from before the reload names later, and a write that
  landed while a changed model was poisoned releases nothing.
- **Flush, shutdown, drop.** `flush_persistence_now` writes everything
  pending at once and reports a failure to its caller – for
  backgrounding; `shutdown` does the same and leaves the runtime usable
  (an app may come back). Dropping the runtime stops the job thread
  without a write: a drop is a kill, and loses what a process kill loses.

The paces – the quiet time, the tries after a failure, the reserve's –
count on the runtime's own clock ([The clock](#the-clock)).

**Detail:** [`core/src/saving.rs`](core/src/saving.rs) (`SaveStanding`,
`FailedSave`, `SavingRequest`), [`runtime/src/saving.rs`](runtime/src/saving.rs)
(`AppStateSave`), the view of the standing in
[`runtime/tests/runtime.rs`](runtime/tests/runtime.rs) (`saving_views`);
[`runtime/src/once_saved.rs`](runtime/src/once_saved.rs) (the follow-ups
once saved: the rule, where they run); the store and its
reserve: `amboss_persistence` in [What is in this repository](#what-is-in-this-repository).

### Persistence shapes

*For* the app state's tables: the SQL schema and the save and load code
come from the model's types.

A model derives `amboss_generator::Model` – what makes the struct one;
one model a file, `DomainModel` in scope (the derive's handout names it;
the generated `api` module implements it for every model, a hand-written
`impl DomainModel` is refused) – and marks every field:
`#[persist]` to keep it, `#[ephemeral]` for what is never written –
`Default::default()` at every load and at a reload after a panic, for
what is probed again at every start. A field with neither mark, or with
both, does not build. The `#[persist]` fields must match one of four
shapes; a model that matches none does not build. A model whose fields
are all `#[ephemeral]` has no table and is `Default` at every load. The migrations are the app's
(`RuntimeConfig::new(migrate)`); the generated `declared_schema()` is the
schema the types ask for.

A model's fields may be private. The generated code – the dispatch, the
views, the save and the load – lies in the module of the
`generate_core_api` call (the `api`), the model in a module of its own:
the derive hands the fields out, `amboss_fields(key)` and
`amboss_fields_mut(key)`, callable for the `api` module's `FieldKey`
only. `DomainModel` has a sealed supertrait that holds for that key
alone, and the key's field is private – the models' modules cannot make
one, so no code but the generated reaches a private field. The model
itself stays `pub`. A type a model stores keeps its fields private when
it is a validated type – made only by its own functions, marked
`#[amboss_generator::validated]`: its fields are handed
out unkeyed, and it is built from them in their order (`amboss_build`)
– Rust knows no friend crate, a sub-crate's type is read by the app's
`api`. A struct without the mark is read and built by its fields,
which the `api` must then see. A type a bridge mirrors (a command's
argument, a query's answer) keeps its fields `pub`: the bridge may build
the original.

| Shape | The marked fields | Stored as |
|---|---|---|
| singleton | one field of an enum with a unit variant and a variant carrying a payload struct (`NotSet`, `Set(Payload)`) | one row; a payload field of a struct with two or more fields as prefixed columns, a `HashSet` or `HashMap` field as a child table |
| hashmap of enum | one `HashMap<K, V>`, `V` an enum whose variants carry payloads | a row per entry: a discriminator column and nullable columns per variant |
| hashmap of struct | one `HashMap<K, V>`, `V` a struct | a main table keyed by `K`, a child table per `HashSet` or `HashMap` field of `V` |
| composite | two fields: a newtype around a `HashMap<K, V>` of an enum, and a unit-only enum | a table per field |

```rust
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, amboss_generator::Model)]
pub struct TallyModel {
    #[persist]
    tallies: HashMap<u64, Tally>,
    /// Re-probed at every start, as a device's state: `prime` sets it, a
    /// reload from the database clears it.
    #[ephemeral]
    primed: bool,
}

/// Stored by the model, its field private too.
#[amboss_generator::validated]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tally {
    count: u32,
}
```

**Refused:**

```text
field `primed` of `TallyModel` has no marker: `#[persist]` to save it, `#[ephemeral]` to keep it in memory only (`Default` at every load)
`impl DomainModel for HandWrittenModel {}` in `src/domain/hand_written_model.rs`: the generated `api` module implements `DomainModel` for every model (a struct with `#[derive(amboss::Model)]`) – remove the hand-written impl
two domain models are named `ShelfModel`: in `src/domain/shelf_model.rs` and in `shelf/src/model.rs`
the generator reads a type by its name, and two types share one: `Label` is defined in `src/domain/label.rs` and `parts/src/label.rs`; rename one of them
domain model `UnpersistableModel` matches no SQL persistence shape (composite / singleton / hashmap-of-enum / hashmap-of-struct); every domain model must be persistable — adjust its shape or extend generate_sql_schema_macro
```

**Detail:** the shapes' module docs, which column types each takes:
[`generator/generate_sql_schema_macro/src/`](generator/generate_sql_schema_macro/src/lib.rs)
(`singleton_model.rs`, `hashmap_of_enum.rs`, `hashmap_of_struct.rs`,
`composite_model/`).

### Values kept in files

*For* many or large byte values – thumbnails – that should neither be
rewritten by every save of their model nor read before the app can
start, nor carried by a backup of the database.

A field of type `FileBytes` (`amboss_capabilities::persistence`,
`amboss_core::FileBytes`) – anywhere in a persisted field: a struct's
field, a variant's payload, a map's value, an `Option`, a `Vec` – is kept
in a file beside the store, its row naming the file. The type is the
mark; no attribute.

```rust
pub enum FileBytes {
    Loaded(Vec<u8>),   // the bytes are here
    Loading(FileKey),  // its file is not read yet: not missing, not shown
    Absent,            // none – never received, or its file was not there
}
// thumbnail.bytes() -> Option<&[u8]>, is_absent(), is_loading();
// FileBytes::from(Option<Vec<u8>>): None is Absent
```

- **Stored as** a nullable TEXT column: the key of its file – the
  SHA-256 of the bytes, 64 hex characters – or NULL when absent. An
  unchanged value is never written again, a value moved to another
  variant keeps its file, equal bytes share one.
- **The save** writes the file of every loaded value that has none yet –
  beside itself, synced, renamed –, then the rows in one transaction. A
  refused file fails the save as a refused transaction does
  ([Saving the app state](#saving-the-app-state)): no row ever names a
  file that is not there, and what waits for the save
  (`follow_up_events_once_saved`) waits for the file too. A file no saved
  row names any more is removed once the rows landed.
- **The load** reads no file: every value is `Loading` and the app runs
  at once. The runtime's job `app files` (`JobKey::app_files()`; the job
  thread, `run_due_jobs`) reads them after the start and lands them on
  the values that still wait – one changed meanwhile keeps its change –,
  publishing the models as a step's: their views are stale, their
  watchers fire. A file not there makes its values `Absent` and their
  model is saved again; the app asks for them again where it asks for an
  absent one. Then it removes every file no row names – what a kill
  between a file and its rows left. A save meanwhile names a waiting
  value by its key, its file kept. A model reloaded after a panic waits
  for its files again.
- **Where:** `SqlitePersistence` keeps them in `<database>-files/`; a
  half-written file is removed at the open, and `set_aside_state` moves
  the folder with the database.
- **Backups.** On iOS and macOS the folder is marked
  `isExcludedFromBackup` (`kCFURLIsExcludedFromBackupKey`) when it is
  made and at every open – Apple calls it guidance, not a guarantee.
  Android has no such mark: the app's backup rules leave `<database>-files/`
  out – rules that include the database by its name, or an `<exclude>`
  of the folder. A backup restored without the files makes the values
  `Absent`.
- **Refused:** `Option<FileBytes>` (None and absent would be one NULL),
  and a `FileBytes` inside a set's element or a map's key (hashed, not
  changed in place). `FileBytes` holds bytes only; a codec for other
  values is a later extension.

**Detail:** [`capabilities/persistence/src/files.rs`](capabilities/persistence/src/files.rs)
(the type), [`capabilities/persistence/src/folder.rs`](capabilities/persistence/src/folder.rs)
(the folder, the backup mark), [`runtime/src/files.rs`](runtime/src/files.rs)
(what the runtime knows of the files), [`runtime/tests/files.rs`](runtime/tests/files.rs).

### The clock

*For* tests that assert a pace to the millisecond without sleeping it
out.

There are two clocks. The **app's** is a capability, `ClockEffects`: a
command stamps its change with `now_ms()`, a job's check names its due
times on it, and the runtime reads it where the app says – the closure
`start_jobs` is given, the `now_ms` of `run_due_jobs`. The **runtime's
own** is what the app state's pace, the tries after a failed write, the
reserve's pace and the app state's rest count on: the system's
(`Instant::now`) unless `RuntimeConfig::with_clock` hands in another. The
floor against a spinning job counts on the clock its thing is due on: a
model's things on the app's, the app state on the runtime's own. A test
moves either and then calls `wake_jobs()` – the job thread waits in real
time. The runtime's clock must not go back.

```rust
// the runtime's clock in a test's hand: it stands until the test lets time run
let config = RuntimeConfig::new(migrate).with_clock(move || clock.now());

// 999 ms pass, and the job thread looks at the clock
runtime_clock.pass(Duration::from_millis(999));
runtime.wake_jobs();
```

**Detail:** [`runtime/src/executor.rs`](runtime/src/executor.rs)
(`RuntimeClock`, `RuntimeConfig`); `SystemClock` and `MockClock`:
`amboss_clock` in [What is in this repository](#what-is-in-this-repository).

### The mocks

*For* an app's tests: the real core on the real runtime, the outside
played by doubles.

Each capability crate has, with `impl`, a mock of its contract; the table
of [What is in this repository](#what-is-in-this-repository) names each
one's knobs. Four things recur. **A gate** holds a mock's calls where a
device would make them wait – `MockWire::receives()` (a `ReceiveHold`),
`MockNearby::sends()` (a `SendHold`), `MockDocumentFolder::reads()` and
`writes()` (a `FolderHold`), `MockMediaLibrary::calls()` (a
`GalleryHold`; its saves alone, the reads going on: `hold_saves`): the
test closes it, the app goes on, and the test waits for what it needs to
know – nothing goes by the clock, no test sleeps. A call waiting in a gate
holds its mock, so the test takes the gate's handle before it hands the
mock to the app.
**A failure on request** – `fail_next_write`, `fail_next_read`, … – is
passing or lasting, as the test says; one that stands until the test ends
it – `MockHotspot::fail_starts`, `MockWire::fail_sends`,
`MockNearby::fail_writes`, `MockMediaLibrary::fail_reads` – fails every
such call with the error the test names, and does nothing of it.
**The app state's store** fails the same way: `FailingPersistence` in the
place of the persistence capability makes the saves fail, the storage
full, or a write wait before its commit, and the test reads what landed
past the runtime.
**Platform events** reach the test,
not a registry: a mock keeps what its platform would have reported until
the test takes it (`MockHotspot::take_events`, `MockWire::take_events`),
or reports to the test's own listener
(`MockDocumentFolder::reporting_to`, `MockStore::reporting_to`); the test
hands them on as the app's `PlatformEvent`s (`report_platform_events`).

```rust
let (sender, receiver) = (MockWire::default(), MockWire::default());
let receives = receiver.receives();
receives.hold();
let within = Duration::from_secs(5);
std::thread::scope(|scope| {
    // the receive finds nothing and waits on the wire, as on a phone
    let received = scope
        .spawn(|| receiver.receive_file(WireKind::WifiAware, "b".into(), "a".into(), 20_000));
    assert!(receives.wait_for_calls(1, within), "the receive waits");
    // a ferry delivers the peer's file: the waiting receive takes it
    sender
        .send_file(WireKind::WifiAware, "a".into(), "b".into(), "f".into(), vec![7])
        .unwrap();
    let crossed = sender.wifi_aware.take_sent_file().expect("the file sent");
    receiver.wifi_aware.deliver_file(crossed);
    assert_eq!(received.join().expect("no panic").unwrap().data, vec![7]);
    assert_eq!(receives.waiting(), 0);
});
```

**Detail:** each mock's own docs, the gates' above all:
[`capabilities/wire/src/mock.rs`](capabilities/wire/src/mock.rs)
(`ReceiveHold`), [`capabilities/hotspot/src/mock_hotspot.rs`](capabilities/hotspot/src/mock_hotspot.rs),
[`capabilities/document_folder/src/mock.rs`](capabilities/document_folder/src/mock.rs).

## Localization

*For* an app's texts: one set of translations, whatever its shells are
written in.

The texts are the app's, in one crate of it: `locales/<tag>.core.ftl`
and `locales/<tag>.shell.ftl`, two Fluent files per language, English
(`en.core.ftl`, `en.shell.ftl`) the source. A text is
`id = English text` with arguments (`{ $name }`, a number
`{ NUMBER($day) }`), or ONE choice on a number
(`{ $count -> [one] … *[other] … }`) with such texts inside; no terms,
attributes or references. A language's text takes exactly the English
text's arguments and is a choice where English is one; two ids never
share an English text. Whatever leaves that subset is refused with its
file and id.

A text is one of two kinds, and its file says which. A *phrase* is a text
the core tells – a notice, a reason: a variant of `Phrase`, which may
cross to a shell inside a view (below). The phrases are the messages of
`<tag>.core.ftl`. A *shell text* is one a shell names itself – a tab's
title, a button – and that never crosses. The shell texts are the
messages of `<tag>.shell.ftl`:

```text
# en.core.ftl
saved = Saved { NUMBER($count) }
lost = Lost

# en.shell.ftl
tab-home = Home
photo-of = Photo { $position } of { $total }
```

Every app has `en.shell.ftl`; `en.core.ftl` is there where the core
tells something. A language is one of the app's with either of its two
files, each checked against the English file of the same kind: a text is
translated in the file its English text is in, and an id is in one of a
language's two files only. A plain `<tag>.ftl` is refused. A comment
says nothing of a text's kind.

Both kinds are checked alike and are in every platform's files; only a
phrase is in `Phrase`, its tables and the schema's union. An app has at
most 255 core texts, because a FlatBuffers union's type tag is one byte;
its shell texts are not limited.

`amboss_i18n_catalog` reads the files and writes what is built from
them, `amboss_i18n` is what the Rust it writes is made of:

```rust
// build.rs of the app's crate: `locales/` as `$OUT_DIR/phrases.rs`
fn main() -> std::process::ExitCode {
    amboss_i18n_catalog::build_phrases("locales")
}

// its lib.rs: `Phrase` (a variant per phrase, its arguments typed),
// `Language` (a language with a file), `text` and `for_each_phrase!`
amboss_i18n::include_phrases!();

// anywhere in Rust – a CLI, a test
let language = Language::negotiate(&["de-AT".to_string(), "fr".to_string()]);
let shown = text(language, &Phrase::TasksCount { count: 3 });
```

A text a language lacks shows in English and is a build warning;
`I18N_STRICT=1` (a store build) makes it an error, told by the file that
lacks it (`de.shell.ftl lacks tab-home`). The domain has no
language: what it tells is a typed value the app maps to a `Phrase`, and
a bridge hands the shells the `Phrase` – its mirror of the enum built
with `for_each_phrase!`, so the two cannot differ. A shell words it from
its platform's own files, which the app's `xtask` writes:

```rust
let catalog = read_locales(&root.join("i18n/locales"))?;
// Localizable.xcstrings, Phrase+Text.swift (UniFFI's `Phrase`)
write_apple(&catalog, "i18n/locales", &apple_dir)?;
// res/values*/strings.xml, res/xml/locales_config.xml, PhraseText.kt
write_android(&catalog, "i18n/locales", &android_dir, &AndroidPackages {
    bindings: "app.example.core",
    resources: "app.example",
})?;
// l10n/app_<tag>.arb, phrase_text.dart (the Dart typed layer's `CorePhrase`)
write_flutter_typed(&catalog, "i18n/locales", &flutter_lib_dir, &TypedFlutterImports {
    layer: "package:todo/src/amboss/app.dart",
    l10n: "package:todo/l10n/app_localizations.dart",
})?;
```

| Shell | The files | A text in the UI | A `Phrase` |
|---|---|---|---|
| Swift | a string catalog keyed by the English text as `String(localized:)` forms it | `Text("Cancel")`, `String(localized: "Delete task \(number)?")` | `phrase.text` |
| Kotlin | `R.string.<id with _>`, `R.plurals.<id>`; the per-app language list | `stringResource(R.string.cancel)` | `phrase.text(context)` |
| Flutter | an `.arb` file per language for `gen-l10n`: the key is the id in lowerCamelCase, a plural an ICU choice | `AppLocalizations.of(context)!.cancel` | `phrase.text(l)` |

Flutter's `l10n.yaml` names the written folder as `arb-dir`, `app_en.arb`
A shell text is named as any text in the UI is – the table's middle
column. A Swift or Kotlin shell on its typed layer (`write_apple_typed`,
`write_android_typed`) is also written `ShellPhrase`, where the catalog has
shell texts: a type of them shaped and worded as the layer's
`CorePhrase`, so a text that moves between the kinds changes the type's
name where the shell names it and nothing else.

| Shell on its typed layer | The file | A shell text | A phrase a view holds |
|---|---|---|---|
| Swift | `ShellPhrase.swift` beside `CorePhrase+Text.swift`: `enum ShellPhrase` | `ShellPhrase.photoOf(position: "2", total: "9").text` | `CorePhrase.saved(count: 3).text` |
| Kotlin | `ShellPhrase.kt` beside `PhraseText.kt`, in the layer's package: `sealed interface ShellPhrase` | `ShellPhrase_PhotoOf("2", "9").text(context)`, `ShellPhrase_TabHome.text(context)` | `CorePhrase_Saved(3L).text(context)` |
| Flutter, Rust | none | `AppLocalizations`; Rust words phrases only | `phrase.text(l)`, `phrase.text(language)` |

Flutter's `l10n.yaml` names the written folder as `arb-dir`, `app_en.arb`
as the template, and sets `use-escaping: true` (a literal brace is
quoted). `gen-l10n` wants a file for a bare language beside its regional
ones, so a catalog with `pt-BR` and `pt-PT` alone gets an `app_pt.arb`
with the first's texts; a text a language lacks is left out of its file
and shows as the template's.

**Refused:**

```text
locales/de.ftl: a translation file says whose texts it holds; rename it to `<tag>.shell.ftl` (the shell's texts) or `<tag>.core.ftl` (the core's)
there is no English file of the shell's texts (`en.shell.ftl`): English is the source of every text, and every app has shell texts
de.core.ftl, `task-on`: `$when` is not an argument of the English text
de.shell.ftl: `saved` is not in en.shell.ftl
`cancel` is in de.core.ftl and in de.shell.ftl – a text is the core's or a shell's
`cancel` and `abort` have the same English text – one id per text, in en.core.ftl and en.shell.ftl together
the catalog holds 256 texts as phrases; a phrase crosses to the shells as a FlatBuffers union of at most 255 – a text a shell names itself is no phrase in en.shell.ftl
en.shell.ftl, `quoted`: an apostrophe before a literal brace needs a character before it (Flutter's gen-l10n cannot read it otherwise)
```

**Detail:** [`i18n/catalog/src/parse.rs`](i18n/catalog/src/parse.rs) (the
subset), the writers beside it (`apple.rs`, `android.rs`, `flutter.rs`,
`files.rs`), [`i18n/src/language.rs`](i18n/src/language.rs) (which
language serves a preferred one), and the fixture app of
[`i18n/tests/`](i18n/tests/todo_app.rs).

### A worded type crosses as its phrase

*For* a value the domain tells – a notice, a reason – that a shell
shows in words: the core holds the value, never a sentence, and the
shells read its phrase, worded from their own files.

```rust
// app_core: the value, marked, and a view holding it
#[amboss::worded]
pub enum Notice { Saved { count: u32 }, Lost }

pub struct DeskView { pub told: Vec<Notice>, pub open: u32 }

#[amboss::view]
pub fn desk(desk: &DeskModel) -> DeskView { … }

// the bridge: the app's phrase of each worded type – a method per type,
// its name the type's in snake case –, written by the phrase's writer
#[derive(Debug)]
struct AppPhrasing;

impl runtime_api::Phrasing for AppPhrasing {
    fn notice(&self, notice: &Notice, fbb: &mut FlatBufferBuilder<'_>) -> UnionOffset {
        let phrase = i18n::phrase_of(notice).write_flat(fbb); // amboss_i18n::Phrases
        UnionOffset { tag: phrase.tag, value: phrase.value }
    }
}

let capabilities = AppCapabilitiesImpl::new(store, clock, AppPhrasing);

// the app's xtask: the phrases' part merged into the shells' schema
let part = read_locales(&root.join("i18n/locales"))?.schema_part()?;
write_kotlin(&core_dir, Some(part), &files)?;
```

Wherever a view holds the type – a field, in an `Option`, a vector, a
map, nested in a struct of the view's – the schema holds the union
`CorePhrase`, and the struct's other fields cross as they are. The union
has a member per phrase of the catalog and none of a shell text
([Localization](#localization)): its type tag is one byte, so an app has
at most 255 core texts. Every
typed layer reads the layer's `CorePhrase` (Kotlin `CorePhrase_Saved(count
= 3L)`, Rust `CorePhrase::Saved { count: 3 }`), which the files the
catalog writes word (`phrase.text(…)`). The words are the app's: the core
depends on no catalog, and `generate_core_api` adds the trait `Phrasing`
and the capabilities' last argument, `phrasing`, which every pull writes
its view with (`Runtime::pull_view`); an app that words nothing has
neither. A UniFFI shell, handed the core's own types, is handed the
value itself.

**Refused:**

```text
the parameters of `DeskModel::tell`: `notice` holds `Notice`, marked `#[amboss::worded]` – a worded type crosses in a view only, as its phrase; a shell never sends one
the result of `DeskModel::latest`: `value` holds `Notice`, marked `#[amboss::worded]` – a worded type crosses in a view only, as its phrase; only a pulled view is written with the app's phrasing
`Notice` is marked `#[amboss::worded]`: it crosses as its phrase, the union `CorePhrase` of the phrases' part – merge it in (`amboss_i18n_catalog`'s `Catalog::schema_part`)
```

The last is the codegen step's, for a shell's files written without the
phrases' part. A bridge that hands no phrasing does not compile
(`AppCapabilitiesImpl::new` takes it). A view holding a worded value is
no query's result: `QueryOutcome::to_flat` gives `None` for it, and a
shell pulls it.

**Detail:** [`generator/amboss_schema/src/reach.rs`](generator/amboss_schema/src/reach.rs)
(the mapping and the refusals), the writer in
[`generate_flat.rs`](generator/generate_core_api_macro/src/generating/generate_flat.rs),
the flat fixture's `ShelfNotice` and its catalog
([`generator/flat_fixture/locales`](generator/flat_fixture/locales/en.core.ftl))
read by flatc, the Rust layer and the Kotlin layer in
`generator/flat_tests/`.

### A refused argument is worded as its command's refusal

*For* a value the user typed that a `#[amboss::validated(by = …)]` type
refuses – a blank name, a row the shelf lacks: the type's own function
checks it once, as the core reads the shell's bytes, and the user reads
the same words a command's own refusal of it would give.

```rust
// app_core: the type and its function, the error a value of the app's
#[amboss::validated(by = try_new)]
pub struct NotebookTitle { value: String }
impl NotebookTitle {
    pub fn try_new(raw: &str) -> Result<Self, NotebookValidationError> { … }
}

// the app's wording (its i18n crate): a refused argument read back by the
// error's type, worded as the command's refusal of the same value
pub fn refusal(error: &ProcessingError) -> Option<Phrase> {
    match error {
        ProcessingError::RefusedArgument { refusal, .. } => {
            refusal.error::<NotebookValidationError>().and_then(validation)
        }
        ProcessingError::LibraryModelProcessingError(
            LibraryModelProcessingError::Validation { source },
        ) => validation(source),
        _ => None,
    }
}

// the bridge's receive_event: whichever refused it – the reader or the
// change –, one wording; any other error crosses as itself
match runtime.receive_event(event_bytes) {
    Ok(received) => /* its command called, the error worded alike */,
    Err(error) => match refusal(&error) {
        Some(phrase) => EmitRefusal::Refused(amboss_i18n::to_flat(&phrase)),
        None => EmitRefusal::Failed(error.to_flat()),
    },
}
```

The reader keeps the function's error as it returned it
(`amboss_core::flat::ArgumentRefusal`, in `FlatError::Refused` and the
generated `ProcessingError::RefusedArgument { field, reason, refusal }`);
`refusal.error::<E>()` reads it back by its type – `None` for any other.
`Runtime::receive_event` refuses an event it cannot read with the error
itself, so the bridge words it as a change's error. An error the app does
not word crosses as `RefusedArgument`'s `ErrorMessage`: the field, the
error's text, as before. Only the text crosses (`reason`): the shells'
`ProcessingError` holds no `refusal`. An open message's refused value is
the open's failure (`OpenFailed::shell_mistake`) with the same error, its
answer the error and its text – no phrase.

**Detail:** `ArgumentRefusal` in
[`core/src/flat.rs`](core/src/flat.rs), the flat fixture's `Pin` and
`Title` and its wording (`generator/flat_tests/tests/phrasing/mod.rs`),
read as their phrases by the Rust layer and the Dart layer
(`generator/flat_tests/`), `receive_event` in
[`runtime/tests/bytes.rs`](runtime/tests/bytes.rs).

## What is in this repository

| Crate | What it is |
|---|---|
| `amboss_runtime` (`runtime/`) | the runtime: one way to run any app whose API `#[generate_core_api]` generated – a shell command's change in its turn and its calls after it, the jobs, the facts and the platform events, the app state's saving, the recovery after a panic: [The mechanisms](#the-mechanisms) |
| `amboss_shell_ffi` (`runtime/shell_ffi/`) | the shells' byte transport: an app's `BytesRuntime` exported with `export_shell!` as one C ABI (`amboss_shell.h`) for Swift and for Dart through `dart:ffi` – every call answered through a callback, bytes handed without a copy and freed by their token – and, with feature `android`, as JNI entries for Kotlin; the Swift package (`swift/`) and the Kotlin library (`androidlib/`) over it, each with a `PulledView`: [its README](runtime/shell_ffi/README.md) |
| `amboss_core` (`core/`) | what a generated app implements so the runtime can run it — types and traits only |
| `amboss_capabilities` (`capabilities/`) | the capabilities behind one dependency: each capability a feature (none by default), its module the capability's contract — the effect trait and its types; feature `impl` adds the implementations of every capability turned on. `AppId` at the root, whatever the features |
| `amboss_clock` (`capabilities/clock/`) | `ClockEffects`; `SystemClock`, `MockClock` (a start time of the test's choosing, then real time – `new` – or standing until advanced – `standing`; `advance`) |
| `amboss_background_wake` (`capabilities/background_wake/`) | `BackgroundWakeEffects`: the app woken at a time it names while the device sleeps – a wake per name (`wake_at`, `cancel_wake`, writes), inexact: at its time or later, as the system batches its wakeups; it comes as a platform event (`BackgroundWakeEvent::Woke`), the device held awake until the app arms that name's next wake or cancels it, a minute at most; a wake reaches a running app only – a reboot or a force stop takes every wake; `BackgroundWakeCapability` (Android: an alarm `AlarmManager.setAndAllowWhileIdle` keeps, `ELAPSED_REALTIME_WAKEUP`, no permission asked – measured up to 4.6 min late on a phone unplugged and locked, and in Doze one wake in about nine minutes; the receiver and `WAKE_LOCK` come with the library's manifest; elsewhere – iOS, macOS – every call `NotSupported`, a failure that lasts), `MockBackgroundWake` (the system's turn the test's: `fire_due(now_ms)` answers the wakes due as their platform events, `armed`, `held`; `fail_next_call`, `fail_calls`, `clear_failures`; `unsupported()` plays iOS) |
| `amboss_random` (`capabilities/random/`) | `RandomEffects` (`fill_bytes`, `next_u64`, `seed` – 32 bytes for a pure function's own generator; all inline, so a command, a view or a shell function takes it as it is); `SystemRandom` (the operating system's generator at every draw, through `getrandom` – cryptographically secure whatever a caller draws for, no generator of Amboss's to seed, reseed or fork; a microsecond a draw or less; an OS that gives none panics, it never ends in weaker bytes – pure Rust), `SystemRng` (the same as a `rand_core` 0.6 generator, which `p256` draws a key with), `MockRandom` (`seeded(u64)`: ChaCha12, one stream per seed, pinned by a test; `scripted(values)`: the values in order and around) |
| `amboss_persistence` (`capabilities/persistence/`) | `PersistenceEffects`; `SqlitePersistence`, `InMemoryPersistence` and, for tests, `FailingPersistence` (with `impl`, it links libsqlite3). `SqlitePersistence::with_reserve(path, ReserveSize)` keeps a reserve of space beside the database (`<path>-reserve`, made at the open; `Reserve`: `None`, `Kept`, `Spent`), which the runtime gives up when the storage is full and makes again once there is room. `FileBytes`, `FileKey`: the [values kept in files](#values-kept-in-files), in `<path>-files/`, kept out of the backups on Apple platforms. `FailingPersistence` is SQLite in memory shared with the test (cloned handles are one store): every write failing as a `FailureKind` (`fail_writes`), a full storage with or without a reserve (`with_reserve`, `fill`, `fill_beyond_the_reserve`), the writes landing again (`let_writes_land`), a write held before its commit (`hold_writes`, `release_writes`, `wait_for_write`, `waiting_writes`), the files landing while the rows fail (`fail_rows`, a kill between the two), the files lost (`lose_files`), what landed read past the app (`read`) and the counts `transactions`, `give_ups`, `restores`, `file_writes` |
| `amboss_download_staging` (`capabilities/download_staging/`) | `DownloadStagingEffects`: blocks written at their offsets into a file per download, the file read whole with its SHA-256 made where the bytes are read (`read_staged` → `StagedBytes { bytes, sha256 }`, `StagedBytes::of` the one place the digest is made) – also as it would be with blocks that were not written laid over it, nothing written (`read_staged_with(key, Vec<UnwrittenBlock>)`: no file under the key is the blocks alone, a gap zeros); a failure told as passing or lasting (`DownloadStagingError::kind()`, `is_lasting()`: a full disk – `NoSpace` – and a folder the app may not write – `NoPermission` – last); `FileDownloadStaging` (by `io::ErrorKind`), `MockDownloadStaging`; both fail on a test's request – a block's write or a staged read of one key, either read, passing or lasting (`fail_next_block`, `fail_blocks` until `clear_failures`, `fail_blocks_after` – the first blocks of a key land, the later ones fail, so a file is half staged –, `fail_next_read`); the read, the error and its kind serialize, so an app's settle command carries them |
| `amboss_private_files` (`capabilities/private_files/`) | `PrivateFilesEffects`: the app's own files by key – local, never synced, outside the database, surviving a restart –, a file replaced whole at once (written beside it, synced, renamed over it: a kill leaves the old or the new), read, removed, listed; a failure told as passing or lasting (`PrivateFilesError::kind()`, `is_lasting()`: `NoSpace`, `NoPermission` last); `FolderPrivateFiles` (by `io::ErrorKind`), `MockPrivateFiles`; both fail on a test's request – a replace or a read of one key, passing or lasting (`fail_next_replace`, `fail_replaces` until `clear_failures`, `fail_next_read`) |
| `amboss_device_info` (`capabilities/device_info/`) | `DeviceInfoEffects` and `AppId`; `DefaultDeviceInfo` |
| `amboss_secure_hardware` (`capabilities/secure_hardware/`) | `SecureHardware`, `PublicKey`, `KeyPassword`; keys made, replaced, used and deleted by their tag, the app's throwaway keys many at once by an `EphemeralKeyPrefix`, usable from the first unlock since the phone started, locked or not – before it `SecureHardwareError::Locked`, never a key missing; the key peers agree with a tag's key by, `get_agreement_public_key` – its own public key, but below Android 12, where the Keystore signs and has no ECDH, a software key of the tag's own beside it (*A key that agrees apart*, below); `DefaultSecureHardware` (Secure Enclave, Android Keystore: the platform draws the keys), `SoftwareSecureHardware` (its keys drawn from the random capability – the system's generator, or one a test hands in, `drawing_from(MockRandom::seeded(…))`: the same keys at every run, so what depends on two keys' order runs one order; a test locks it, `set_locked`, and makes its keys as Android below 12 does, `set_separate_agreement`) |
| `amboss_secret_store` (`capabilities/secret_store/`) | `SecretStore`; `DefaultSecretStore` with the presence check and the screen lock, `InMemorySecretStore`; secrets kept on this phone alone (`device_secret_put`, `_get`, `_delete`): a file each, in no backup and moved to no other phone, replaced in one step (written aside, synced and renamed): a kill leaves the old one or the new – in memory a test kills the app there (`kill_in_next_put`, `start_again`); `SecretStoreError::Locked` before the first unlock (in memory `set_locked`) |
| `amboss_crypto` (`capabilities/crypto/`) | `CryptoEffects` and its key types; with feature `fingerprint` (no `impl`), the pure `fingerprint` module: a key's five words (v2, Argon2id at the app's `FingerprintCost`, `fingerprint_digest_v2`, `words_of`), the type-ahead, the tap pool from a seed (`pool_for`) or the random capability (`pool`) – the pool's draw needs no secret (the words are public) but must be fresh; `CryptoCapability`, `DefaultCrypto`, `MockCrypto` (set to `set_cheap_fingerprints`, it computes the fingerprint v2 at no more than 64 KiB and one pass whatever cost is asked – a debug test's words at no cost), the owner's presence (`confirm_user_presence`) – every ephemeral key and nonce drawn from the random capability |
| `amboss_media_library` (`capabilities/media_library/`) | `MediaLibraryEffects`, `MediaLibraryPrompts` (what the gallery asks the user, rendered by the app's UI shell); a listing that also names which of the app's photos left the gallery (`list_media_changes_since` → `MediaChanges { assets, gone }`: each named id looked up, deleted outside the app, in the OS trash or no longer shared); a failure told as passing or lasting (`MediaLibraryError::kind()`, `is_lasting()`: a full storage – `NoSpace`, from PhotoKit's, Cocoa's and POSIX's codes and MediaStore's errno – and a denied access last); a save told as what it left (`SavedMedia`: the asset, or saved and not read back – `Unread`, with the id where the system gave one –, so an `Err` always means that nothing was saved and only then is the save made again); `MediaLibraryCapability` (Photos, MediaStore), `MockMediaLibrary` (its calls held in a gate – the listings, the reads, the saves, `delete_media`, `restore_from_trash`: `calls()` → `GalleryHold`, or the saves alone while the reads go on: `hold_saves`, `release_saves`; the OS dialog declined: `decline_next_delete`, `decline_next_restore`; a save made to fail: `fail_next_save`, `fail_saves`; a save that lands and is not read back: `leave_next_save_unread(UnreadSave)`; every read of an item's bytes made to fail: `fail_reads`; all of them ended by `clear_failures`; the access not asked for yet, refused or given by the user: `permission_not_determined`, `permission_denied`, `permission_authorized`; `delete_outside_app`; an OS trash restore with `with_in_app_trash_restore`), `MockMediaLibraryPrompts` |
| `amboss_document_folder` (`capabilities/document_folder/`) | `DocumentFolderEffects`: a folder of files read and written whole, coordinated and watched (`DocumentFolderEvent`), iCloud's placeholders and conflict versions, a failure told as the folder's answer, passing or lasting (`DocumentFolderError::kind()`: storage full, no permission, read-only, the folder gone – what no retry helps); `DocumentFolderCapability` (the iCloud container or the local Documents through `NSFileCoordinator` / `NSFilePresenter` / `NSFileVersion`; a picked Storage Access Framework folder – watched as far as its provider notifies – or a path, watched through `FileObserver`, on Android), `StdDocumentFolder` (a path, `std::fs`), `MockDocumentFolder` (its calls held in a gate, a change made to fail: `fail_next_write`, `fail_writes`, `fail_next_move`, `fail_next_removal`) |
| `amboss_store` (`capabilities/store/`) | `StoreEffects`: the app's in-app purchases — what the user owns (verified), a product's offer and price, buying, restoring; `StoreEvent` (what the user owns changed outside a call); `StoreCapability` (StoreKit 2 on iOS and Mac Catalyst, the purchase confirmed in the scene the user sees, `Transaction.updates` watched; Google Play Billing on Android, each purchase checked against the app's licence key – the manifest meta-data `<application id>.store.PLAY_LICENCE_KEY` – and acknowledged; unavailable on macOS), `MockStore` |
| `amboss_text_measure` (`capabilities/text_measure/`) | `TextMeasureEffects`: where a styled text's lines break at a width (fonts by run, hidden marks, paragraph indents); `TextMeasureCapability` (TextKit, `StaticLayout` with the app's fonts registered in Kotlin), `MockTextMeasure` (a fixed advance) |
| `amboss_text_recognition` (`capabilities/text_recognition/`) | `TextRecognitionEffects`: handwriting read as text from its strokes; `TextRecognitionCapability` (Vision over the strokes drawn dark on white, ML Kit Digital Ink with `HandwritingModel` in Kotlin), `MockTextRecognition` |
| `amboss_pdf` (`capabilities/pdf/`) | `PdfEffects::render`: a `PdfDocument` of sized pages holding positioned text runs (`TextRun`), polylines (`Polyline`) and filled areas (`Fill`), with its bookmarks, written to PDF bytes with its TrueType fonts embedded; `Typeface` – the font's glyphs and advances, so a layout measures with the very font the writer embeds; `PdfRenderer` (pure Rust, the fonts subsetted), `MockPdf` (records the documents, answers fixed bytes; `fail`, `failing()` make every render fail) |
| `amboss_hotspot` (`capabilities/hotspot/`) | `HotspotEffects`, `HotspotJoinPhase`, `HotspotEvent`; `HotspotCapability` (a local-only hotspot and joining one), `MockHotspot` (on request a stop that does not take: the next start hands the standing hotspot back, `ignore_stops`; a hotspot that does not come up: `fail_starts`, `let_starts_work`) |
| `amboss_wifi_aware` (`capabilities/wifi_aware/`) | `WifiAwareEffects`, `WifiAwareConfig`; `WifiAwareCapability`, `MockWifiAware` |
| `amboss_apple_peer_wifi` (`capabilities/apple_peer_wifi/`) | `ApplePeerWifiEffects`, `ApplePeerWifiConfig`; `ApplePeerWifiCapability` (AWDL between Apple devices), `MockApplePeerWifi` |
| `amboss_wire` (`capabilities/wire/`) | One contract over the three Wi-Fi transports: `WireEffects` (open, attach, send, receive, close by `WireKind`), `WirePhase` / `WirePhaseChange` / `WireEvent` (the lifecycle every wire shares), `pick_wire` (the ladder both sides climb to the same rung); `WireCapability` / `DeviceWire`, `MockWire` over the transports' mocks (on request every send failing, on whichever wire: `fail_sends`, `let_sends_work`; a receive that waits on the wire until a ferry delivers, its time runs out or the wire is closed: `receives()`, a `ReceiveHold` – nothing in it goes by the clock: a file that is there wins over a time-out, and a test waits for what it needs to know – `wait_for_calls` (so many receives came to wait), `wait_until_settled` (every waiting receive looked at the latest delivery: `taken()` unchanged, it was for none of them), `calling()` / `wait_until_at_rest` (every call into the app returned or waits in a receive); `waiting_for()` names each waiting receive's peer; `deliveries()` / `taken()` / `untaken()` count, the same on every transport, the files that arrived for this phone, those its receives took and those lying there – its own sends are none, on the hotspot's star neither) |
| `amboss_ble` (`capabilities/ble/`) | Bluetooth's generic layer: the GATT primitives (`GattPlatform`, `GattEvents`, `GattServerSpec`, `GattLimits`) — the server and the client on both platforms — advertising 16-bit UUIDs, the scans, the Bluetooth-state watch (`BleEvent`); `AndroidGatt`, `AppleGatt`, `MockGatt`. A protocol builds on it |
| `amboss_nearby` (`capabilities/nearby/`) | The nearby channel: a configured GATT service (`NearbyConfig`: the UUIDs, the rank and owe-tag bands, the channel version) two phones exchange small frames over — `NearbyEffects` (advertise a rank and owe tags, scan and read identities, the sighting scan, send frames into a peer's inbox, collect its outbox, keep and release links), `NearbyEvent`: a frame comes as a `NearbyFrame` with the address its reply goes to (`reply_to`: written to our inbox, the writer's connector id – `c:` and the hex of the identity it named in its caller write on that link, which a send makes before its first write –; collected or pushed, the address of the peer we connected to; `None` when the writer named nobody) – no handle of the link, and a reply to a connector whose link dropped waits in our outbox for its next one; `DeviceNearby` on `amboss_ble`, `MockNearby` (the ferry: `take_sent` – each `SentFrame` with the address it was sent to –, `requeue_sent`, `deliver` a `NearbyFrame` with the reply address a device would report – the sender's `connector_id()` for a write to the receiver's inbox –, `take_arrived`; its `sends()`, a `SendHold`: `hold`, `waiting`, `wait_for_call`, `release` – a send held in flight while the app goes on; every start failing: `fail_starts`, `let_starts_work`; every write to a peer failing: `fail_writes`, `let_writes_work`) |
| `amboss_platform_events` (`capabilities/platform_events/`) | `Registry<T>`: what a platform observed, handed to the app's sink the moment it lands, or kept and replayed at install |
| `amboss_ffi_apple`, `amboss_ffi_apple_build`, `amboss_ffi_android` (`capabilities/ffi/`) | the FFI bases: the Rust side of a Swift call and the Swift every module shares; the Swift build for the capabilities' build scripts; the process's JVM, the JNI helpers and Kotlin's `AmbossJni` / `AmbossFailure` |
| `amboss_i18n` (`i18n/`) | localization at run time: `Language` (the languages an app has a file for; `negotiate` from a platform's preferred ones, `from_tag`), `text` (a phrase worded in Rust, the number's plural form by CLDR), `Phrases` (what the generated `Phrase` implements), `include_phrases!`: [Localization](#localization) |
| `amboss_i18n_catalog` (`i18n/catalog/`) | localization at build time: `Catalog` (the Fluent files read and checked against English, each text a phrase or a shell text), `build_phrases` (an app's `build.rs`), `read_locales`, `write_apple`, `write_android`, `write_flutter_typed` (an app's `xtask`) and the emitters they call |
| `amboss_generator` | the macros: `#[generate_core_api]`, `#[derive(Model)]`, `#[validated]`, `#[view]`, `#[capability]`, `#[effect(inline | read | write | action)]`, `#[internal]`, `#[platform_event]`, `#[ordered]`, `#[job_check]`, `#[job_run]`, `#[two_phase]` with `commit!`, and with feature `uniffi` `#[generate_uniffi_api]` |
| `generate_core_api_macro` | the CQRS API, state, effects and view generation |
| `generate_sql_schema_macro` | SQL schema and row code from the model types |
| `generate_uniffi_api_macro` | the UniFFI bridge: the shell's `Event`, the exported view and query functions, `ViewSeed`, `ViewKind`, `dirty_views` |
| `parse_rust_file_macro` | reading and parsing the source files the macros are pointed at |

The generator's reference — signatures, rules, every macro argument — is
in [`generator/readme.md`](generator/readme.md).

## Using it

```toml
[dependencies]
amboss = { package = "amboss_generator", git = "https://github.com/dr-mukherjees-smithery/amboss", rev = "…" }
# a UniFFI shell adds: features = ["uniffi"]
amboss_core = { git = "https://github.com/dr-mukherjees-smithery/amboss", rev = "…" }
# the capabilities the app uses — in its domain crate the contracts only:
amboss_capabilities = { git = "https://github.com/dr-mukherjees-smithery/amboss", rev = "…", features = ["persistence", "device_info"] }
# in the crate that runs the app:
amboss_runtime = { git = "https://github.com/dr-mukherjees-smithery/amboss", rev = "…" }
```

The generator is named `amboss`: an app writes `#[derive(amboss::Model)]`,
`#[amboss::view]`, `#[amboss::internal]`; the examples here quote Amboss's
fixtures, which live in the generator's own crate and name it
`amboss_generator`.

The shells — where the capabilities are wired — name the same dependency
with `impl` added: `features = ["persistence", "device_info", "impl"]`.
`impl` is one switch for every capability that is on; which platform an
implementation is built for follows the target, as always. Its features:
`apple_peer_wifi`, `background_wake`, `platform_events`, `ble`, `clock`, `crypto` (turns on
`secret_store` and `secure_hardware`, whose types it speaks),
`device_info`, `document_folder`, `download_staging`, `fingerprint`
(crypto's pure fingerprint module; turns on `crypto` and `random`),
`hotspot`, `media_library`, `nearby` (turns on `ble`, whose types it
speaks), `pdf`, `persistence`, `private_files`, `random`, `secret_store`,
`secure_hardware`, `store`, `text_measure`, `text_recognition`,
`wifi_aware`, `wire` (turns on the three transports, whose types it
speaks). The device info's
implementation comes with `impl` whatever the features (its crate also
holds `AppId`, which is always there; cargo cannot list it twice).

The crate that carries `#[generate_core_api]` also depends on what the
generated code names: `serde`, `log`, `thiserror`, `parking_lot`,
`bincode`, `rusqlite`, `amboss_core`, `amboss_capabilities` (the features
of the contracts it names), and `uuid` when a model has a `Uuid` field.

The app's root `Cargo.toml` names the id the app is published under —
Apple's bundle identifier and Android's application id, which both stores
lock at the first release. The generator reads it (and stops with what to
add when it is missing) and generates `APP_ID`; Amboss derives the names of
the app's stored data and its key-derivation labels from it:

```toml
[workspace.metadata.amboss]
app_id = "app.example"
```

Working on Amboss and an app together — point the app at a checkout,
without committing it. Patch every Amboss package, not only the ones the
app names: cargo finds each package of the repository by name, and a
partial patch would put a second copy of a capability crate (or of
`amboss_ffi_apple`, a `links` package) into the build:

```toml
# <app>/.cargo/config.toml
[patch."https://github.com/dr-mukherjees-smithery/amboss"]
amboss_generator = { path = "../amboss/generator" }
amboss_core = { path = "../amboss/core" }
amboss_runtime = { path = "../amboss/runtime" }
amboss_capabilities = { path = "../amboss/capabilities" }
amboss_apple_peer_wifi = { path = "../amboss/capabilities/apple_peer_wifi" }
amboss_platform_events = { path = "../amboss/capabilities/platform_events" }
amboss_ble = { path = "../amboss/capabilities/ble" }
amboss_clock = { path = "../amboss/capabilities/clock" }
amboss_crypto = { path = "../amboss/capabilities/crypto" }
amboss_device_info = { path = "../amboss/capabilities/device_info" }
amboss_document_folder = { path = "../amboss/capabilities/document_folder" }
amboss_download_staging = { path = "../amboss/capabilities/download_staging" }
amboss_hotspot = { path = "../amboss/capabilities/hotspot" }
amboss_media_library = { path = "../amboss/capabilities/media_library" }
amboss_nearby = { path = "../amboss/capabilities/nearby" }
amboss_pdf = { path = "../amboss/capabilities/pdf" }
amboss_persistence = { path = "../amboss/capabilities/persistence" }
amboss_private_files = { path = "../amboss/capabilities/private_files" }
amboss_secret_store = { path = "../amboss/capabilities/secret_store" }
amboss_secure_hardware = { path = "../amboss/capabilities/secure_hardware" }
amboss_store = { path = "../amboss/capabilities/store" }
amboss_text_measure = { path = "../amboss/capabilities/text_measure" }
amboss_text_recognition = { path = "../amboss/capabilities/text_recognition" }
amboss_wifi_aware = { path = "../amboss/capabilities/wifi_aware" }
amboss_wire = { path = "../amboss/capabilities/wire" }
amboss_ffi_android = { path = "../amboss/capabilities/ffi/android" }
amboss_ffi_apple = { path = "../amboss/capabilities/ffi/apple" }
amboss_ffi_apple_build = { path = "../amboss/capabilities/ffi/apple_build" }
```

## Native code in an app

Each capability crate carries its own native code: `swift/` and, where
Android has it, `androidlib/` (Kotlin package
`ch.smithery.amboss.<capability>`, e.g. `…amboss.secretstore`). Only its
implementation needs it: without `impl` a crate compiles no Swift, and
Gradle includes no Kotlin of it.

**Swift** needs nothing from the app: each capability crate's build script
compiles its Swift, with `impl` on, whenever cargo builds for an Apple
target its frameworks exist on (the media library, the hotspot, Wi-Fi Aware,
AWDL and the store for iOS only), from wherever cargo checked Amboss out — one static library and
Swift module per crate (`libamboss_secret_store_swift.a`,
`AmbossSecretStore`), C symbols `amboss_<capability>_*`, so they link next
to each other and to the app's own Swift library. The minimum OS comes
from `IPHONEOS_DEPLOYMENT_TARGET` / `MACOSX_DEPLOYMENT_TARGET`, as for the
app's own Swift. A `staticlib` that an Xcode project links carries them.

**One convention for every native call**, without a C header: a Swift
entry `amboss_<cap>_<fn>(args…, out, out_len, err) -> i32` answers `0`
(the bytes in `out`), `1` (failed, a message in `err`), `2` (absent) or
`16 + n` (the capability's typed failure `n`, a message in `err`);
`amboss_ffi_apple::call` decodes it and frees both buffers, the shared
`Results.swift` (`ambossAnswer`, `ambossFail`, `ambossFailWith`,
`ambossNothing`) writes it. An app's own Swift may use it too: its build
script depends on `amboss_ffi_apple` and compiles
`$DEP_AMBOSS_FFI_APPLE_SWIFT_DIR/Results.swift` into its module. A Kotlin
entry returns its value (`null` = absent) and fails only by throwing; a
typed failure throws `ch.smithery.amboss.AmbossFailure(code, message)`,
which `amboss_ffi_android::jni` hands to Rust as
`JniError::Failure { code, msg }`.

**Kotlin** is built by the app's Gradle, which includes the `androidlib/`
of every Amboss crate its Android build compiles with `impl` (and the JNI
base, `amboss_ffi_android`), where cargo has it — the pinned checkout, or
a `[patch]`ed path. It asks `cargo tree`, which resolves the features as
the build does (`cargo metadata` also reports a capability as built with
`impl` when only a weak `capability?/impl` names it), and takes the
checkouts from `cargo metadata`; `cargo` must be on `PATH` when Gradle
runs. Each library builds into the app's Gradle build directory, under
`amboss/<crate>`, not next to its sources in the cargo checkout:

```kotlin
// settings.gradle.kts (the Flutter app's android/ folder; Cargo.toml two levels up)
val ambossAndroidLibs: Map<String, File> = run {
    fun cargo(vararg args: String): String = providers.exec {
        workingDir = rootDir.resolve("../..")
        commandLine("cargo", *args)
    }.standardOutput.asText.get()
    @Suppress("UNCHECKED_CAST")
    val packages = (groovy.json.JsonSlurper().parseText(
        cargo("metadata", "--format-version", "1")
    ) as Map<String, Any>)["packages"] as List<Map<String, Any>>
    val dirs = packages.associate { it["name"] as String to File(it["manifest_path"] as String).parentFile }
    @Suppress("UNCHECKED_CAST")
    val hasImpl = packages.associate {
        it["name"] as String to (it["features"] as Map<String, Any>).containsKey("impl")
    }
    // One line per package of the Android build: `name version (source)|feature,feature`.
    cargo("tree", "-e", "normal", "--target", "aarch64-linux-android", "--prefix", "none", "-f", "{p}|{f}")
        .lines()
        .map { it.removeSuffix(" (*)") }
        .mapNotNull { line -> line.split("|").takeIf { it.size == 2 } }
        .map { (pkg, features) -> pkg.substringBefore(" ") to features.split(",") }
        .filter { (name, features) ->
            name.startsWith("amboss_") && ("impl" in features || hasImpl[name] == false)
        }
        .mapNotNull { (name, _) ->
            dirs[name]?.resolve("androidlib")?.takeIf { it.isDirectory }?.let { name to it }
        }
        .toMap()
}
ambossAndroidLibs.forEach { (name, dir) ->
    include(":$name")
    project(":$name").projectDir = dir
}
gradle.beforeProject {
    if (name in ambossAndroidLibs) {
        layout.buildDirectory.set(rootProject.layout.buildDirectory.dir("amboss/$name"))
    }
}
gradle.extra["ambossAndroidLibs"] = ambossAndroidLibs.keys.toList()
```

```kotlin
// app/build.gradle.kts
dependencies {
    @Suppress("UNCHECKED_CAST")
    (gradle.extra["ambossAndroidLibs"] as List<String>).forEach { implementation(project(":$it")) }
}
```

An app's own Android library that calls Amboss's Kotlin (`AmbossJni`, the
Bluetooth layer's `GattSession`) adds `implementation(project(":amboss_ffi_android"))`
or `(":amboss_ble")`. Every `androidlib` ships consumer ProGuard rules that
keep `ch.smithery.amboss.**`: Rust finds its classes by name. What a
library declares in its manifest – a permission, a component (the
background wake's receiver) – Gradle merges into the app's: the app
declares none of it again.

```kotlin
// Whatever makes the process first – MainActivity.onCreate, or a broadcast
// receiver's onReceive in a process with no screen –, once, before the
// app's own native initialisation
AmbossJni.init(context)  // an activity, or the application's context
System.loadLibrary("<the app's Rust library>")
AmbossJni.nativeInit()   // Amboss keeps the JVM; the app's crates use amboss_ffi_android::jni
```

`AmbossJni.nativeInit` is implemented by `amboss_capabilities` (with
`impl`): it stores the JVM and looks up the classes of every capability
that is on. `AmbossJni.init` takes any of the app's contexts and keeps the
application's, so a process a wake made – no activity in it – opens the
app's runtime and runs its capabilities. It also follows the app's
activities (`AmbossJni.attach` as one is created or resumed,
`AmbossJni.detach` as it is destroyed), so a prompt (the secret store's
presence check, the media library's permission dialog, a purchase) shows
on the screen the user sees, after a rotation too. While no activity is
attached, what needs a screen is refused or answered as not possible –
it waits for no screen; an activity the user opens later attaches by
itself, and the next prompt shows on it. An app calls `attach` itself only
for an activity that existed before `init` ran with another context.

**Stored data** carries the app id (`[workspace.metadata.amboss]`), one
pattern for all: `<app id>.<capability>[.<item>]`, built in Rust
(`<capability>::stored_names`) and handed to Swift and Kotlin. The secret
store's secrets, kept on this phone alone, under
`<app id>.secret_store/device` – Android's no-backup files, iOS's
Application Support, excluded from the backup –; a secret being replaced is
written to `<app id>.secret_store/aside` beside it first: nothing reads it,
what a kill left there goes at the next put or deletion; the software keys of
phones below Android 12 – the keys that agree, and the pairs an older
Amboss made wholly in software – in `<app id>.secure_hardware.software_keys`,
wrapped by the Keystore key `<app id>.secure_hardware.software_key_wrap`; a
device's key under its tag, in the Keystore or the Enclave, or under
`<tag>.secure_hardware.second`, its second name (below); on
iOS, for the moment a call takes,
`<app id>.secure_hardware.access_group_probe` (the item the app's own access
group is asked of); the media library's sync state under `<app id>.media_library` (Android
preferences) and `<app id>.media_library.{change_token,last_cutoff_ms,last_full_fetch_ms}`
(iOS defaults).

The crypto's derivation labels are `<app id>:<purpose>:v1`
(`app.example:ecdh-aes256gcm:v1:`, `app.example:fs-init:v1:`, …; the
fingerprint v2's salt `app.example:fp:v2`), so two apps never derive the
same key or fingerprint from the same secret; a changed app id after a
release changes every derived key and every fingerprint. The presence check
(`confirm_user_presence`) fails closed when it cannot ask, and on a phone
without a screen lock (`is_device_secure` tells an app before it gets
there).

**A key replaced.** `SecureHardware::generate_key_pair` on a tag that has a
key makes the new one first and deletes the old one after that. Neither the
Enclave nor the Keystore renames a key, so a tag's key has two names, the tag
and `<tag>.secure_hardware.second`: the new one is made under the free one;
where both hold one, the tag's own counts. Killed in between or refused, the
tag names the old key or the new one, whole – an error tells neither, so ask;
an answer means the new one, with none beside it. A tag that ends as a second
name does is refused (`check_tag`). The software keys of phones below
Android 12, a new one and a deletion, are on the disk before the call
answers. A key that cannot be read is an error, never a key that is not
there: nothing is made in its place.

**A key that agrees apart.** Below Android 12 the Keystore signs but has
no ECDH (`PURPOSE_AGREE_KEY` is API 31's). A key made there is two under its
tag: a Keystore key that signs (TEE, or StrongBox) and a software key that
agrees – `get_shared_secret` uses it, `get_agreement_public_key` answers its
public key, which a peer needs for its side of the secret; `get_public_key`
answers the one that signs. The software key is made first and deleted last:
cut short in between, the tag holds it alone, a pair wholly in software that
signs and agrees – as an older Amboss made every key there, kept as it is –
or none. Everywhere else the agreement key is the key itself.
`is_secure_hardware_available` says whether keys made now sign in hardware;
below Android 12 they do. An app that hands its agreement key to peers
signs it with the key that signs, or anybody could hand another.

**After the first unlock.** A key works from the first unlock since the
phone started, locked or not, and asks for no user presence: the Enclave's
are made `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` (one made before
keeps the `WhenUnlocked` it was made with – an app makes it anew), the
Keystore's ask for no user authentication and no unlocked device. Before
that unlock the key store cannot be read: every call answers
`SecureHardwareError::Locked` (`CryptoEffectsError::Locked`), makes nothing
and deletes nothing – `get_or_create_public_key` makes a key only for a key
missing. Swift tells `errSecInteractionNotAllowed` as the typed failure 0;
Kotlin makes no key call while the user is not unlocked
(`UserManager.isUserUnlocked`). `sign` (inline) signs any bytes with the key
under a tag – ECDSA P-256 / SHA-256, DER –, in the background too.

**Kept on this phone alone.** `device_secret_put`, `_get`, `_delete` keep a
secret in a file of its own (a name of letters, digits, `.`, `_`, `-`, not
begun with a dot), in no backup and moved to no other phone: a phone
restored from a backup, or a new one, does not have it. Android:
`noBackupFilesDir`; iOS: Application Support, `isExcludedFromBackup` set on
the folders and the file at each save, the file
`completeUntilFirstUserAuthentication`. Written whole aside, synced
(`F_FULLFSYNC` on iOS), renamed over the old one, the folder synced: a kill
leaves the old one or the new. Read before the first unlock:
`SecretStoreError::Locked`, never `None`.

**Fingerprint v2.** `fingerprint_digest_v2(app_id, key, cost)`:
Argon2id (v1.3) of the key, SEC1 compressed (33 bytes), salted with
`<app id>:fp:v2`, cut to ten bytes – five big-endian u16, the indices of the
words (`words_of`). The cost is the app's (`FingerprintCost`:
memory in KiB, passes, lanes, checked as Argon2 takes them); both phones
must use the same. `FingerprintCost::UNMEASURED` – 64 MiB, three passes,
one lane – takes 0.08 s on an Apple M3 Max (a release build; 1.2 s in a
debug one). `CryptoEffects::fingerprint_v2` is a read: off the models'
locks.

**Throwaway keys.** A key made for one run of the app is deleted by the
next run that knows its name; the rest – killed before the name was kept, an
older build's, a reinstall's – go by what their names begin with:

```rust
const ON_AIR: EphemeralKeyPrefix = match EphemeralKeyPrefix::try_new("app.ephemeral.") {
    Ok(prefix) => prefix,
    Err(_) => panic!("no prefix of throwaway keys"),
};

let tag = format!("{ON_AIR}{:016x}", random.next_u64());
let key = crypto.get_or_create_public_key(tag.clone(), None)?;
// All of them but the one just made; 32 a call, `left` says how many wait.
let DeletedKeys { deleted, left } = crypto.delete_ephemeral_keys(ON_AIR, vec![tag])?;
```

The prefix is `<name>.ephemeral.`, checked while the app compiles: no empty
text, no app's name alone and nothing computed is one, so a device's key is
out of its reach as long as it is not named so. Key pairs alone are deleted,
this app's alone: on iOS those of the access group its keys are made in
(apps that share a keychain group, and it comes first in their entitlements,
keep theirs apart by the prefix), on Android those of its Keystore and the
software keys of its app id. `CryptoEffects::delete_ephemeral_keys` is
inline, `SecureHardware`'s a write, as `delete_key` is there and there.

What peers must agree on is configuration, not Amboss's: the Wi-Fi Aware
service name and passphrase (`WifiAwareConfig`), the AWDL Bonjour type
(`ApplePeerWifiConfig`), the Bluetooth service and characteristics
(`GattServerSpec`). The framings and the GATT mechanics are Amboss's, pinned
by the revision an app depends on.

## Building and testing

```sh
cargo test --workspace                     # no shell macro of the generator
cargo test --workspace --features uniffi   # with `#[generate_uniffi_api]` (UniFFI)
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features uniffi -- -D warnings
cargo fmt --all --check
capabilities/check-features.sh          # each capability alone, with and without impl
capabilities/check-randomness.sh        # nothing but the random capability draws from the OS
./check-docs.sh                         # a doc's link leads somewhere, with and without impl
```

All of them pass on every commit: no clippy warning with any feature
set – whoever wrote the code –, and the whole tree formatted (`cargo fmt
--all`). An `#[allow]` carries its reason and stands only where the lint
is wrong for the code. What the macros generate is clippy-clean too: a
warning at an app's `#[generate_…_api(…)]` is fixed in the generator, not
allowed at the app's attribute.

`check-features.sh` checks that a capability's contract compiles without
its implementation and that `AppId` is there with no feature on: the
facade with no feature, `impl` alone, each feature alone and with `impl`,
all of them, and every capability crate with and without `impl` (it reads
features and crates from `cargo metadata`, and needs `jq`). The Swift and
the platform code compile only for their targets:
`cargo clippy -p amboss_capabilities --all-features --target aarch64-apple-ios`
(and `aarch64-apple-ios-sim`, `aarch64-linux-android`, the latter with the
NDK's `CC_aarch64_linux_android`).

`check-randomness.sh` checks that every random byte of Amboss's Rust comes
from the random capability: nothing but `amboss_random` depends on
`getrandom`, of any version, with every feature on, for the host, iOS and
Android. What a capability needs of a crate that brings its own way to the
OS (`rand`, `p256`, `aes-gcm`) it takes with that feature off; then
`rand::rng()` and `OsRng` do not compile either. It does not see a call
into the OS without a crate, the Swift or the Kotlin.

`check-docs.sh` documents every crate on its own – as it is, with `impl`
where it has that feature, with every feature – and fails on a link to
nothing. A contract's docs name its implementations as code, not as links:
they are there with `impl` alone.

The expected-output tests rewrite their snapshot under
`generator/tests/expected_*` when the generated code changes: the first
run fails and shows the difference, the second passes. Read the diff
before committing it.

## Status

In use by the apps built on it. The API is not stable: until a first
release, a change here may need a change in an app.

## License

Copyright (c) 2026 Patrick Mukherjee.

[Mozilla Public License 2.0](LICENSE). In short: use Amboss in any app,
closed and commercial ones included; if you change Amboss's own files and
ship them, publish those changes under the same license.

Contributions and forks: see [CONTRIBUTING.md](CONTRIBUTING.md).
