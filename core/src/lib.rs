//! What an app's generated API implements, so one runtime can run any app.
//!
//! `#[generate_core_api]` emits a marker type `AppCore` with `impl Core`
//! and `impl CoreFlat`, and implements the other traits for the generated
//! `AppState`, `UpdatedModelsFlag`, `EventOutcome`, `ProcessingError` and
//! — when the app lists the persistence contract among its effects —
//! `AppCapabilitiesImpl`. The runtime (`amboss_runtime`) is written against
//! these traits only.
//!
//! Types and traits only, no IO: an app's pure domain crate depends on it.

pub mod calls;
pub mod flat;
mod job;
mod open;
pub mod saving;
mod watch;

pub use calls::{ActionEnd, ActionsInFlight, CallFault, ReadEnd};
pub use job::{
    APP_FILES, APP_STATE, JobAsk, JobDue, JobKey, JobRun, Pace, job_not_asked, run_step,
};
pub use open::{OpenFailed, OpenFailure};
pub use saving::{FailedSave, SaveStanding, SaveStandingShown, SavingRequest, UnsoundSpell};
pub use watch::Watcher;

use std::collections::HashSet;
use std::fmt::{Debug, Display};
use std::future::Future;
use std::hash::Hash;

use amboss_persistence::PersistenceEffects;
/// A value a model keeps in a file beside the store – what the generated
/// code names, and the domain through the persistence contract
/// (`amboss_capabilities::persistence::FileBytes`).
pub use amboss_persistence::{FileBytes, FileKey, FilesRead, Landed};

/// The types of one app, named once.
pub trait Core: Sized + Send + Sync + 'static {
    /// `AppState`: every model behind its lock.
    type State: CoreState<Self>;
    /// `Events`: every command of every model.
    type Event: CoreEvent<Self> + Debug + Clone + Send + 'static;
    /// `Queries`: every query of every model.
    type Query;
    /// `QueryOutcome`: every query's answer.
    type QueryOutcome;
    /// `UpdatedModelsFlag`: what a step changed, model or field.
    type Flag: CoreFlag<Self>;
    /// `ModelKind`: one per model.
    type ModelKind: Copy + Eq + Hash + Debug + Send + Sync + 'static;
    /// `EventOutcome`: what a command decided.
    type Outcome: CoreOutcome<Self>;
    /// `ProcessingError`: every model's error and the runtime's own.
    type Error: CoreError;
}

/// The state's persistence and its recovery.
pub trait CoreState<A: Core>: Send + Sync + Sized {
    /// The dirty models as a write saves them ([`Self::snapshot_dirty`]).
    type Snapshot: CoreSnapshot<A>;

    /// Every model, read from the database. A value kept in a file
    /// ([`FileBytes`]) is [`FileBytes::Loading`]: its file is read after
    /// the load ([`Self::files_loading`], [`Self::land_files`]).
    fn sql_load(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<Self>;

    /// The models in `dirty` as they are now – one point in time: every
    /// one read-locked before the first is cloned, the locks let go before
    /// anything is written. A poisoned model is left out.
    fn snapshot_dirty(&self, dirty: &HashSet<A::ModelKind>) -> Self::Snapshot;

    /// The keys of the values that wait for their file
    /// ([`FileBytes::Loading`]), by model – of the models that hold a
    /// value kept in a file, each under its read lock.
    fn files_loading(&self) -> Vec<(A::ModelKind, HashSet<FileKey>)>;

    /// The files read land on the values that wait for them
    /// ([`FileBytes::amboss_land`]), each model under its write lock as a
    /// step's change: the flag of every model a value changed in, and
    /// whether one of them became absent – its row names a file that is
    /// not there, the model is saved again. A poisoned model is left out:
    /// its reload waits for its files again.
    fn land_files(&self, read: &FilesRead) -> Vec<(A::Flag, Landed)>;

    /// Reloads every model a panicking step poisoned; returns their flags.
    fn recover_poisoned_models(
        &self,
        tx: &rusqlite::Transaction<'_>,
    ) -> rusqlite::Result<Vec<A::Flag>>;

    /// Whether one of `models` is poisoned: a step that panicked left it
    /// half-changed and it is not reloaded yet. [`Self::snapshot_dirty`]
    /// leaves such a model out – a write that landed did not save it, and
    /// its reload loses what it had not saved before.
    fn any_poisoned(&self, models: &HashSet<A::ModelKind>) -> bool;

    /// The saving's standing as the views read it: the runtime sets it as
    /// it tells the app's listener.
    fn save_standing(&self) -> &SaveStandingShown;
}

/// The dirty models as a write saves them: their values kept in files
/// first – the runtime writes each file that is not there yet –, then the
/// rows.
pub trait CoreSnapshot<A: Core>: Send {
    /// The models it holds that hold a value kept in a file – by their
    /// type, whether or not one is there now.
    fn models_with_files(&self) -> Vec<A::ModelKind>;

