extern crate proc_macro;

use generate_core_api_macro::generate_core_api_macro_impl::generate_core_api_impl;
use proc_macro::TokenStream;

/// Says what a capability's method is. Every method of a trait listed
/// under `effects:` carries one – an unmarked method is a compile error:
///
/// - `#[effect(inline)]` – fast, asks nobody, reads nothing another writer
///   changes (the clock, a hash, a text measure): called inside the domain
///   call, under the model's lock. Only a capability with an inline method
///   may be a command's, a query's or a view's argument – the trait itself
///   when every method is inline, else its inline view (`&impl
///   InlineCryptoEffects`, [`macro@capability`]). It may borrow and return
///   any type.
/// - `#[effect(read)]` – changes nothing outside (a listing, a file's
///   text, a probe). Triggered with `trigger_read__<trait>__<method>`; runs
///   off every lock, any time, in parallel; its continuation takes an
///   `amboss_core::ReadEnd<Result<Ok, Err>>`. May declare
///   `timeout = "30 s"`, `retries = 2`, `pause = "200 ms"`.
/// - `#[effect(write)]` – brings the outside to a state, and doing it again
///   is harmless (a file's bytes, a setting). Triggered with
///   `trigger_write__<trait>__<method>(run, …)`: only inside a job run,
///   whose token the trigger takes – a write elsewhere does not compile.
/// - `#[effect(action)]` – happens once and cannot be repeated or undone (a
///   purchase, a consent dialog, a message sent). Triggered with
///   `trigger_action__<trait>__<method>`; runs at once, at most one in
///   flight per id – `by_id = product` or `by_id = (peer, file)` names the
///   parameters that make it, without it the method has one – and always
///   ends: its continuation takes an `amboss_core::ActionEnd<Result<Ok,
///   Err>>` (returned, timed out, panicked, already running). May declare
///   `timeout = "10 min"`.
/// - `#[effect(runtime)]` – the runtime's own call (the app state's store):
///   the domain has no trigger for it.
///
/// The kind is a promise the capability's author makes; the generator
/// cannot see the implementation. That a command calls only inline methods
/// under its locks is checked: its argument has no others. `generate_core_api` reads the mark from
/// the contract's source; here it is checked and passed through.
#[proc_macro_attribute]
pub fn effect(args: TokenStream, item: TokenStream) -> TokenStream {
    use generate_core_api_macro::parsing::parse_effects::{EffectMark, check_mark};
    let checked = syn::parse::<EffectMark>(args).and_then(|mark| {
        syn::parse::<syn::TraitItemFn>(item.clone())
            .and_then(|method| check_mark(&mark, &method.sig))
    });
    match checked {
        Ok(()) => item,
        Err(error) => error.to_compile_error().into(),
    }
}

/// On a capability's trait: makes its **inline view** beside it – a trait
/// `Inline<Trait>` holding the `#[effect(inline)]` methods only, which
/// every implementor of the trait is, in a module `inline_<trait>` of its
/// own (`inline_crypto_effects::InlineCryptoEffects`): a glob import of the
/// contract brings the module, not the view, so a call on a concrete
/// implementor never finds a method twice. A command, a query or a view takes a
/// capability with methods of other kinds by this view, so what blocks,
/// writes or asks the user cannot be called under the model locks – it is
/// no method of the argument:
///
/// ```
/// use amboss_generator::{capability, effect};
///
/// #[capability]
/// pub trait KeyEffects {
///     #[effect(inline)]
///     fn sign(&self, payload: Vec<u8>) -> Result<Vec<u8>, String>;
///     #[effect(write)]
///     fn delete_key(&self, tag: String) -> Result<(), String>;
/// }
///
/// // a command's helper: the capability by its inline view, in the module
/// // `#[capability]` puts beside the trait
/// use inline_key_effects::InlineKeyEffects;
/// fn signed(keys: &impl InlineKeyEffects, payload: Vec<u8>) -> Result<Vec<u8>, String> {
///     keys.sign(payload)
/// }
/// # fn main() {}
/// ```
///
/// The write is no method of the view – a compile error where it is called:
///
/// ```compile_fail,E0599
/// use amboss_generator::{capability, effect};
///
/// #[capability]
/// pub trait KeyEffects {
///     #[effect(inline)]
///     fn sign(&self, payload: Vec<u8>) -> Result<Vec<u8>, String>;
///     #[effect(write)]
///     fn delete_key(&self, tag: String) -> Result<(), String>;
/// }
///
/// use inline_key_effects::InlineKeyEffects;
/// fn rotated(keys: &impl InlineKeyEffects, tag: String) -> Result<(), String> {
///     keys.delete_key(tag) // no method named `delete_key` found for `&impl InlineKeyEffects`
/// }
/// # fn main() {}
/// ```
///
/// A trait whose every method is inline (the clock) needs no view: it may
/// be the argument itself. One without an inline method gets no inline view.
///
/// A trait with an `#[effect(read)]` method gets its **read view** too – a
/// trait `Read<Trait>` holding its inline and its read methods, in a module
/// `read_<trait>` (`read_media_library_effects::ReadMediaLibraryEffects`).
/// Only a view or a query that borrows no model takes a capability by it:
/// it holds no model lock, so its read keeps no command waiting on a model.
/// `&mut` where the methods take `&mut self`; a write or an action is no
/// method of it:
///
/// ```
/// use amboss_generator::{capability, effect};
///
/// #[capability]
/// pub trait PhotoEffects {
///     #[effect(read)]
///     fn photo(&mut self, id: String) -> Result<Vec<u8>, String>;
///     #[effect(action)]
///     fn delete(&mut self, id: String) -> Result<(), String>;
/// }
///
/// // a view that borrows no model: the capability by its read view
/// use read_photo_effects::ReadPhotoEffects;
/// fn photo(photos: &mut impl ReadPhotoEffects, id: String) -> Vec<u8> {
///     photos.photo(id).unwrap_or_default()
/// }
/// # fn main() {}
/// ```
///
/// A trait whose every method is inline or a read is its read view itself.
/// One with neither gets no view: nothing of it may be an argument.
#[proc_macro_attribute]
pub fn capability(_args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::inline_view::capability_impl(item.into())
        .unwrap_or_else(|error| error.to_compile_error())
        .into()
}