    /// Every value kept in a file, with its model: the runtime names each
    /// by its key ([`FileBytes::amboss_name_by_key`]) – in the snapshot
    /// only, the models keep their bytes.
    fn files_mut(&mut self, visit: &mut dyn FnMut(A::ModelKind, &mut FileBytes));

    /// The rows written – a value kept in a file as its key.
    fn sql_save(&self, tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()>;
}

/// A flag names its model – or the saving's standing, which no model holds.
pub trait CoreFlag<A: Core>: Debug + Send + Sync {
    /// The model the flag names, whole or by a field; None for the flag
    /// of the saving's standing.
    fn containing_model(&self) -> Option<A::ModelKind>;

    /// The flag a change of the saving's standing is told by – the views
    /// that borrow it watch it; None: no view borrows it, there is no such
    /// flag.
    fn save_standing() -> Option<Self>
    where
        Self: Sized;

    /// The model whose saved state the change reaches: its model for a
    /// whole model with a persisted field or a persisted field; `None` for
    /// an ephemeral field, or a model with no persisted field – nothing of
    /// it is saved, so the change leaves nothing unsaved.
    fn persisted_model(&self) -> Option<A::ModelKind>;
}

/// What a change left: the models it changed, and the calls and
/// follow-ups it asked for.
pub trait CoreOutcome<A: Core>: Send {
    /// The flags, taken as the change ends – before its calls run, so the
    /// shell learns of the change without waiting for them.
    fn take_updated_models(&mut self) -> Vec<A::Flag>;

    /// What the change asks of the app state's saving, in the order asked
    /// – taken as the change ends; the runtime carries it out before it
    /// publishes the change.
    fn take_saving_requests(&mut self) -> Vec<SavingRequest>;

    /// Whether the outcome names a step: it holds a call or a follow-up.
    /// Read before its calls run. A job run ends when its command's
    /// outcome names none ([`JobAsk`]).
    fn names_a_step(&self) -> bool;
}

/// The errors the runtime raises itself, in the app's error type.
pub trait CoreError: Debug + Display + Send + 'static {
    /// The state could not be written or read; `url` names where.
    fn not_persisted(error: String, url: String) -> Self;
    /// A step panicked; its poisoned models were reloaded.
    fn step_panicked(message: String) -> Self;
    /// The app did not open – its store, its migrations, its open's panic
    /// –: why, and the text of what failed (SQLite's, the file system's,
    /// the migrations', the panic's).
    fn not_opened(reason: OpenFailure, error: String) -> Self;
    /// A run of the job `job` was ended by the runtime: its command
    /// still named a step after `steps` askings – or, `job` a watcher's
    /// name, the watcher was fired `steps` times in a chain of firings
    /// each fired by the one before, and its next firing was not run.
    fn run_without_end(job: &'static str, steps: usize) -> Self;
    /// A model is poisoned and waits for its recovery.
    fn is_model_recovering(&self) -> bool;
}

/// An event as a shell emits it and the runtime receives it.
pub trait CoreEvent<A: Core> {
    /// The order this event keeps, its command marked `#[ordered]`: the
    /// shell's events of one key run in the order emitted. None: it runs
    /// whenever its step comes (an unordered command, a follow-up).
    fn ordered_on(&self) -> Option<Ordered>;

    /// The watchers a step's flags fire: every command marked `#[watch]`
    /// whose `&` borrows one of `changed` covers, in the generated order
    /// (the models by name, a model's watchers in its file's order).
    fn watchers_of(changed: &[A::Flag]) -> Vec<Watcher<Self>>
    where
        Self: Sized;
}

/// What a shell's bytes need of an app (`flat`): its commands and queries
/// read from FlatBuffers, its query results and errors written as
/// FlatBuffers, the views a step made stale named as a shell names them –
/// the generated `api` module's. The runtime's byte calls are written
/// against it (`amboss_runtime::Runtime::receive_event`, `pull_view`,
/// `query_bytes`); the view a pull writes is the capabilities'
/// ([`CoreCapabilities::view_to_flat`]).
pub trait CoreFlat: Core {
    /// The event a shell emitted, from its bytes, an `EventMessage` – the
    /// generated `Events::from_flat`.
    fn event_from_flat(bytes: &[u8]) -> Result<Self::Event, Self::Error>;

    /// A shell's query from its bytes, a `QueryMessage` – the generated
    /// `Queries::from_flat`.
    fn query_from_flat(bytes: &[u8]) -> Result<Self::Query, Self::Error>;

    /// A query's result as the shells read it – the generated
    /// `QueryOutcome::to_flat`; a result no shell reads as bytes (a whole
    /// model, a job's check) is an error.
    fn outcome_to_flat(outcome: &Self::QueryOutcome) -> Result<Vec<u8>, Self::Error>;

    /// An error as the shells read it, an `ErrorMessage` – the generated
    /// `ProcessingError::to_flat`.
    fn error_to_flat(error: &Self::Error) -> Vec<u8>;

    /// The views a step's flags made stale, each by the `u16` a shell
    /// pulls it by (`ViewKind as u16`): what a shell's stale stream sends.
    fn stale_views(flags: &[Self::Flag]) -> Vec<u16>;

    /// The views a shell names at its open, from the bytes of its
    /// `OpenViews` – the generated `open_views_from_flat`; no bytes name
    /// none.
    fn open_views_from_flat(bytes: &[u8]) -> Result<Vec<flat::OpenView>, Self::Error>;

    /// The open's answer as the shells read it, an `OpenAnswer` – the
    /// generated `open_answer_to_flat`: the app's constants (its
    /// `#[amboss::shell_start]` function's value, computed here – also for
    /// an open that failed) and the views pulled at the open, or the error
    /// it failed with, its display text and why ([`OpenFailure`]).
    fn open_answer_to_flat(
        opened: Result<Vec<flat::OpenedView>, OpenFailed<Self::Error>>,
    ) -> Vec<u8>;
}

/// The platform events an app's commands take – generated from the commands
/// marked `#[platform_event(…)]`, for an app that has one. The runtime's
/// platform event worker is written against it
/// (`amboss_runtime::Runtime::start_platform_events`).
pub trait CorePlatformEvents: Core {
    /// `PlatformEvent`: one platform event, of whichever marked command.
    type PlatformEvent: Send + 'static;

    /// Installs `sink` in the registry of every capability a mark names,
    /// in the order named: each registry hands it what arrived before, in
    /// order, then every platform event as it lands. `sink` only enqueues.
    fn install_platform_event_sinks(
        sink: std::sync::Arc<dyn Fn(Self::PlatformEvent) + Send + Sync>,
    );