/// Marks the model's function that says what a job has to do: every thing
/// that is due and by when, derived from the model's state –
/// `#[job_check(list_file)] pub fn list_files_due(&self) -> Result<Vec<
/// amboss_core::JobDue<ListId>>, E>`. It reads state only, as a
/// query: `&self`, other models by `&`, a capability's inline view (`clock:
/// &impl ClockEffects`, for a deadline that needs the time) – and takes no
/// value; the pace (`amboss_core::Pace`: quiet, latest) lives in it; a
/// thing that failed for good is left out, one to retry named with a later
/// time. The runtime asks it after every change and whenever a run ended.
/// One per job declared in `jobs: […]`, directly above the job's run: the
/// check first, the `#[job_run(list_file)]` command the next item of the
/// same impl – anything else is a compile error naming the job and what
/// was found. A no-op pass-through.
#[proc_macro_attribute]
pub fn job_check(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// Marks the command of a job's run for one thing – read, merge, write,
/// record: `#[job_run(list_file)] pub fn run_list_file(&mut self, list:
/// ListId, run: &amboss_core::JobRun)`, directly under the job's
/// `#[job_check(list_file)]` function. The mark makes the command internal
/// by itself – only the runtime starts a run; `#[internal]` beside it is
/// refused, and so is `#[ordered]`. It takes
/// the thing's id as the check names it (none for a job of one
/// thing) and the run – the token every `trigger_write__…` takes; outside
/// a run it is refused. The runtime starts it when the thing is due and no
/// run is on its way for it. One per job. A no-op pass-through.
///
/// The command names one step – one call with the command on its result,
/// which records and names nothing – and the runtime asks the command again
/// when all that step led to has run, with the model as it is then, until
/// its outcome names no step (no call, no follow-up): the command alone
/// chooses what comes next. A run still naming a step after
/// `amboss_runtime::STEPS_A_RUN` askings is ended as failed
/// (`ProcessingError::RunWithoutEnd`). The mark names its job, nothing
/// else.
#[proc_macro_attribute]
pub fn job_run(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// Marks a **watcher**: a command the runtime fires after a step that
/// changed what it watches. A function watches what it borrows `&` – a
/// model whole (`&self`, `&OtherModel`) all of that model's fields, a
/// `#[field]` parameter its field; a view does by nature (its stale
/// notice), a command with this mark. There is no list: the `&`
/// parameters are the list. What it borrows `&mut` it changes and never
/// watches – so its own change never fires it.
///
/// ```ignore
/// #[amboss_generator::watch]
/// pub fn note_total(
///     #[field(OutsideModel.counts)] counts: &HashMap<u64, Count>,
///     #[field] total: &mut u32,
/// ) -> Result<EventOutcome, TallyModelProcessingError> { … }
/// ```
///
/// After every step the runtime asks which watchers its flags cover
/// (`amboss_core::CoreEvent::watchers_of`) and notes each as pending –
/// once, however many steps covered it. A firing is a thing in the jobs'
/// book: run where the jobs run (the job thread, `run_due_jobs`,
/// `flush_jobs`), never two of one watcher at once, at most three a
/// second, a second's rest after one that failed. The pending entry is
/// taken as its firing starts, so a change made meanwhile fires it once
/// more after it. A firing fired by a step of another firing's chain is
/// one deeper; one deeper than `amboss_runtime::STEPS_A_RUN` is not run
/// (`ProcessingError::RunWithoutEnd`, the watcher's name as the job): only
/// a cycle reaches it. A reload after a panic fires nothing, loading
/// fires nothing, a kill loses what is pending.
///
/// The mark makes the command internal – neither shell macro offers it;
/// `#[internal]` beside it is refused, so are `#[ordered]`, `#[job_run]`,
/// `#[job_check]` and `#[platform_event]`. It takes no event argument and
/// no `&JobRun`, and it watches something. A no-op pass-through.
#[proc_macro_attribute]
pub fn watch(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// Marks a command that **declares its follow-ups**: the commands that may
/// follow it, its own model's by the function's name, another model's as
/// `Model::function` – `#[follows()]` when none may. The command returns
/// an outcome of its follow-up type, `EventOutcome<<Model><Command>
/// FollowUps>`: a generated enum with a variant per command named (the
/// own model's `Note(u32)`, another's `BellModelRing`, the command's event
/// arguments), whose constructors (`plan`, `no_further_follow_ups`,
/// `follow_up_events_in_sequence`, `…_in_parallel`, `…_once_saved`) begin
/// the outcome, and which an `on_result` closure of it returns:
///
/// ```ignore
/// #[amboss_generator::follows(note, BellModel::ring)]
/// pub fn tally(value: u32) -> Result<EventOutcome<LedgerModelTallyFollowUps>, LedgerModelProcessingError> {
///     Ok(LedgerModelTallyFollowUps::follow_up_events_in_sequence([LedgerModelTallyFollowUps::Note(value)])
///         .follow_up_events_in_parallel([LedgerModelTallyFollowUps::BellModelRing])
///         .no_further_follow_ups())
/// }
/// ```
///
/// A follow-up of that type is one the command declared:
///
/// ```
/// # use amboss_generator::generate_core_api;
/// # use serde::*;
/// # mod effect_of_something_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/effect_of_something_file/mod.rs"));
/// # }
/// # pub mod follows_bell_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/follows_bell_file/mod.rs"));
/// # }
/// # pub mod follows_ledger_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/follows_ledger_file/mod.rs"));
/// # }
/// # pub mod domain {
/// #     pub use super::follows_bell_file as bell_model;
/// #     pub use super::follows_ledger_file as ledger_model;
/// # }
/// # #[generate_core_api(
/// #     scan: ["tests/follows_bell_file", "tests/follows_ledger_file"],
/// #     effects: ["tests/effect_of_something_file/mod.rs"],
/// # )]
/// # #[derive(Debug, Serialize, Deserialize)]
/// # pub enum FollowsAppApi {}
/// fn declared() -> EventOutcome<LedgerModelTallyFollowUps> {
///     LedgerModelTallyFollowUps::follow_up_events_in_sequence([LedgerModelTallyFollowUps::BellModelRing])
///         .no_further_follow_ups()
/// }
/// # fn main() {}
/// ```
///
/// Any other command does not compile there – it is no follow-up of that
/// type:
///
/// ```compile_fail,E0277
/// # use amboss_generator::generate_core_api;
/// # use serde::*;
/// # mod effect_of_something_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/effect_of_something_file/mod.rs"));
/// # }
/// # pub mod follows_bell_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/follows_bell_file/mod.rs"));
/// # }
/// # pub mod follows_ledger_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/follows_ledger_file/mod.rs"));
/// # }
/// # pub mod domain {
/// #     pub use super::follows_bell_file as bell_model;
/// #     pub use super::follows_ledger_file as ledger_model;
/// # }
/// # #[generate_core_api(
/// #     scan: ["tests/follows_bell_file", "tests/follows_ledger_file"],
/// #     effects: ["tests/effect_of_something_file/mod.rs"],
/// # )]
/// # #[derive(Debug, Serialize, Deserialize)]
/// # pub enum FollowsAppApi {}
/// fn undeclared() -> EventOutcome<LedgerModelTallyFollowUps> {
///     LedgerModelTallyFollowUps::follow_up_events_in_sequence([LedgerModelCommand::Note(1)])
///         .no_further_follow_ups()
/// }
/// # fn main() {}
/// ```
///
/// Beside it a command without the mark returns `EventOutcome` and names
/// any event. An outcome merges one whose follow-ups it may name: a
/// declared type's into `EventOutcome`, never the other way. The dispatch
/// erases the type – every step ends as an `EventOutcome`. Refused: a
/// name that is no command of the app (a query, an unknown model or
/// function), a command named twice, a marked command not returning its
/// follow-up type, and an outcome of a follow-up type without the mark. A
/// no-op pass-through: `generate_core_api` reads it by name from the
/// model's source file.
#[proc_macro_attribute]
pub fn follows(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// Marks the command where a **cycle ends**: `#[cycle_ends("it rings
/// while the bell is not quiet")]` – the reason, the condition the command
/// reads that stops it. `generate_core_api` checks the commands' graph:
/// a watch edge from every command whose `&mut` borrows cover what a
/// watcher watches to that watcher, a follow-up edge from a command that
/// declares its follow-ups (`#[follows(…)]`) to each it names – a settle
/// edge where that one takes a call's end. A cycle of watch edges alone is
/// a compile error always: nothing in it decides to stop. A cycle holding
/// a follow-up or settle edge is one unless a command of it carries this
/// mark; the mark on a command of no such cycle is one too, and so is an
/// empty reason. The errors tell the cycle step by step.
///
/// The check sees what is declared: a command that does not declare its
/// follow-ups has no follow-up edges, and a cycle through them is not
/// seen. The runtime's bound on a watcher's chain
/// (`amboss_runtime::STEPS_A_RUN`) guards those and the marked cycles
/// through watchers. A no-op pass-through: `generate_core_api` reads it by
/// name from the model's source file.
#[proc_macro_attribute]
pub fn cycle_ends(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// Marks an internal command – one only the core fires: a command
/// scheduled on a call's result (it takes a capability's answer), a step of
/// a chain the domain schedules, a step of a job run, a lifecycle or
/// platform fact's command. (A job run's own command needs no mark: its
/// `#[job_run(…)]` says it.) It has no turn: it runs when its step comes.
///
/// The macros that make a shell's surface – `generate_uniffi_api` and
/// `generate_frb_api` – leave it out of the shell's events, and both
/// refuse a command taking a `Result` among its arguments that does not
/// carry it: a shell has no answer to give. `generate_core_api` makes no
/// shell surface and does not check that rule – it refuses the mark beside
/// `#[ordered]` and beside `#[job_run(…)]` only –, so an app with no shell
/// macro is not told of a missing mark.
/// A no-op pass-through: the macros read it by name from the model's
/// source file.
#[proc_macro_attribute]
pub fn internal(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// Marks the command that takes a capability's platform events – what its
/// platform observed outside a call (a file changed, a purchase settled
/// elsewhere, a frame came in): `#[platform_event(document_folder)] pub fn
/// folder_changed(&mut self, events: Vec<DocumentFolderEvent>, clock:
/// &impl ClockEffects)`. The mark names the capability – one of Amboss's by its
/// name, a module of the app's own by its path; either holds
/// `platform_events::install` – and the command takes the platform events as
/// its one argument, a `Vec`, beside its models and capabilities: a burst is
/// one command. Its item is the capability's platform event type or a type of
/// the app's with `From` of it; a mark naming several capabilities
/// (`#[platform_event(wire, nearby)]`) takes all their platform events in the
/// order they came, as that one type. The command is internal – only the core
/// fires it. A capability's platform events go to one command.
///
/// From the marks `generate_core_api` makes the enum `PlatformEvent` (one
/// platform event, a variant per marked command) and `impl amboss_core::
/// CorePlatformEvents for AppCore`;
/// `amboss_runtime::Runtime::start_platform_events` starts the queue's worker
/// and installs its sink in the capabilities' registries,
/// `report_platform_events` delivers a batch without them (a test, a CLI). A
/// batch is fired as one command per marked command with platform events in it,
/// in the order of their models' names (a model's commands in its file's
/// order): a model whose command must see another's first takes both
/// capabilities in one command. A no-op pass-through.
#[proc_macro_attribute]
pub fn platform_event(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// Splits a command into a computing phase and a writing phase, at the
/// `commit!` in its body: the code above it only reads the model and runs
/// under the model's READ lock – views and queries keep reading meanwhile,
/// for a heavy computation (parsing a large imported file) –; the code
/// below it writes and runs under the WRITE lock, briefly.
///
/// ```ignore
/// #[amboss_generator::two_phase]
/// pub fn import_items(&mut self, list: ListId, bytes: Vec<u8>) -> Result<EventOutcome, E> {
///     let items = TodoItem::parse_all(&bytes);   // heavy, reads only
///     commit!(always);
///     self.add_items(list, items?)               // writes
/// }
/// ```
///
/// - `commit!()`: the writing runs only if no model the command reads was
///   written since its computation read it; else the whole command runs
///   again – `amboss_core::TWO_PHASE_TRIES` times, then once wholly under
///   the write lock. For a result computed from the model's state.
/// - `commit!(always)`: the writing runs whatever was written meanwhile;
///   it checks what it needs itself (the item still there). For a write
///   that does not depend on the state read (an import).
///
/// Written as one function, `&mut self`, returning `Result<EventOutcome,
/// ItsError>`; the attribute rewrites it where it stands (`&self`, the
/// code below the marker a `move` closure, `self` there `this`), so:
/// - above the marker the model is only read – a write does not compile;
///   finishing early is `?` with an error, never `return Ok(…)`;
/// - what crosses the marker is moved into the writing phase: a value
///   borrowed from the model does not compile – clone what you need;
/// - one `commit!`, at the top level of the body; only the command's own
///   model is written (`&OtherModel` may be read, `&mut OtherModel` is a
///   compile error).
///
/// `generate_core_api` reads the mark and generates the two-phase dispatch;
/// the shell macros see the command as written.
#[proc_macro_attribute]
pub fn two_phase(args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::two_phase::two_phase_impl(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Marks where a `#[two_phase]` command stops computing and starts
/// writing: `commit!()` or `commit!(always)`. The attribute takes it out;
/// anywhere else it is a compile error.
#[proc_macro]
pub fn commit(_input: TokenStream) -> TokenStream {
    generate_core_api_macro::two_phase::commit_outside().into()
}

/// On a model's `impl` block: makes its functions' `#[field]` parameters
/// legal – a command, a query, a job's check or run, a settle, a platform
/// event's command borrows the fields it needs instead of `self`:
///
/// ```ignore
/// #[amboss_generator::model]
/// impl TodoModel {
///     pub fn add_item(
///         #[field] items: &mut Vec<Item>,
///         #[field(SettingsModel.limit)] limit: &u32,
///         text: String,
///     ) -> Result<EventOutcome, TodoModelProcessingError> { … }
/// }
/// ```
///
/// `#[field] name: &T` / `&mut T` is the own model's field `name`,
/// `#[field(Model.name)] alias: &T` another model's. The generated dispatch
/// locks each model once – a read lock when nothing of it is borrowed
/// `&mut` – and hands the fields in out of the guard; a field borrowed
/// `&mut` counts as changed once the command returns `Ok` (its flag,
/// `UpdatedModelsFlag::TodoModelItems`), one borrowed `&` does not. A
/// function borrows a model whole or by its fields, never both; a field
/// at most once. `generate_core_api` reads the marks from the source file
/// – an unknown model or field is its error; this attribute only takes
/// them off the parameters, and nothing else.
#[proc_macro_attribute]
pub fn model(args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::parsing::field_params::model_impl(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Marks a **view**: a `pub fn` of the crate that borrows the models (or
/// their fields) it reads and returns what the shell shows –
/// `generate_core_api` finds the views by this mark when it scans the
/// crate, and makes each a view query (`ViewsQuery`) and a `ViewKind`.
/// A function without it is none. Makes its `#[field(Model.name)] alias:
/// &T` parameters legal too – the view reads that field, not the whole
/// model, and only a change of the field makes it stale. Takes the marks
/// off the parameters, and nothing else.
#[proc_macro_attribute]
pub fn view(args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::parsing::field_params::view_impl(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Makes a struct a **domain model**: `generate_core_api` finds the models
/// by this derive when it scans the crate (by the derive's last segment,
/// `amboss::Model`), and its `api` module writes `impl DomainModel for
/// <Model> {}` – a hand-written one is refused. One model a file. The
/// derive makes the field attributes `#[persist]` and `#[ephemeral]`
/// legal, asks one of them of every field, and hands the fields out to
/// the generated code – a model's fields may be private.
///
/// The SQL persistence generator reads the markers by name when it parses
/// the model's source file: `#[persist]` fields are saved, `#[ephemeral]`
/// ones never written, `Default::default()` at every load. A field with
/// neither or both does not compile. A model whose fields are all
/// `#[ephemeral]` has no table and is `Default` at every load.
///
/// The dispatch, the views and the SQL code lie in the module of
/// `generate_core_api` (the `api`), the model in a module of its own: the
/// derive adds `amboss_fields(key)` and `amboss_fields_mut(key)`, structs
/// of references to the fields, callable for the `api` module's
/// `FieldKey` only – which that module and the modules in it make:
///
/// ```
/// # pub mod api {
/// #     use amboss_generator::generate_core_api;
/// #     use serde::*;
/// #     #[generate_core_api(
/// #         scan: ["tests/sealed_library_file", "tests/sealed_parts_file"],
/// #     )]
/// #     #[derive(Debug, Serialize, Deserialize)]
/// #     pub enum SealedApi {}
/// pub fn visits(library: &crate::sealed_library_file::LibraryModel) -> u32 {
///     *library.amboss_fields(FieldKey { _sealed: () }).visits
/// }
/// # }
/// # pub use api::{DomainModel, EventOutcome};
/// # pub mod sealed_parts_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sealed_parts_file/mod.rs"));
/// # }
/// # pub mod sealed_library_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sealed_library_file/mod.rs"));
/// # }
/// # pub mod domain {
/// #     pub use super::sealed_library_file as library_model;
/// # }
/// # fn main() {
/// #     assert_eq!(api::visits(&Default::default()), 0);
/// # }
/// ```
///
/// Outside the `api` the key is not made – its field is private:
///
/// ```compile_fail,E0451
/// # pub mod api {
/// #     use amboss_generator::generate_core_api;
/// #     use serde::*;
/// #     #[generate_core_api(
/// #         scan: ["tests/sealed_library_file", "tests/sealed_parts_file"],
/// #     )]
/// #     #[derive(Debug, Serialize, Deserialize)]
/// #     pub enum SealedApi {}
/// # }
/// # pub use api::{DomainModel, EventOutcome};
/// # pub mod sealed_parts_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sealed_parts_file/mod.rs"));
/// # }
/// # pub mod sealed_library_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sealed_library_file/mod.rs"));
/// # }
/// # pub mod domain {
/// #     pub use super::sealed_library_file as library_model;
/// # }
/// fn forged() -> api::FieldKey {
///     api::FieldKey { _sealed: () }
/// }
/// # fn main() {}
/// ```
///
/// nor is the handout called without it:
///
/// ```compile_fail,E0277
/// # pub mod api {
/// #     use amboss_generator::generate_core_api;
/// #     use serde::*;
/// #     #[generate_core_api(
/// #         scan: ["tests/sealed_library_file", "tests/sealed_parts_file"],
/// #     )]
/// #     #[derive(Debug, Serialize, Deserialize)]
/// #     pub enum SealedApi {}
/// # }
/// # pub use api::{DomainModel, EventOutcome};
/// # pub mod sealed_parts_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sealed_parts_file/mod.rs"));
/// # }
/// # pub mod sealed_library_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sealed_library_file/mod.rs"));
/// # }
/// # pub mod domain {
/// #     pub use super::sealed_library_file as library_model;
/// # }
/// fn read(library: &sealed_library_file::LibraryModel) {
///     let _ = library.amboss_fields(());
/// }
/// # fn main() {}
/// ```
///
/// nor is a model a `DomainModel` of a key of its own – the trait's sealed
/// supertrait holds for the `FieldKey` only:
///
/// ```compile_fail,E0277
/// # pub mod api {
/// #     use amboss_generator::generate_core_api;
/// #     use serde::*;
/// #     #[generate_core_api(
/// #         scan: ["tests/sealed_library_file", "tests/sealed_parts_file"],
/// #     )]
/// #     #[derive(Debug, Serialize, Deserialize)]
/// #     pub enum SealedApi {}
/// # }
/// # pub use api::{DomainModel, EventOutcome};
/// # pub mod sealed_parts_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sealed_parts_file/mod.rs"));
/// # }
/// # pub mod sealed_library_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sealed_library_file/mod.rs"));
/// # }
/// # pub mod domain {
/// #     pub use super::sealed_library_file as library_model;
/// # }
/// struct HomeKey;
/// impl DomainModel<HomeKey> for sealed_library_file::LibraryModel {}
/// # fn main() {}
/// ```
///
/// A type a model stores is marked [`macro@validated`] instead. Every item
/// the derive adds is `#[doc(hidden)]`.
#[proc_macro_derive(Model, attributes(persist, ephemeral))]
pub fn model_derive(item: TokenStream) -> TokenStream {
    generate_core_api_macro::model_derive(item.into()).into()
}

/// Marks a **validated type** – its fields private, made only by its own
/// functions – that a model stores, or one whose fields the generated code
/// cannot name for being a sub-crate's (Rust knows no friend crate: a
/// sub-crate's type is read by the app's `api`): `#[amboss::validated]`
/// keeps the struct and hands its fields out unkeyed (`amboss_fields()`,
/// `amboss_fields_mut()`), and `amboss_build(…)` takes them in their order
/// – the SQL code reads and builds it from outside its module. A struct
/// with `pub` fields needs it not. Every item it adds is `#[doc(hidden)]`.
///
/// The same holds for a type that crosses to the shells: the generated
/// writer reads its fields through the handout. One a shell sends – a
/// command's or a query's argument – names the function that validates
/// it, `#[amboss::validated(by = try_new)]`: the reader passes it the
/// fields' values in their order, owned, and it returns `Self` – it
/// refuses nothing – or `Result<Self, E>` with `E: Display` – a refusal is
/// the shell's `ProcessingError::RefusedArgument`, naming the parameter.
#[proc_macro_attribute]
pub fn validated(args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::validated(args.into(), item.into()).into()
}

/// Marks a **worded type**: a struct or an enum of the core – a notice, a
/// reason – that crosses to the shells as its phrase. Wherever a view holds
/// it – a field, in an `Option`, a vector, a map, nested in a struct –, the
/// schema holds the union `TextPhrase` of the app's phrases' part
/// (`amboss_i18n_catalog`'s `Catalog::schema_part`, which the codegen step
/// merges in), and every typed layer reads the layer's `TextPhrase`, worded
/// by the files the catalog writes for it. The core knows no text: what it
/// holds stays a typed value.
///
/// The words are the app's: `generate_core_api` adds the trait `Phrasing`
/// – a method per worded type a view holds, its name the type's in snake
/// case – and the capabilities' last argument, `phrasing`, which every
/// pull writes its view with. The app's bridge implements it with the
/// app's function to its phrase and the phrase's writer:
///
/// ```
/// # pub mod api {
/// #     use amboss_generator::generate_core_api;
/// #     use serde::*;
/// #     #[generate_core_api(scan: ["tests/worded_desk_file"])]
/// #     #[derive(Debug, Serialize, Deserialize)]
/// #     pub enum WordedApi {}
/// # }
/// # pub use api::{DomainModel, EventOutcome};
/// # pub mod worded_desk_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/worded_desk_file/mod.rs"));
/// # }
/// # pub mod domain {
/// #     pub use super::worded_desk_file as desk_model;
/// # }
/// use amboss_core::flat::UnionOffset;
/// use amboss_core::flat::flatbuffers::FlatBufferBuilder;
/// use worded_desk_file::Notice;
///
/// #[derive(Debug)]
/// struct AppPhrasing;
///
/// impl api::Phrasing for AppPhrasing {
///     fn notice(&self, notice: &Notice, fbb: &mut FlatBufferBuilder<'_>) -> UnionOffset {
///         // An app: `let phrase = i18n::phrase_of(notice).write_flat(fbb);`
///         // `UnionOffset { tag: phrase.tag, value: phrase.value }`.
///         let _ = notice;
///         let start = fbb.start_table();
///         UnionOffset::new(1, fbb.end_table(start))
///     }
/// }
///
/// # fn main() {
/// let capabilities = api::AppCapabilitiesImpl::new(AppPhrasing);
/// # let _ = capabilities;
/// # }
/// ```
///
/// A bridge that hands no phrasing does not compile – no worded value
/// crosses unworded:
///
/// ```compile_fail,E0061
/// # pub mod api {
/// #     use amboss_generator::generate_core_api;
/// #     use serde::*;
/// #     #[generate_core_api(scan: ["tests/worded_desk_file"])]
/// #     #[derive(Debug, Serialize, Deserialize)]
/// #     pub enum WordedApi {}
/// # }
/// # pub use api::{DomainModel, EventOutcome};
/// # pub mod worded_desk_file {
/// #     include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/worded_desk_file/mod.rs"));
/// # }
/// # pub mod domain {
/// #     pub use super::worded_desk_file as desk_model;
/// # }
/// # fn main() {
/// let capabilities = api::AppCapabilitiesImpl::new();
/// # }
/// ```
///
/// A worded value crosses in a view only: no shell sends one, and only a
/// pull is written with the phrasing – a command's, a query's or a view's
/// parameter, a query's or a shell function's result, the error, what a
/// shell opens the app with and the open's answer that hold one are
/// refused, naming where. The mark stands on a struct or an enum without
/// generic parameters – not beside [`macro@withheld`], whose values the
/// phrase would hold – and takes nothing; it changes nothing else. A
/// flutter_rust_bridge or UniFFI shell, which is handed the core's own
/// types, is handed the value itself.
#[proc_macro_attribute]
pub fn worded(args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::worded::worded(args.into(), item.into()).into()
}

/// Marks a **withheld type**: a struct or an enum whose values are never
/// printed – a key, a recovery phrase. Wherever a value of it would be
/// printed, its name and "withheld" are: in the core, by the `Debug` the
/// mark writes – so in every value holding it, an event the runtime logs
/// among them –, and in every typed layer (Rust, Swift, Kotlin), by the
/// type's own print there. `generate_core_api` and the codegen step find
/// the type by this mark. It changes nothing else: the type's equality, its
/// bytes and the schema are the same, and what reads the value reads it
/// whole.
///
/// ```
/// #[amboss_generator::withheld]
/// #[derive(Clone, PartialEq)]
/// struct SealedRoot(Vec<u8>);
///
/// #[derive(Debug)]
/// enum Answer {
///     Sealed(SealedRoot),
///     Declined,
/// }
///
/// let answer = Answer::Sealed(SealedRoot(vec![7, 42]));
/// assert_eq!(format!("{answer:?}"), "Sealed(SealedRoot(withheld))");
/// assert_eq!(
///     format!("{:?}", [Some(SealedRoot(vec![7])), None]),
///     "[Some(SealedRoot(withheld)), None]",
/// );
/// # assert_eq!(format!("{:?}", Answer::Declined), "Declined");
/// # assert!(SealedRoot(vec![1]) == SealedRoot(vec![1]).clone());
/// ```
///
/// The mark writes `Debug` itself, and Rust takes one `Debug` a type: one
/// derived above the mark, or written by hand, does not compile (one
/// derived below it is refused by the mark, which sees it) – so no `Debug`
/// beside the mark prints a value:
///
/// ```compile_fail,E0119
/// #[derive(Clone, Debug)]
/// #[amboss_generator::withheld]
/// struct SealedRoot(Vec<u8>);
/// # fn main() {}
/// ```
///
/// ```compile_fail,E0119
/// #[amboss_generator::withheld]
/// struct SealedRoot(Vec<u8>);
///
/// impl std::fmt::Debug for SealedRoot {
///     fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
///         write!(formatter, "{:?}", self.0)
///     }
/// }
/// # fn main() {}
/// ```
///
/// ```compile_fail
/// #[amboss_generator::withheld]
/// #[derive(Clone, Debug)]
/// struct SealedRoot(Vec<u8>);
/// # fn main() {}
/// ```
///
/// What a type's own code prints is the type's: a `Display`, an error's
/// `#[error("…{0}")]`, a getter's value. The mark stands on a struct or an
/// enum that has values to withhold, without generic parameters, takes
/// nothing, and does not stand beside [`macro@worded`] – a phrase holds its
/// type's values. A flutter_rust_bridge or UniFFI shell, which is handed the
/// core's own types, prints what its bridge's generator prints; so does the
/// Dart layer.
#[proc_macro_attribute]
pub fn withheld(args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::withheld::withheld(args.into(), item.into()).into()
}

/// Marks **what a shell opens the app with**: a struct or an enum of the
/// crate – the database's path, and whatever else the app's start needs
/// from the platform (a folder the user picked, a first title worded in the
/// user's language) –, sent as bytes with the transport's open call
/// (`amboss_shell_ffi::BytesRuntime::open`). `generate_core_api` finds it by
/// this mark when it scans the crate: the schema roots it in `OpenMessage {
/// open }`, which every typed layer writes (`ShellOpen.message(open:)`), and
/// the `api` module reads a shell's bytes back with `open_from_flat` –
/// re-exported in `runtime_api` –, before any runtime exists. Its values
/// cross as a command's arguments do: a type marked
/// `#[amboss::validated(by = …)]` is built by that function, its refusal
/// `ProcessingError::RefusedArgument`. One type a crate, no generic
/// parameters; the mark changes nothing else.
#[proc_macro_attribute]
pub fn shell_open(args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::shell_open::shell_open(args.into(), item.into()).into()
}

/// Marks **the app's constants**: the one pure function of the core that
/// returns what every shell needs before it pulls anything – a palette, a
/// margin, the name of a format –, typed. `generate_core_api` finds it by
/// this mark when it scans the crate: its value joins the schema as
/// `OpenAnswer.constants`, beside the open's outcome (`OpenAnswer {
/// constants, outcome: OpenOutcome }`), and the generated
/// `open_answer_to_flat` calls it for every answer – a failed open's too,
/// as it needs no database and no runtime. An app without the mark has an
/// `OpenAnswer` without `constants`.
///
/// ```
/// pub struct Swatch {
///     pub red: u8,
///     pub green: u8,
///     pub blue: u8,
/// }
///
/// pub struct Constants {
///     pub palette: Vec<Swatch>,
///     pub margin: u32,
///     pub format: String,
/// }
///
/// #[amboss_generator::shell_start]
/// pub fn constants() -> Constants {
///     Constants {
///         palette: vec![Swatch { red: 200, green: 40, blue: 40 }],
///         margin: 16,
///         format: "A5".to_string(),
///     }
/// }
/// # fn main() {}
/// ```
///
/// The mark stands as a shell function's does (`#[amboss::shell_fn]`): on a
/// `pub fn` in a **model-free sub-crate** of the core, of a pure function's
/// form – neither `async` nor `unsafe`, no generic parameters, a value,
/// nothing impure named in its body (a guard, not a proof). Once a crate.
/// It refuses more: a parameter – the constants are computed from nothing,
/// before any runtime exists –
///
/// ```compile_fail
/// #[amboss_generator::shell_start]
/// pub fn constants(margin: u32) -> Constants {
///     Constants { margin }
/// }
/// pub struct Constants {
///     pub margin: u32,
/// }
/// # fn main() {}
/// ```
///
/// a `Result` – the constants are there at every open, a failed one too –
///
/// ```compile_fail
/// #[amboss_generator::shell_start]
/// pub fn constants() -> Result<Constants, String> {
///     Ok(Constants { margin: 16 })
/// }
/// pub struct Constants {
///     pub margin: u32,
/// }
/// # fn main() {}
/// ```
///
/// a value that is no struct or enum named by a path (`Vec<Swatch>`, a
/// tuple), and a body that names `static`, `thread_local`, `rand`,
/// `SystemTime` or `Instant`:
///
/// ```compile_fail
/// #[amboss_generator::shell_start]
/// pub fn constants() -> Constants {
///     let since = std::time::Instant::now();
///     Constants { margin: since.elapsed().as_secs() as u32 }
/// }
/// pub struct Constants {
///     pub margin: u32,
/// }
/// # fn main() {}
/// ```
#[proc_macro_attribute]
pub fn shell_start(args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::shell_start::shell_start(args.into(), item.into()).into()
}

/// Marks a **shell function**: a pure function of the core a shell calls
/// synchronously, on its own thread, without the runtime and without a
/// lock – a page curl's frame, a pan's movement, a layout –, also once per
/// frame. `generate_core_api` finds it by this mark when it scans the
/// crate: its parameters join the schema as `ShellFnArgs_<Function>`, its
/// value as `ShellFnResult_<Function> { value }`; the `api` module holds
/// `ShellFnKind` and the dispatcher `call_shell_fn(kind, args)`
/// (`call_shell_fn_with` lends the result's bytes), re-exported in
/// `runtime_api`; every typed layer writes `ShellFns`, a typed function per
/// shell function over the transport's synchronous call
/// (`amboss_shell_ffi`: `amboss_shell_call`).
///
/// ```
/// pub struct Point {
///     pub x: f64,
///     pub y: f64,
/// }
///
/// #[amboss_generator::shell_fn]
/// pub fn scaled(point: &Point, by: f64) -> Point {
///     Point {
///         x: point.x * by,
///         y: point.y * by,
///     }
/// }
/// # fn main() {}
/// ```
///
/// The mark stands on a `pub fn` in a **model-free sub-crate** of the core
/// (`<core>/<sub_crate>/src/…`, no `#[derive(amboss::Model)]` in it): what
/// holds no model cannot read one. `generate_core_api` refuses it in the
/// core crate's own modules and in a sub-crate holding a model, and it
/// refuses a parameter that is a model, a model's field (`#[field]`) or a
/// capability other than an inline view (`&impl InlineTextMeasure`, by the
/// views' rule – each such capability is a parameter of the dispatcher,
/// lent by its caller).
///
/// The mark itself refuses what is no pure function of its arguments – a
/// function that changes one:
///
/// ```compile_fail
/// #[amboss_generator::shell_fn]
/// pub fn push(to: &mut Vec<u8>, byte: u8) -> usize {
///     to.push(byte);
///     to.len()
/// }
/// # fn main() {}
/// ```
///
/// one that returns nothing:
///
/// ```compile_fail
/// #[amboss_generator::shell_fn]
/// pub fn noted(count: u32) {
///     let _ = count;
/// }
/// # fn main() {}
/// ```
///
/// one the generated dispatcher cannot call – not `pub`, `async`, `unsafe`,
/// a method, or generic:
///
/// ```compile_fail
/// #[amboss_generator::shell_fn]
/// fn twice(count: u32) -> u32 {
///     count * 2
/// }
/// # fn main() {}
/// ```
///
/// ```compile_fail
/// #[amboss_generator::shell_fn]
/// pub async fn twice(count: u32) -> u32 {
///     count * 2
/// }
/// # fn main() {}
/// ```
///
/// ```compile_fail
/// #[amboss_generator::shell_fn]
/// pub fn twice<T: Clone>(value: T) -> (T, T) {
///     (value.clone(), value)
/// }
/// # fn main() {}
/// ```
///
/// and one whose body names `static`, `thread_local`, `rand`, `SystemTime`
/// or `Instant` – state or a source outside the arguments:
///
/// ```compile_fail
/// #[amboss_generator::shell_fn]
/// pub fn next() -> u64 {
///     use std::sync::atomic::{AtomicU64, Ordering};
///     static LAST: AtomicU64 = AtomicU64::new(0);
///     LAST.fetch_add(1, Ordering::SeqCst) + 1
/// }
/// # fn main() {}
/// ```
///
/// ```compile_fail
/// #[amboss_generator::shell_fn]
/// pub fn now_ms() -> u128 {
///     std::time::SystemTime::now()
///         .duration_since(std::time::UNIX_EPOCH)
///         .map_or(0, |since| since.as_millis())
/// }
/// # fn main() {}
/// ```
///
/// That last check is a **guard, not a proof**: it reads the function's own
/// tokens for those five names, and what the functions it calls do it does
/// not see. Purity stays the author's promise – the same arguments give
/// the same value, and nothing else happens.
///
/// A parameter may be borrowed (`&str`, `&[T]`, `&T`: the dispatcher reads
/// the owned value and lends it). A function returning `Result<T, E>`
/// (`E: Display`) fails the call with `ProcessingError::ShellFnFailed`; an
/// argument its type's validating function refuses is
/// `ProcessingError::RefusedArgument`, named `ShellFns::<function>.
/// <parameter>`. A value the shell holds between calls is passed in and
/// handed back changed. Not for constants, and not for what a view can
/// carry.
#[proc_macro_attribute]
pub fn shell_fn(args: TokenStream, item: TokenStream) -> TokenStream {
    generate_core_api_macro::shell_fn::shell_fn(args.into(), item.into()).into()
}

/// Marks a command whose result depends on the commands the shell fired
/// before it (a position set while a slider is dragged, a turn, an undo):
/// the shell's commands of one order run in the order fired, whatever
/// thread each runs on (`amboss_core::CoreEvent`, the runtime's `fire`).
/// The order: `#[ordered]` the command's own, `#[ordered(group)]` shared by
/// the group's commands across models, `by_id = arg` one per id – one
/// argument, or several as a composite key (`by_id = (path, page)`); a
/// group orders by one id type, or by nothing; a named group is declared
/// with its count in `generate_core_api`'s `order_groups:`. The id shall
/// be an identifier – stable for the thing while the app runs –, which no
/// macro can check. `superseded` last: an event the same command follows
/// at once on its id is not run – for a command that carries the complete
/// new value of the one thing it sets.
/// `generate_core_api` reads it by name; an `#[internal]` command cannot
/// carry it. A no-op pass-through.
#[proc_macro_attribute]
pub fn ordered(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// The app's core API, on an `enum …Api {}` in the crate's `api` module.
/// It scans the crate – every `.rs` file below `CARGO_MANIFEST_DIR` in a
/// `src/` directory, its sub-crates' too, `target/` skipped – and reads
/// what each item is: a model a struct deriving [`macro@Model`], a view a
/// function marked [`macro@view`], the types the persistence reads any
/// struct or enum there and in the Amboss contracts the crate names
/// (`amboss_capabilities::secure_hardware`). Two types of one name are an
/// error, naming both files, once the generator reads one of them. What
/// it is told: `effects:` (the capabilities), `order_groups:`, `jobs:`;
/// `scan:` names what is read instead of the crate, for Amboss's own
/// fixtures.
#[proc_macro_attribute]
pub fn generate_core_api(args: TokenStream, item: TokenStream) -> proc_macro::TokenStream {
    TokenStream::from(
        generate_core_api_impl(
            proc_macro2::TokenStream::from(item),
            proc_macro2::TokenStream::from(args),
        )
        .unwrap_or_else(|e| e.to_compile_error()),
    )
}

/// The flutter_rust_bridge side of an app's generated API, on the bridge
/// crate's runtime struct: mirrors of the domain and query types named
/// under `types:` and of `ProcessingError`, the commands Dart may fire (per
/// model an enum of the bridge's own, without the internal commands,
/// converted into the core's), and an async bridge method per query and per
/// view (the `#[view]` functions of the files under `views:`). A command taking a capability's answer (a `Result`) is
/// refused unless it is marked `#[internal]`. It makes no core API: that
/// is `generate_core_api`'s.
#[cfg(feature = "frb")]
#[proc_macro_attribute]
pub fn generate_frb_api(attr: TokenStream, item: TokenStream) -> proc_macro::TokenStream {
    let args = proc_macro2::TokenStream::from(attr);
    let original_item = proc_macro2::TokenStream::from(item.clone());
    let struct_item = match syn::parse2::<syn::Item>(original_item.clone()) {
        Ok(syn::Item::Struct(item_struct)) => item_struct,
        Ok(other) => {
            return syn::Error::new_spanned(
                other,
                "generate_frb_api can only be applied to structs",
            )
            .to_compile_error()
            .into();
        }
        Err(error) => return error.to_compile_error().into(),
    };

    let mut segments: syn::punctuated::Punctuated<syn::PathSegment, syn::token::PathSep> =
        syn::punctuated::Punctuated::new();
    segments.push(syn::PathSegment {
        ident: struct_item.ident.clone(),
        arguments: syn::PathArguments::None,
    });
    let bridge_path = syn::Path {
        leading_colon: None,
        segments,
    };

    let generated = generate_frb_api_macro::generate_frb_api_macro_impl::generate_frb_api_impl(
        args,
        bridge_path,
    )
    .unwrap_or_else(|e| e.to_compile_error());

    TokenStream::from(quote::quote! {
        #original_item
        #generated
    })
}

/// The UniFFI bridge of an app, generated into the annotated inline module:
/// the commands a shell may fire as `Event`, the views and the queries a
/// shell may ask as exported async functions of the `bridge:` object,
/// `ViewSeed`, and `ViewKind` with `dirty_views` for the stale notices.
/// What crosses is read from the signatures of the model files (`models:`)
/// and the `#[view]` functions of the view files (`views:`): every command but the internal ones,
/// every query but the snapshot, less what `skip:` names per model. A
/// command taking a capability's answer (a `Result`) is refused unless it
/// is marked `#[internal]`.
///
/// `cqrs_module:` names the module of the core's generated enums,
/// `runtime_api:` the one of `Events`, `ProcessingError`, `ViewKind` and
/// `dirty_views` (beside it unless named), `error:` the bridge's error,
/// `supplied:` the arguments the bridge fills itself (a clock). The module
/// brings the core's types into scope under the names the domain files
/// use; what crosses the bridge for each is its `ToShell` / `FromShell`
/// implementation, written beside the module.
#[cfg(feature = "uniffi")]
#[proc_macro_attribute]
pub fn generate_uniffi_api(attr: TokenStream, item: TokenStream) -> proc_macro::TokenStream {
    TokenStream::from(
        generate_uniffi_api_macro::generate_uniffi_api_impl(
            proc_macro2::TokenStream::from(attr),
            proc_macro2::TokenStream::from(item),
        )
        .unwrap_or_else(|e| e.to_compile_error()),
    )
}