    /// The commands a batch means: one per marked command with a platform event
    /// in `batch`, in the order of their models' names – as the generated
    /// API orders all it lists –, a model's in its file's order, each
    /// holding its platform events in the order they came.
    fn commands_of(batch: Vec<Self::PlatformEvent>) -> Vec<Self::Event>;
}

/// What the computing phase of a two-phase command
/// (`#[amboss_generator::two_phase]`) hands to its writing phase: the code
/// below the command's `commit!`, as a closure over the values computed
/// above it. The generated dispatch runs the computing phase under the
/// model's read lock – views and queries read the model meanwhile –, then
/// takes the write lock and calls [`Prepared::commit`].
///
/// `'prepared` is the lifetime of the command's reference arguments (its
/// capabilities): the closure may hold them, never the model it read –
/// what it needs of the model crosses as an owned value.
pub struct Prepared<'prepared, M, T, E> {
    commit: WritingPhase<'prepared, M, T, E>,
}

/// The code below a two-phase command's `commit!`.
type WritingPhase<'prepared, M, T, E> = Box<dyn FnOnce(&mut M) -> Result<T, E> + 'prepared>;

impl<'prepared, M, T, E> Prepared<'prepared, M, T, E> {
    /// The writing phase, as the `#[two_phase]` rewrite builds it.
    pub fn new(commit: impl FnOnce(&mut M) -> Result<T, E> + 'prepared) -> Self {
        Self {
            commit: Box::new(commit),
        }
    }

    /// Runs the writing phase on the model, under its write lock.
    pub fn commit(self, model: &mut M) -> Result<T, E> {
        (self.commit)(model)
    }
}

/// How often a `commit!()` command computes under the read lock and finds
/// a model changed before its writing phase, before it runs once more
/// wholly under the write lock – so a model written all the time cannot
/// starve it.
pub const TWO_PHASE_TRIES: u32 = 3;

/// How an ordered event keeps its order: its key and, for a command marked
/// `#[ordered(…, superseded)]`, the command – superseded, not run, when the
/// event received next on its key is the same command (a slider dragged: only
/// the last position runs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ordered {
    pub key: OrderKey,
    pub supersedable: Option<&'static str>,
}

/// An order group as the `#[ordered]` marks configure it – the generated
/// `ORDER_GROUPS` lists every one, so a programmer sees which commands
/// keep their order together (printed: one line for the group, one per
/// command).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderGroup {
    /// The group named in `#[ordered(group)]`, shared across models; a bare
    /// mark's is `Model::command`, a group of its own.
    pub name: &'static str,
    /// The type of the id its commands order by (`by_id = arg`), as
    /// written – `(A, B)` for a composite id; None: the group keeps one
    /// order.
    pub by_id: Option<&'static str>,
    pub members: &'static [OrderMember],
}

/// A command of an order group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderMember {
    /// `Model::command`.
    pub command: &'static str,
    /// The arguments that make its id, as named (`path`, `path, page`).
    pub by_id: Option<&'static str>,
    /// Not run when the same command follows it at once on its key.
    pub superseded: bool,
}

impl Display for OrderGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.by_id {
            Some(by) => writeln!(f, "{} by_id {by}", self.name)?,
            None => writeln!(f, "{}", self.name)?,
        }
        self.members.iter().try_for_each(|member| {
            let by = member
                .by_id
                .map(|by| format!(" by_id {by}"))
                .unwrap_or_default();
            let superseded = if member.superseded {
                ", superseded"
            } else {
                ""
            };
            writeln!(f, "  {}{by}{superseded}", member.command)
        })
    }
}

/// What an ordered event keeps its order in: its group (the group named
/// in `#[ordered(group)]`, shared across models, or the command's own,
/// `Model::command`) and, for
/// `#[ordered(…, by_id = arg)]`, a hash of that id – one argument, or
/// several as a database's composite key (`by_id = (path, page)`) – the
/// group keeps an order per id. Two ids of one hash share an order: a
/// collision orders more than needed, never less.
///
/// The id shall be an identifier: what stays the same for the thing as
/// long as the app runs (a handle the model gave it), not a value that
/// changes under it (a file's path). The runtime cannot tell the two
/// apart; choosing a stable one is the app's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OrderKey {
    group: &'static str,
    id: u64,
}

impl OrderKey {
    /// The one order of `group`.
    pub fn of(group: &'static str) -> Self {
        Self { group, id: 0 }
    }

    /// `group`'s order for `id` – one value, or a tuple for a composite
    /// id.
    pub fn by_id(group: &'static str, id: &impl Hash) -> Self {
        let mut hasher = std::hash::DefaultHasher::new();
        id.hash(&mut hasher);
        Self {
            group,
            id: std::hash::Hasher::finish(&hasher),
        }
    }
}

/// What a step leaves to run after it, in order: one event (with its own
/// follow-ups) after the other, a group of independent events that run
/// at the same time, or events that wait until the step's change is in
/// the app's store.
#[derive(Debug)]
pub enum FollowUp<E> {
    InSequence(E),
    InParallel(Vec<E>),
    /// Run once the change of the step that named them is saved: the
    /// runtime keeps them – in memory, never in the store – until a write
    /// of the app state landed that holds the step's change, then runs
    /// them one after the other, in the order named. A kill before that
    /// write loses the change and the events with it; so does the reload
    /// of a model a panicking step poisoned.
    OnceSaved(Vec<E>),
}

impl<E> FollowUp<E> {
    /// Every event, flattened in order — for inspection (tests).
    pub fn events(&self) -> Vec<&E> {
        match self {
            FollowUp::InSequence(event) => vec![event],
            FollowUp::InParallel(events) | FollowUp::OnceSaved(events) => events.iter().collect(),
        }
    }
}

/// The capabilities an app runs with: the persistence the runtime writes
/// the state through, and the two things only the generated code can do
/// with them. `'static`: the runtime's job runs and a call with a
/// timeout, each on a thread of its own, share them.
pub trait CoreCapabilities<A: Core>: Send + Sync + 'static {
    type Persistence: PersistenceEffects + Send + Sync;

    fn persistence(&self) -> &parking_lot::RwLock<Self::Persistence>;

    /// Runs one command against the state — the generated `Event::process`.
    fn process_event(&self, event: A::Event, state: &A::State) -> Result<A::Outcome, A::Error>;

    /// Answers a query from the state — the generated `Query::process`. A
    /// query may take a capability with an `#[effect(inline)]` method (a
    /// fast lookup such as the clock), read under its locks: it needs the capabilities as a
    /// command does.
    fn process_query(&self, query: A::Query, state: &A::State)
    -> Result<A::QueryOutcome, A::Error>;

    /// Writes the view a shell pulls – by its kind (`ViewKind as u16`) and
    /// the bytes of its arguments – as the shells read it: the view's value
    /// read under the read locks of what it borrows, written once they are
    /// let go, so no change waits for the writing – the generated
    /// `view_to_flat`. It takes the capabilities as a query does.
    fn view_to_flat(
        &self,
        kind: u16,
        args: &[u8],
        state: &A::State,
    ) -> Result<flat::Finished, A::Error>;

    /// What is due, and by when: every model's `#[job_check(…)]`
    /// answer, each with the command that starts its run. The runtime
    /// asks after every change and when a run ended.
    fn jobs_due(&self, state: &A::State) -> Vec<JobAsk<A::Event>>;

    /// Runs the calls a command asked for – its reads, writes and actions,
    /// each as its kind promises ([`calls`]) – and returns its follow-ups.
    /// `actions`: the app's actions in flight, the runtime's. A call with
    /// a timeout runs on a thread of its own, which shares `self`.
    fn run_calls(
        self: &std::sync::Arc<Self>,
        outcome: &mut A::Outcome,
        actions: &ActionsInFlight,
    ) -> impl Future<Output = Result<Vec<FollowUp<A::Event>>, A::Error>>;
}

#[cfg(test)]
mod tests {
    use super::FollowUp;

    // Scenario: a group's events and a single event read back in order.
    #[test]
    fn a_follow_up_lists_its_events_in_order() {
        assert_eq!(FollowUp::InSequence(1).events(), [&1]);
        assert_eq!(FollowUp::InParallel(vec![1, 2]).events(), [&1, &2]);
        assert_eq!(FollowUp::OnceSaved(vec![3, 4]).events(), [&3, &4]);
    }
}
