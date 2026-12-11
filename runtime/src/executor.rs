use std::{
    collections::HashSet,
    future::{self, Future},
    io,
    ops::Deref,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use amboss_core::{
    Core, CoreCapabilities, CoreError, CoreEvent, CoreFlag, CoreOutcome, CoreSnapshot, CoreState,
    FileKey, FilesRead, FollowUp, Landed, SavingRequest,
};
use amboss_persistence::{
    FailureKind, GivenUp, LastingCause, PersistenceEffects, PersistenceError, Reserve,
};
use log::{debug, info};
use parking_lot::{Condvar, Mutex};

use crate::files::FileBook;
use crate::jobs::JobBook;
use crate::once_saved::{Named, OnceSaved, Reloads};
use crate::open_failure::{MigrationFailure, store_failed};
use crate::recovery::{Recovery, RecoveryPlan};
use crate::saving::{AppStateSave, RESERVE_PACE, SaveRecord, SaveStanding};
use crate::shell_order::{OrderBook, Received};
use crate::watching::{Watching, current_depth, within_depth};
use amboss_core::JobRun;
use amboss_core::OpenFailed;

const TRY_UNLOCK_TIMEOUT: Duration = Duration::new(5, 0);
/// The first job is the runtime's own: the app state in its store – one
/// thing ([`amboss_core::JobKey::app_state`]), one writer, a run of one
/// write (a transaction over the changed models), at this pace; due, in a
/// run and at rest in the job book as every thing (`crate::jobs`).
///
/// The changed models are written once no change came for `quiet` (1 s),
/// at the latest `latest` (3 s) after the first change not written yet –
/// on the runtime's own clock ([`RuntimeClock`]). Public for a harness
/// that moves that clock ([`RuntimeConfig::with_clock`]): it passes the
/// pace instead of knowing its numbers.
pub const PERSISTENCE_PACE: amboss_core::Pace =
    amboss_core::Pace::new(Duration::new(1, 0), Duration::new(3, 0));

/// The step results the runtime hands back: every step's flags.
type Flags<A> = Vec<<A as Core>::Flag>;

/// A fact's own steps' flags, and what those steps scheduled.
type StepsAndScheduled<A> = (Flags<A>, Vec<FollowUp<<A as Core>::Event>>);

/// A change that was made ([`Runtime::change`]): what its command asked
/// for – its calls and follow-ups – is still to run
/// ([`Runtime::process_outcome`]). Dropped, they are not run.
pub struct Changed<A: Core>(Option<(A::Outcome, Reloads)>);

struct PersistenceState<A: Core> {
    // counted up when app_state changed,
    // needed to detect concurrent changes while disk io
    current_revision: u64,
    // all changes up to this number are persisted
    persisted_revision: u64,
    first_dirty_at: Option<Instant>,
    last_change_at: Option<Instant>,
    /// Model-level kinds accumulated since the last successful persist.
    /// Used to scope the SQL save to dirty models — untouched models
    /// skip the lock entirely.
    dirty_models: HashSet<A::ModelKind>,
    /// When the store last held all there was to write: the last write
    /// that landed, the load before any.
    last_saved_at: Instant,
    /// Whether writes land – failing since when, paused –, and the
    /// store's reserve of space.
    saving: SaveRecord,
    /// The follow-ups that wait for a write to land, and those one
    /// released (`crate::once_saved`). In memory only.
    once_saved: OnceSaved<A::Event>,
}

/// The shell's listener for the saving's standing
/// ([`Runtime::on_app_state_save_changed`]).
type SaveListener = Box<dyn Fn(AppStateSave) + Send + Sync>;

/// What the shell was last told of the saving, and whom to tell.
struct SaveTelling {
    told: SaveStanding,
    listener: Option<SaveListener>,
    /// The views that borrow the standing are owed its stale notice: it
    /// changed since the last one published.
    views_owed: bool,
}

impl<A: Core> PersistenceState<A> {
    /// The record of a state just loaded from a store whose reserve
    /// stands as `reserve` and is tended at `reserve_pace`.
    fn loaded(reserve: Reserve, reserve_pace: Duration, now: Instant) -> Self {
        Self {
            current_revision: 0,
            persisted_revision: 0,
            first_dirty_at: None,
            last_change_at: None,
            dirty_models: HashSet::new(),
            last_saved_at: now,
            saving: SaveRecord::new(reserve, now, reserve_pace),
            once_saved: OnceSaved::default(),
        }
    }

    fn is_dirty(&self) -> bool {
        self.persisted_revision < self.current_revision
    }

    /// A change of what the app state saves – `models`, none empty: a new
    /// revision to write. A change of ephemeral state only is none.
    fn record_change(&mut self, now: Instant, models: HashSet<A::ModelKind>) {
        let was_dirty = self.is_dirty();
        self.current_revision += 1;
        if !was_dirty {
            self.first_dirty_at = Some(now);
        }
        self.last_change_at = Some(now);
        self.dirty_models.extend(models);
    }

    /// When the pending changes are written: once the pace lets them
    /// ([`PERSISTENCE_PACE`]: no change came for its quiet time, at the
    /// latest its latest time after the first unwritten one) – after a
    /// failed write when its next try is due instead. None: clean, or the
    /// saving is paused.
    fn write_due_at(&self) -> Option<Instant> {
        if !self.is_dirty() || self.saving.is_paused() {
            return None;
        }
        if let Some(retry_at) = self.saving.retry_at() {
            return Some(retry_at);
        }
        let quiet = self
            .last_change_at
            .map(|last_change| last_change + PERSISTENCE_PACE.quiet);
        let aged = self
            .first_dirty_at
            .map(|first_dirty| first_dirty + PERSISTENCE_PACE.latest);
        quiet.into_iter().chain(aged).min()
    }

    /// When the app state's run has work: a write, or a spent reserve
    /// to make again. None: neither.
    fn due_at(&self) -> Option<Instant> {
        self.write_due_at()
            .into_iter()
            .chain(self.saving.restore_due_at())
            .min()
    }

    fn should_flush(&self, now: Instant) -> bool {
        self.write_due_at().is_some_and(|due| now >= due)
    }

    fn should_restore_reserve(&self, now: Instant) -> bool {
        self.saving.restore_due_at().is_some_and(|due| now >= due)
    }

    /// Capture the current dirty-model set for a persist attempt and
    /// clear it from the state. If the persist later fails, the caller
    /// must re-merge the captured kinds via [`Self::restore_dirty`] so
    /// the next attempt still sees them.
    fn take_dirty_models(&mut self) -> HashSet<A::ModelKind> {
        std::mem::take(&mut self.dirty_models)
    }

    /// Re-merge previously-captured kinds after a failed persist.
    /// Anything that arrived during the persist attempt stays; the app
    /// state rests as any thing whose run failed, then is written again.
    fn restore_dirty(&mut self, captured: HashSet<A::ModelKind>) {
        self.dirty_models.extend(captured);
    }

    /// A write failed: its models pending again, its failure dated and
    /// counted for [`AppStateSave`], its next try paced.
    fn mark_failed(&mut self, captured: HashSet<A::ModelKind>, failure: FailureKind, now: Instant) {
        self.restore_dirty(captured);
        self.saving.failed(failure, now, wall_clock_ms());
    }

    /// A write landed that noted `captured_revision` at its start: all up
    /// to it is in the store. Whether follow-ups that waited for it are
    /// ready now ([`OnceSaved::saved_through`]).
    fn mark_persisted_through(&mut self, captured_revision: u64, now: Instant) -> bool {
        self.last_saved_at = now;
        self.saving.landed();
        self.persisted_revision = self.persisted_revision.max(captured_revision);
        if self.is_dirty() {
            // Newer revisions arrived while the older snapshot was written. Start a fresh
            // debounce window from the latest known change time.
            self.first_dirty_at = self.last_change_at.or(Some(now));
        } else {
            self.first_dirty_at = None;
            self.last_change_at = None;
        }
        self.once_saved.saved_through(self.persisted_revision)
    }

    /// A step that read `seen` before its change names `events` for once
    /// that change is saved ([`OnceSaved::name`]).
    fn name_once_saved(&mut self, events: Vec<A::Event>, seen: Reloads) -> Named<A::Event> {
        self.once_saved
            .name(events, seen, self.current_revision, self.persisted_revision)
    }
}

/// Receives the updated-model flags after every step the runtime processes
/// — the shell's hook for telling its UI what changed. Direct calls inside
/// one command are one step: their flags arrive together.
pub trait ModelUpdatePublisher<A: Core>: Sync {
    fn publish(
        &self,
        updated_models_flag: &[A::Flag],
    ) -> impl Future<Output = Result<(), A::Error>> + Send;
}

/// A shared publisher publishes as the one it shares – the shell's, handed
/// to a runtime's thread ([`Runtime::on_models_recovered`]) and kept.
impl<A: Core, P: ModelUpdatePublisher<A> + Send> ModelUpdatePublisher<A> for Arc<P> {
    fn publish(
        &self,
        updated_models_flag: &[A::Flag],
    ) -> impl Future<Output = Result<(), A::Error>> + Send {
        self.as_ref().publish(updated_models_flag)
    }
}

/// For shells without a UI to tell (CLI, integration tests).
pub struct NoPublisher;

impl<A: Core> ModelUpdatePublisher<A> for NoPublisher {
    fn publish(
        &self,
        _updated_models_flag: &[A::Flag],
    ) -> impl Future<Output = Result<(), A::Error>> + Send {
        future::ready(Ok(()))
    }
}

/// The app's schema migrations, run once against the database before the
/// state loads; why they did not run is the open's reason
/// ([`MigrationFailure`]: a state of a newer build, SQLite's error, the
/// migrations not applicable – `run_refinery` reads it off refinery's
/// runner).
pub type Migrate = fn(&mut rusqlite::Connection) -> Result<(), MigrationFailure>;

/// The runtime's own clock: what the app state's pace, its tries after a
/// failed write, the reserve's pace and its rest in the job book count on
/// – a time that only goes on. The system's ([`Instant::now`]) unless the
/// config sets another ([`RuntimeConfig::with_clock`]).
pub type RuntimeClock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// What the runtime needs of the app before it loads the state.
#[derive(Clone)]
pub struct RuntimeConfig {
    pub migrate: Migrate,
    /// How often a spent reserve of the store is tried to be made again,
    /// and how long a failed write of the app state waits for its next
    /// try at the longest ([`RESERVE_PACE`] unless set).
    pub reserve_pace: Duration,
    /// The runtime's own clock ([`RuntimeClock`]).
    pub clock: RuntimeClock,
}

impl RuntimeConfig {
    pub fn new(migrate: Migrate) -> Self {
        Self {
            migrate,
            reserve_pace: RESERVE_PACE,
            clock: Arc::new(Instant::now),
        }
    }

    /// The same, on the clock given – a test's, which it moves instead of
    /// sleeping out a pace (and wakes the job thread after,
    /// [`Runtime::wake_jobs`]: the thread waits in real time). The clock
    /// must not go back.
    pub fn with_clock(self, clock: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        Self {
            clock: Arc::new(clock),
            ..self
        }
    }

    /// The same, with the reserve's pace as given – a test's, a device
    /// round's.
    pub fn with_reserve_pace(self, reserve_pace: Duration) -> Self {
        Self {
            reserve_pace,
            ..self
        }
    }
}

impl std::fmt::Debug for RuntimeConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeConfig")
            .finish_non_exhaustive()
    }
}

/// The runtime of one app (`A`) with its capabilities (`C`). Only
/// [`LoadedRuntime::activate`] makes one: no event runs before the shell
/// activated the runtime. The state and the capabilities are reached
/// through [`Deref`] ([`RuntimeShared`]).
pub struct Runtime<A: Core, C: CoreCapabilities<A>> {
    shared: RuntimeShared<A, C>,
    /// The models a panic reloaded, for the app's plan
    /// ([`Self::on_models_recovered`]).
    recovery: Recovery<A>,
}

/// What a runtime holds: the state, the capabilities and the record of
/// what is not written yet.
pub struct RuntimeShared<A: Core, C: CoreCapabilities<A>> {
    pub app_state: A::State,
    pub capabilities: Arc<C>,
    /// The actions in flight: one per action and id.
    actions: amboss_core::ActionsInFlight,
    /// The app state's record: what changed since it was last written.
    persistence_state: Mutex<PersistenceState<A>>,
    /// What the shell was last told of the saving. Held while it is
    /// told: one telling at a time, in the order the standing changed.
    save_telling: Mutex<SaveTelling>,
    /// The order the shell emitted its ordered events in, per order key.
    shell_order: Arc<OrderBook<amboss_core::OrderKey>>,
    /// The job runs in flight – the app state's too –, and what wakes
    /// the job thread.
    pub(crate) jobs: Arc<JobBook>,
    /// The runtime's own clock.
    clock: RuntimeClock,
    /// Told when the runner of the follow-ups a write released ended
    /// (with `persistence_state`): one runner at a time, in order.
    once_saved_ended: Condvar,
    /// The watchers' firings the steps owe (`crate::watching`).
    pub(crate) watching: Mutex<Watching<A::Event>>,
    /// What the runtime knows of the files of the values kept in files
    /// (`crate::files`). Taken under the store's lock where both are
    /// held: the store's first.
    files: Mutex<FileBook<A::ModelKind>>,
}

/// A dropped runtime stops its job thread, without a write of its own: a
/// drop is a kill, what was not written yet is lost as on a process kill
/// ([`Runtime::shutdown`] writes it first).
impl<A: Core, C: CoreCapabilities<A>> Drop for Runtime<A, C> {
    fn drop(&mut self) {
        self.shared.jobs.stop();
    }
}

impl<A: Core, C: CoreCapabilities<A>> Deref for Runtime<A, C> {
    type Target = RuntimeShared<A, C>;

    fn deref(&self) -> &Self::Target {
        &self.shared
    }
}

/// A runtime whose persisted state is loaded but which runs no event yet.
/// [`Self::activate`] turns it into a [`Runtime`] plus the [`AppStart`]
/// the shell reports through [`Runtime::report_start`].
pub struct LoadedRuntime<A: Core, C: CoreCapabilities<A>>(RuntimeShared<A, C>);

/// The start fact, not yet reported. Only [`LoadedRuntime::activate`]
/// makes one and [`Runtime::report_start`] consumes it, so a runtime
/// reports its start at most once.
///
/// A fact of its own, separate from [`LoadedRuntime::activate`], because a
/// shell needs a usable runtime *before* the start is reported: a UI shell
/// wires its listeners to the activated runtime, and only then — once the UI
/// can take the start's work — reports the start.
#[must_use = "report the start with Runtime::report_start"]
pub struct AppStart(());

impl<A: Core, C: CoreCapabilities<A>> LoadedRuntime<A, C> {
    /// Bootstrap a runtime: apply the app's schema migrations through the
    /// persistence capability, then load (or create) the persisted state.
    /// Shells construct the persistence
    /// capability with no schema attached; the migrations run here, so
    /// every shell of an app runs the same ones. A failure says why
    /// ([`OpenFailed`]): the migrations' own reason, or the store's
    /// ([`store_failed`]) where it refused the migrations or the load.
    pub fn new(config: RuntimeConfig, capabilities: C) -> Result<Self, OpenFailed<A::Error>> {
        let mut persister = capabilities.persistence().write();
        let mut not_migrated = None;
        let migrated = persister.migrate(|connection| {
            (config.migrate)(connection).map_err(|failure| {
                let text = failure.to_string();
                not_migrated = Some(failure);
                text
            })
        });
        migrated.map_err(|error| match not_migrated.take() {
            Some(failure) => failure.open_failed(),
            None => store_failed(&error),
        })?;
        let app_state = persister
            .with_transaction(|tx| A::State::sql_load(tx))
            .map_err(|error| store_failed(&error))?;
        info!("LoadedRuntime::new: persistence ready, app state loaded");
        let persistence_state =
            PersistenceState::loaded(persister.reserve(), config.reserve_pace, (config.clock)());
        let told = persistence_state.saving.standing();
        app_state.save_standing().set(told);
        drop(persister);
        // The values kept in files wait for them: read off the start.
        let files = Mutex::new(FileBook::loaded(app_state.files_loading()));
        Ok(Self(RuntimeShared {
            app_state,
            capabilities: Arc::new(capabilities),
            actions: amboss_core::ActionsInFlight::default(),
            persistence_state: Mutex::new(persistence_state),
            save_telling: Mutex::new(SaveTelling {
                told,
                listener: None,
                views_owed: false,
            }),
            shell_order: Arc::default(),
            jobs: Arc::new(JobBook::on_clock(Arc::clone(&config.clock))),
            clock: config.clock,
            once_saved_ended: Condvar::new(),
            watching: Mutex::default(),
            files,
        }))
    }

    /// The runtime takes events from here on — and the start fact, still
    /// unreported: the shell reports it through [`Runtime::report_start`]
    /// once its UI can take the start's work.
    pub fn activate(self) -> (Runtime<A, C>, AppStart) {
        (
            Runtime {
                shared: self.0,
                recovery: Recovery::default(),
            },
            AppStart(()),
        )
    }
}

impl<A: Core, C: CoreCapabilities<A>> RuntimeShared<A, C> {
    /// Records a step's change to the models `flags` name: the app state
    /// is due by its pace.
    /// Records the step's change of the saved state: the models its flags
    /// reach persisted ([`CoreFlag::persisted_model`]). Flags of ephemeral
    /// state only leave nothing unsaved – no write is due, and what waits
    /// for the save follows at once.
    fn record_state_change(&self, flags: &[A::Flag]) {
        let models: HashSet<A::ModelKind> =
            flags.iter().filter_map(CoreFlag::persisted_model).collect();
        if models.is_empty() {
            return;
        }
        let now = (self.clock)();
        self.persistence_state.lock().record_change(now, models);
    }

    /// How long until the app state is due by its pace; zero: due now.
    /// None: nothing to write.
    pub(crate) fn app_state_due_in(&self) -> Option<Duration> {
        self.persistence_state
            .lock()
            .due_at()
            .map(|due| due.saturating_duration_since((self.clock)()))
    }

    /// Whether the files of the values kept in files are to be read: after
    /// the load, after a reload ([`Self::read_app_files`]).
    pub(crate) fn app_files_due(&self) -> bool {
        self.files.lock().read_due()
    }

    /// The files' run, whose place in the job book the caller holds: the
    /// file of every value that waits for one read, one at a time under
    /// the store's read lock, and landed on the values that still wait –
    /// a value changed meanwhile keeps its change ([`CoreState::land_files`]);
    /// a file not there, or holding other bytes than its key names, makes
    /// its values absent, and their models are saved again. The models it
    /// changed are published as a step's, their watchers noted. Then, every
    /// file read, the files no row names are removed – what a kill between
    /// a file and its rows left – and the read is not due any more. A
    /// file that could not be read keeps its values waiting and fails the
    /// run: it is tried again after the run's rest.
    pub(crate) fn read_app_files(
        &self,
        publisher: &impl ModelUpdatePublisher<A>,
    ) -> Result<(), PersistenceError> {
        if !self.app_files_due() {
            return Ok(());
        }
        let waiting: HashSet<FileKey> = self
            .app_state
            .files_loading()
            .into_iter()
            .flat_map(|(_, keys)| keys)
            .collect();
        let mut read = FilesRead::default();
        let mut failed = None;
        for key in waiting {
            let bytes = self.capabilities.persistence().read().read_file(&key);
            match bytes {
                Ok(Some(bytes)) if FileKey::of(&bytes) == key => read.found(key, bytes),
                Ok(Some(_)) => {
                    log::warn!("the file of {key:?} holds other bytes: its values are absent");
                    read.absent(key);
                }
                Ok(None) => read.absent(key),
                Err(error) => {
                    log::warn!("the file of {key:?} was not read: {error}");
                    failed = Some(error);
                }
            }
        }
        self.files.lock().found(read.found_keys().copied());
        let landed = self.app_state.land_files(&read);
        if !landed.is_empty() {
            let absent: HashSet<A::ModelKind> = landed
                .iter()
                .filter(|(_, landing)| *landing == Landed::Absent)
                .filter_map(|(flag, _)| flag.persisted_model())
                .collect();
            if !absent.is_empty() {
                let now = (self.clock)();
                self.persistence_state.lock().record_change(now, absent);
            }
            let flags: Flags<A> = landed.into_iter().map(|(flag, _)| flag).collect();
            debug!("the files read landed in {flags:?}");
            let watchers = A::Event::watchers_of(&flags);
            if !watchers.is_empty() {
                self.watching.lock().note(watchers, current_depth() + 1);
            }
            self.jobs.wake();
            if let Err(error) = block_on(publisher.publish(&flags)) {
                log::warn!("the files read were not told to the views: {error}");
            }
        }
        if let Some(error) = failed {
            return Err(error);
        }
        let Some(mut store) = self
            .capabilities
            .persistence()
            .try_write_for(TRY_UNLOCK_TIMEOUT)
        else {
            return Err(PersistenceError::IOError(
                io::Error::other("Could not acquire persistence capability lock"),
                "app_files".into(),
            ));
        };
        let removed = self.files.lock().sweep(&mut *store)?;
        if removed > 0 {
            info!("{removed} files no row names were removed");
        }
        Ok(())
    }

    /// The app state's run, whose place in the job book the caller holds:
    /// the changed models written in one transaction – or, with nothing
    /// to write, a spent reserve made again when its pace lets it. A
    /// changed standing is told ([`Runtime::on_app_state_save_changed`]).
    /// `whatever_its_time`: also before the pace lets it (a flush: it
    /// writes, it does not tend the reserve). Ok(false): nothing was
    /// written – nothing to write, not due yet, or the saving is paused.
    pub(crate) fn write_app_state(
        &self,
        whatever_its_time: bool,
    ) -> Result<bool, PersistenceError> {
        let written = self.app_state_run(whatever_its_time);
        self.tell_save_changes();
        written
    }

    fn app_state_run(&self, whatever_its_time: bool) -> Result<bool, PersistenceError> {
        let now = (self.clock)();
        let captured = {
            let mut state = self.persistence_state.lock();
            if state.saving.is_paused() {
                debug!("the saving is paused: nothing is written.");
                return Ok(false);
            }
            if state.is_dirty() && (whatever_its_time || state.should_flush(now)) {
                Some((state.current_revision, state.take_dirty_models()))
            } else if !whatever_its_time && state.should_restore_reserve(now) {
                None
            } else {
                debug!("persistence is not due yet.");
                return Ok(false);
            }
        };
        let Some((captured_revision, captured_dirty)) = captured else {
            self.restore_reserve();
            return Ok(false);
        };

        debug!(
            "Persisting snapshot at revision {captured_revision}; dirty models: {:?}.",
            captured_dirty
        );

        match self
            .capabilities
            .persistence()
            .try_write_for(TRY_UNLOCK_TIMEOUT)
        {
            None => {
                // Couldn't get the capability lock; restore the dirty
                // set so the next attempt still tries these models.
                let error = PersistenceError::IOError(
                    io::Error::other("Could not acquire persistence capability lock"),
                    "app_state".into(),
                );
                self.persistence_state.lock().mark_failed(
                    captured_dirty,
                    error.kind(),
                    (self.clock)(),
                );
                debug!("Not persisted! Could not get the persistence capability lock.");
                Err(error)
            }
            Some(mut unlocked) => {
                let mut result = self.save_dirty(&mut *unlocked, &captured_dirty);
                // The storage is full: the store's reserve is given up,
                // and the write tried once more on the space it freed –
                // at once, under the store's lock, before another writer
                // takes it. Any other failure leaves the reserve.
                let reserve_kept = self.persistence_state.lock().saving.reserve() == Reserve::Kept;
                if let Err(error) = &result
                    && reserve_kept
                    && error.kind() == FailureKind::Lasting(LastingCause::NoSpace)
                    && unlocked.give_up_reserve() == GivenUp::Freed
                {
                    info!(
                        "the storage is full: the reserve is given up, the app state written again"
                    );
                    self.persistence_state
                        .lock()
                        .saving
                        .reserve_tended(Reserve::Spent, (self.clock)());
                    result = self.save_dirty(&mut *unlocked, &captured_dirty);
                }
                if let Err(error) = result {
                    self.persistence_state.lock().mark_failed(
                        captured_dirty,
                        error.kind(),
                        (self.clock)(),
                    );
                    return Err(error);
                }
                // A changed model that is poisoned was left out of the
                // write, and its reload loses what it had not saved: what
                // waits for the save is dropped, not released. Asked under
                // the store's lock, which the reload needs: a model
                // poisoned when its snapshot was due is poisoned still.
                let left_out = self.app_state.any_poisoned(&captured_dirty);
                let released = {
                    let mut state = self.persistence_state.lock();
                    if left_out {
                        state.once_saved.lost_unsaved();
                    }
                    state.mark_persisted_through(captured_revision, (self.clock)())
                };
                debug!("state persisted");
                if released {
                    self.jobs.wake();
                }
                Ok(true)
            }
        }
    }

    /// The saving checked on request, the caller holding the app state's
    /// place in the job book: a failing write tried now, whatever its
    /// next try's time; then – no write failing – a spent reserve tried to
    /// be made again, whatever its pace. Whether the write failed. A
    /// sound saving and a paused one are left as they are.
    pub(crate) fn check_saving(&self) -> bool {
        let failing = self.persistence_state.lock().saving.is_failing();
        let failed = failing && self.app_state_run(true).is_err();
        if self.persistence_state.lock().saving.standing() == SaveStanding::StorageFull {
            self.restore_reserve();
        }
        self.tell_save_changes();
        failed
    }

    /// The models in `dirty`, saved: a snapshot of them (a brief read
    /// lock on each, so untouched models are never locked), the files of
    /// their values kept in files that have none yet, then their rows in
    /// one transaction – a crash mid-flush either keeps the old rows in
    /// full or lands the new ones in full, and never leaves a row naming
    /// a file that is not there. A failed file write fails the save. Once
    /// the rows landed, the files no row names any more are removed. A
    /// panic in the write is a failed write: the transaction rolls back,
    /// the models stay pending.
    fn save_dirty(
        &self,
        store: &mut C::Persistence,
        dirty: &HashSet<A::ModelKind>,
    ) -> Result<(), PersistenceError> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut snapshot = self.app_state.snapshot_dirty(dirty);
            let mut files = self.files.lock();
            let named = files.write_files::<A, _, _>(store, &mut snapshot)?;
            store.with_transaction(|tx| snapshot.sql_save(tx))?;
            files.saved(store, named);
            Ok(())
        }))
        .unwrap_or_else(|payload| {
            Err(PersistenceError::IOError(
                io::Error::other(format!(
                    "the write panicked: {}",
                    panic_message(payload.as_ref())
                )),
                "app_state".into(),
            ))
        })
    }

    /// Tries to make the spent reserve again: it succeeds once its size
    /// is free. Tried or not, the next try waits its pace.
    fn restore_reserve(&self) {
        let reserve = self
            .capabilities
            .persistence()
            .try_write_for(TRY_UNLOCK_TIMEOUT)
            .map_or(Reserve::Spent, |mut store| store.restore_reserve());
        debug!("the reserve, tried to be made again: {reserve:?}");
        self.persistence_state
            .lock()
            .saving
            .reserve_tended(reserve, (self.clock)());
    }

    /// How the app state's writing stands ([`Runtime::app_state_save`]).
    fn save(&self) -> AppStateSave {
        let state = self.persistence_state.lock();
        AppStateSave {
            unsaved: state.is_dirty(),
            saved_ago: state.last_saved_at.elapsed(),
            standing: state.saving.standing(),
        }
    }

    /// The reloads so far, for a step to read before its change
    /// ([`Self::once_saved`]).
    fn reloads(&self) -> Reloads {
        self.persistence_state.lock().once_saved.reloads()
    }

    /// A step that read `seen` before its change names `events` for once
    /// that change is saved (`crate::once_saved`): kept until a write
    /// landed that holds it – nothing is handed back –, or, with nothing
    /// unsaved and nothing ready before them, handed back to follow the
    /// step at once.
    fn once_saved(&self, events: Vec<A::Event>, seen: Reloads) -> Vec<A::Event> {
        let named = self.persistence_state.lock().name_once_saved(events, seen);
        match named {
            Named::AtOnce(events) => events,
            Named::Kept => {
                self.jobs.wake();
                Vec::new()
            }
            Named::Dropped => {
                log::warn!(
                    "follow-ups for once their step's change is saved are dropped: a model was reloaded since"
                );
                Vec::new()
            }
        }
    }

    /// A step's follow-ups as the runtime runs them now: those for once
    /// its change is saved ([`FollowUp::OnceSaved`]) kept, or – nothing
    /// unsaved – in-sequence follow-ups in their place.
    fn keep_once_saved(
        &self,
        follow_ups: Vec<FollowUp<A::Event>>,
        seen: Reloads,
    ) -> Vec<FollowUp<A::Event>> {
        follow_ups
            .into_iter()
            .flat_map(|follow_up| match follow_up {
                FollowUp::OnceSaved(events) => self
                    .once_saved(events, seen)
                    .into_iter()
                    .map(FollowUp::InSequence)
                    .collect(),
                at_once => vec![at_once],
            })
            .collect()
    }

    /// The groups `follow_up` runs as, one after the other, each group's
    /// events at the same time. Follow-ups for once a change is saved that
    /// no step's continuation kept – a list a caller made itself – count
    /// from now.
    fn groups_of(&self, follow_up: FollowUp<A::Event>) -> Vec<Vec<A::Event>> {
        match follow_up {
            FollowUp::InSequence(event) => vec![vec![event]],
            FollowUp::InParallel(events) => vec![events],
            FollowUp::OnceSaved(events) => self
                .once_saved(events, self.reloads())
                .into_iter()
                .map(|event| vec![event])
                .collect(),
        }
    }

    /// A runner of the follow-ups a write released begins, if there are
    /// any and none runs – `after_the_runner`: once the one that runs has
    /// ended. True: the caller runs them
    /// ([`Runtime::run_released_once_saved`]).
    pub(crate) fn begin_once_saved(&self, after_the_runner: bool) -> bool {
        let mut state = self.persistence_state.lock();
        while after_the_runner && state.once_saved.is_running() {
            self.once_saved_ended.wait(&mut state);
        }
        state.once_saved.begin()
    }

    /// The runner ended, whatever is left: the next one takes it.
    pub(crate) fn end_once_saved(&self) {
        self.persistence_state.lock().once_saved.end();
        self.once_saved_ended.notify_all();
    }

    /// Tells the shell's listener the saving's standing if it differs
    /// from what it was last told, and sets it where the views read it:
    /// the views that borrow it are owed its stale notice – the next step
    /// publishes it, and the job thread, woken, at its next round.
    fn tell_save_changes(&self) {
        let mut telling = self.save_telling.lock();
        let save = self.save();
        if save.standing == telling.told {
            return;
        }
        telling.told = save.standing;
        self.app_state.save_standing().set(save.standing);
        if <A::Flag as CoreFlag<A>>::save_standing().is_some() {
            telling.views_owed = true;
            self.jobs.wake();
        }
        if let Some(listener) = &telling.listener {
            listener(save);
        }
    }

    /// The stale notice the views that borrow the saving's standing are
    /// owed, taken: published by the caller.
    pub(crate) fn owed_standing_notice(&self) -> Option<A::Flag> {
        let mut telling = self.save_telling.lock();
        if !std::mem::take(&mut telling.views_owed) {
            return None;
        }
        <A::Flag as CoreFlag<A>>::save_standing()
    }

    /// Publishes the stale notice of the saving's standing if the views
    /// are owed it.
    pub(crate) async fn publish_owed_standing<P: ModelUpdatePublisher<A>>(
        &self,
        publisher: &P,
    ) -> Result<(), A::Error> {
        match self.owed_standing_notice() {
            Some(flag) => publisher.publish(&[flag]).await,
            None => Ok(()),
        }
    }
}

impl<A: Core, C: CoreCapabilities<A>> Runtime<A, C> {
    /// What a step's outcome asked of the saving, carried out in order as
    /// the user's buttons would: a pause, a resume – after which the write
    /// is tried at once –, a check ([`Self::check_app_state_saving`]),
    /// whose try runs here, on the step's thread, before the step
    /// publishes.
    fn carry_out_saving_requests(&self, requests: &[SavingRequest]) {
        if requests.is_empty() {
            return;
        }
        for request in requests {
            match request {
                SavingRequest::Pause => self.persistence_state.lock().saving.pause(),
                SavingRequest::Resume => {
                    let now = (self.clock)();
                    self.persistence_state.lock().saving.resume(now);
                    self.jobs.wake();
                }
                SavingRequest::Check => self.app_state_check_now(),
            }
        }
        self.tell_save_changes();
    }

    /// How the app state's writing stands: whether changes wait, and
    /// what to tell the user ([`SaveStanding`]) – everything written, the
    /// storage full with everything written (the store's reserve spent),
    /// not saved since when and after how many tries, paused – for a
    /// shell that tells its user (`on_failed_run` names the app state's
    /// failed run, this says what to tell). The pull, for the start;
    /// [`Self::on_app_state_save_changed`] tells every change after it.
    pub fn app_state_save(&self) -> AppStateSave {
        self.save()
    }

    /// From now on `listener` is told how the saving stands whenever the
    /// standing differs from the one told before: a write failed (every
    /// failed try – its count changes; they are paced, see
    /// [`RESERVE_PACE`](crate::RESERVE_PACE)) or landed again, the reserve
    /// was spent or made again, the saving was paused or resumed. It is
    /// called on the thread that changed the standing – a run's, or the
    /// caller's of [`Self::pause_app_state_saving`] –, one telling at a
    /// time and in order: it hands the fact on and returns, and must not
    /// pause or resume the saving itself. Set once; what stood before is
    /// the pull's ([`Self::app_state_save`]).
    pub fn on_app_state_save_changed(
        &self,
        listener: impl Fn(AppStateSave) + Send + Sync + 'static,
    ) {
        let mut telling = self.save_telling.lock();
        if telling.listener.is_some() {
            log::warn!("on_app_state_save_changed: a listener is set already, this one is ignored");
            return;
        }
        telling.listener = Some(Box::new(listener));
    }

    /// The user pauses the saving while it is not saved
    /// ([`SaveStanding::NotSaved`] → [`SaveStanding::Paused`]): no write
    /// of the app state is tried until [`Self::resume_app_state_saving`]
    /// – not by the job thread, and not by a flush either
    /// ([`Self::flush_persistence_now`], [`Self::flush_jobs`],
    /// [`Self::shutdown`] answer as with nothing to write): paused means
    /// paused. A write on its way ends as it ends – landed, the pause is
    /// over. The other jobs go on. Not kept across a restart. A saving
    /// that does not fail is left as it is. Answers the standing after it.
    pub fn pause_app_state_saving(&self) -> SaveStanding {
        self.persistence_state.lock().saving.pause();
        self.tell_save_changes();
        self.save().standing
    }

    /// Ends a pause: the failure stands as it was counted, and the write
    /// is tried at once (by the job thread, or whoever asks next).
    /// Answers the standing after it.
    pub fn resume_app_state_saving(&self) -> SaveStanding {
        let now = (self.clock)();
        self.persistence_state.lock().saving.resume(now);
        self.tell_save_changes();
        self.jobs.wake();
        self.save().standing
    }

    /// The user says the storage's trouble is solved: the saving is
    /// checked now, outside its paces, and the answer says at once
    /// whether it is. By standing:
    ///
    /// * [`SaveStanding::NotSaved`] – the write is tried now, before its
    ///   next try is due. Failed again: counted as a try, the next waits
    ///   its pace from this one. Landed: as below.
    /// * [`SaveStanding::StorageFull`] (also right after the write just
    ///   landed) – the spent reserve is tried to be made again now; made
    ///   or not, its next try waits the reserve's pace from this one.
    /// * [`SaveStanding::Sound`] – nothing is done: a change waiting for
    ///   its pace keeps it.
    /// * [`SaveStanding::Paused`] – nothing is done: paused means paused
    ///   ([`Self::resume_app_state_saving`] ends it).
    ///
    /// Waits for a run of the app state that runs. A changed standing is
    /// told to the listener too ([`Self::on_app_state_save_changed`]).
    /// Answers how the saving stands after it. A command asks the same in
    /// its outcome (`EventOutcome::check_app_state_saving()`).
    pub fn check_app_state_saving(&self) -> AppStateSave {
        self.app_state_check_now();
        self.save()
    }

    /// Writes the app state if its pace lets it and no run is on its way for it –
    /// what the job thread does by itself; for a shell that wants to ask.
    ///
    /// * `Ok(true)`  — the changed models were written.
    /// * `Ok(false)` — nothing was written: the state is clean, not due
    ///   yet, in a run already, at rest after a failed write, or its
    ///   saving is paused ([`Self::pause_app_state_saving`]).
    ///   [`Self::flush_persistence_now`] waits and writes instead.
    /// * `Err(_)`    — the write failed; the changes stay pending and are
    ///   written again after a rest.
    pub fn flush_pending_persistence(&self) -> Result<bool, A::Error> {
        self.app_state_run_if_free()
            .unwrap_or(Ok(false))
            .map_err(|error| A::Error::not_persisted(error.to_string(), "app_state".into()))
    }

    /// Write every pending change now, whatever the pace — for
    /// backgrounding and shutdown. Waits for a write that is running, then
    /// writes what is still pending; returns once it is on disk (`true`),
    /// or with nothing to write – or the saving paused
    /// ([`Self::pause_app_state_saving`]) – (`false`), or with the write's
    /// error (the changes stay pending, tried again by the tries' pace).
    /// A write the full storage refused lands on the store's reserve
    /// (`true`).
    pub fn flush_persistence_now(&self) -> Result<bool, A::Error> {
        self.app_state_run_now()
            .map_err(|error| A::Error::not_persisted(error.to_string(), "app_state".into()))
    }

    /// Execute a command and all it leads to before returning — the CLI's
    /// and the tests' entry (a shell that answers its caller as the change
    /// ends uses [`Self::call_command`] plus [`Self::process_outcome`]). What a
    /// step named for once its change is saved
    /// ([`FollowUp::OnceSaved`]) and is not saved yet is not waited for:
    /// it runs after the write, where the jobs run
    /// ([`Self::run_due_jobs`], [`Self::flush_jobs`], the job thread).
    /// `publisher` receives every step's flags as soon as its change is
    /// made. Returns the flags of all steps — or the
    /// first error: a failed follow-up does not stop the others, it only is
    /// what the call reports once everything ran.
    pub async fn process_event<E: Into<A::Event>>(
        &self,
        event: E,
        publisher: &impl ModelUpdatePublisher<A>,
    ) -> Result<Flags<A>, A::Error> {
        let (mut flags, follow_ups) = self
            .process_one_event(event.into(), publisher, None)
            .await?;
        let (mut follow_up_flags, errors) = self.drain_follow_ups(follow_ups, publisher);
        flags.append(&mut follow_up_flags);
        errors.into_iter().next().map_or(Ok(flags), Err)
    }

    /// The command's change only: its domain call under the model's lock,
    /// what it changed recorded and published. A shell answers its caller
    /// right after this; what the command asked for – its reads and
    /// actions, its follow-ups – is still to run, off the caller's way
    /// ([`Self::process_outcome`]).
    pub async fn change<E: Into<A::Event>>(
        &self,
        event: E,
        publisher: &impl ModelUpdatePublisher<A>,
    ) -> Result<Changed<A>, A::Error> {
        let (_, outcome, seen) = self.change_one(event.into(), publisher, None).await?;
        Ok(Changed(Some((outcome, seen))))
    }

    /// The outcome of a change processed: its calls, each as its kind
    /// promises, then its follow-ups – every one a published step – until
    /// all ran. For a thread of its own: nothing waits for it, no turn is
    /// held. Returns all flags and every error (an error never stops the
    /// rest).
    pub fn process_outcome<P: ModelUpdatePublisher<A>>(
        &self,
        changed: Changed<A>,
        publisher: &P,
    ) -> (Flags<A>, Vec<A::Error>) {
        let Some((mut outcome, seen)) = changed.0 else {
            return (Vec::new(), Vec::new());
        };
        match block_on(self.capabilities.run_calls(&mut outcome, &self.actions)) {
            Ok(follow_ups) => {
                self.drain_follow_ups(self.keep_once_saved(follow_ups, seen), publisher)
            }
            Err(error) => (Vec::new(), vec![error]),
        }
    }

    /// An event a shell emitted, received: numbered on its order key if its
    /// command is `#[ordered]` – its ticket number. Call it in the order the
    /// shell emits, on the shell's thread; the command may then be called on
    /// any thread ([`Self::call_command`]). The bytes of one:
    /// [`Runtime::receive_event`] – two functions, as a typed event is never
    /// refused and bytes may be.
    pub fn receive<E: Into<A::Event>>(&self, event: E) -> Received<A> {
        let event = event.into();
        let turn = event.ordered_on().map(|ordered| {
            self.shell_order
                .take_number(ordered.key, ordered.supersedable)
        });
        Received { event, turn }
    }

    /// A received event's command called – its change, as [`Self::change`]:
    /// an ordered one first waits for its turn – until the events of its
    /// order key received before it made their change – and gives the turn
    /// back as its own change ends, whatever its outcome: the turn never
    /// waits for a call. One superseded meanwhile (`#[ordered(…,
    /// superseded)]`, the same command received next on its key) is not
    /// called: no change, nothing to process, answered Ok.
    pub async fn call_command(
        &self,
        received: Received<A>,
        publisher: &impl ModelUpdatePublisher<A>,
    ) -> Result<Changed<A>, A::Error> {
        let Received { event, turn } = received;
        if let Some(turn) = &turn
            && turn.wait()
        {
            log::info!("[superseded] {event:?}");
            return Ok(Changed(None));
        }
        let changed = self.change(event, publisher).await;
        drop(turn);
        changed
    }

    /// Runs follow-ups the way the domain declared them, in order: an
    /// in-sequence follow-up — with its own follow-ups — finishes before
    /// the next starts; an in-parallel group runs all its events at once
    /// (each on its own scoped thread — capability calls block their
    /// thread) and the next starts once all of them finished; events for
    /// once a change is saved ([`FollowUp::OnceSaved`]) are kept until the
    /// write landed and not waited for. Effects inside
    /// one step stay in order — a step is one atomic unit. Every step
    /// publishes as it finishes. Returns all flags and every error (an error
    /// never stops the rest).
    pub fn drain_follow_ups<P: ModelUpdatePublisher<A>>(
        &self,
        follow_ups: Vec<FollowUp<A::Event>>,
        publisher: &P,
    ) -> (Flags<A>, Vec<A::Error>) {
        self.drain(follow_ups, publisher, None)
    }

    /// [`Self::drain_follow_ups`], every step as one of `run`: what a
    /// job run leads to runs in the run.
    pub(crate) fn drain<P: ModelUpdatePublisher<A>>(
        &self,
        follow_ups: Vec<FollowUp<A::Event>>,
        publisher: &P,
        run: Option<&JobRun>,
    ) -> (Flags<A>, Vec<A::Error>) {
        follow_ups
            .into_iter()
            .flat_map(|follow_up| self.groups_of(follow_up))
            .fold(
                (Vec::new(), Vec::new()),
                |(mut flags, mut errors), events| {
                    let (mut more, mut failed) = self.run_at_once(events, publisher, run);
                    flags.append(&mut more);
                    errors.append(&mut failed);
                    (flags, errors)
                },
            )
    }

    /// Runs the follow-ups a write released (`crate::once_saved`), the
    /// caller having begun ([`RuntimeShared::begin_once_saved`]): one
    /// after the other in the order named, each with all it leads to, in
    /// no job run – until none is left, or, unless `whatever_the_pause`,
    /// the jobs are paused. An error is logged where it happened and
    /// stops nothing. Whether any ran.
    pub(crate) fn run_released_once_saved<P: ModelUpdatePublisher<A>>(
        &self,
        publisher: &P,
        whatever_the_pause: bool,
    ) -> bool {
        /// Ends the runner however the running ends.
        struct Ends<'runtime, A: Core, C: CoreCapabilities<A>>(&'runtime RuntimeShared<A, C>);
        impl<A: Core, C: CoreCapabilities<A>> Drop for Ends<'_, A, C> {
            fn drop(&mut self) {
                self.0.end_once_saved();
            }
        }
        let _ends = Ends(&self.shared);
        let mut ran = false;
        while whatever_the_pause || !self.jobs.paused() {
            let Some(event) = self.persistence_state.lock().once_saved.next() else {
                break;
            };
            ran = true;
            let (_flags, _logged) = self.run_at_once(vec![event], publisher, None);
        }
        ran
    }

    /// Runs the follow-ups whose step's change is saved, on the caller's
    /// thread, after a runner that is at them
    /// ([`Self::run_released_once_saved`]). Whether any ran.
    pub(crate) fn run_once_saved<P: ModelUpdatePublisher<A>>(
        &self,
        publisher: &P,
        whatever_the_pause: bool,
    ) -> bool {
        self.begin_once_saved(true) && self.run_released_once_saved(publisher, whatever_the_pause)
    }

    /// Runs `events` at the same time, each on a fresh scoped thread (one
    /// alone too: the caller may itself run inside an executor, and
    /// executors do not nest), and waits for all of them.
    fn run_at_once<P: ModelUpdatePublisher<A>>(
        &self,
        events: Vec<A::Event>,
        publisher: &P,
        run: Option<&JobRun>,
    ) -> (Flags<A>, Vec<A::Error>) {
        let depth = current_depth();
        std::thread::scope(|scope| {
            let handles: Vec<_> = events
                .into_iter()
                .map(|event| {
                    scope.spawn(move || {
                        within_depth(depth, || self.run_chain(event, publisher, run))
                    })
                })
                .collect();
            handles.into_iter().fold(
                (Vec::new(), Vec::new()),
                |(mut flags, mut errors), handle| {
                    match handle.join() {
                        Ok((mut chain_flags, mut chain_errors)) => {
                            flags.append(&mut chain_flags);
                            errors.append(&mut chain_errors);
                        }
                        // Outside the domain call (that one is caught in
                        // `process_one_event`): an effect's dispatch or the
                        // publisher. No model lock is held there; the
                        // recovery runs anyway, it costs nothing when
                        // nothing is poisoned.
                        Err(payload) => {
                            let message = panic_message(payload.as_ref());
                            log::error!("a follow-up's thread panicked: {message}");
                            let recovered = self.recover_poisoned_models();
                            if !recovered.is_empty() {
                                let _ = block_on(publisher.publish(&recovered));
                            }
                            errors.push(A::Error::step_panicked(message));
                        }
                    }
                    (flags, errors)
                },
            )
        })
    }

    /// One follow-up and, after it, its own follow-ups. A chain of single
    /// in-sequence steps — a loop that re-arms itself step after step —
    /// runs as a loop here, not as a recursion: its length is unbounded.
    /// Only a step with several follow-ups, or a parallel group, goes
    /// through [`Self::drain_follow_ups`] (and its threads).
    pub(crate) fn run_chain<P: ModelUpdatePublisher<A>>(
        &self,
        event: A::Event,
        publisher: &P,
        run: Option<&JobRun>,
    ) -> (Flags<A>, Vec<A::Error>) {
        let (_, flags, errors) = self.run_asked(event, publisher, run);
        (flags, errors)
    }

    /// [`Self::run_chain`], which also answers whether `event`'s own
    /// outcome named a step ([`CoreOutcome::names_a_step`]) – what a job
    /// run ends on. A command that failed named none.
    pub(crate) fn run_asked<P: ModelUpdatePublisher<A>>(
        &self,
        event: A::Event,
        publisher: &P,
        run: Option<&JobRun>,
    ) -> (bool, Flags<A>, Vec<A::Error>) {
        let mut named = None;
        let mut flags = Vec::new();
        let mut errors = Vec::new();
        let mut next = Some(event);
        while let Some(event) = next.take() {
            let step = block_on(self.process_one_asked(event, publisher, run));
            match step {
                Ok((step_named, (mut step_flags, follow_ups))) => {
                    named.get_or_insert(step_named);
                    flags.append(&mut step_flags);
                    let (continued, rest) = chain_next(follow_ups);
                    next = continued;
                    if !rest.is_empty() {
                        let (mut more, mut failed) = self.drain(rest, publisher, run);
                        flags.append(&mut more);
                        errors.append(&mut failed);
                    }
                }
                Err(error) => {
                    named.get_or_insert(false);
                    log::warn!("follow-up failed: {error:?}");
                    errors.push(error);
                }
            }
        }
        (named.unwrap_or(false), flags, errors)
    }

    /// Report the start fact: `event` is the start's command – an
    /// `#[internal]` command of the model the start concerns most, which
    /// names the other models' as its follow-ups. It runs with all it leads
    /// to, one published step each ([`Self::process_event`]). Once: it
    /// takes the [`AppStart`] the activation made, whatever the command
    /// answers.
    pub async fn report_start<E: Into<A::Event>>(
        &self,
        app_start: AppStart,
        event: E,
        publisher: &impl ModelUpdatePublisher<A>,
    ) -> Result<Flags<A>, A::Error> {
        let AppStart(()) = app_start;
        self.process_event(event, publisher).await
    }

    /// The app's plan for the models a panicking step poisoned: the runtime
    /// reloads them from the database – what was not written is lost, and
    /// every ephemeral field is back at `Default`, as at a start – then
    /// asks `plan` for the commands that put back what the start would have
    /// (re-probe a capability, read the files again, …) – each a command
    /// of a reloaded model – and runs them in order, each with all it leads
    /// to ([`Self::process_event`]), published through `publisher`. One
    /// that fails is logged; the next still runs.
    ///
    /// The plan runs on a thread of the runtime's, off the step that
    /// panicked – no turn of an ordered group and no model lock waits for
    /// it. Models reloaded meanwhile join the next plan; a model reloaded
    /// again while its own recovery runs is not planned again (logged), so
    /// a plan whose command panics does not loop. Set once, after
    /// activation; without it a reload is the whole recovery, as before.
    pub fn on_models_recovered<P>(
        self: &Arc<Self>,
        plan: impl Fn(&[A::ModelKind]) -> Vec<A::Event> + Send + Sync + 'static,
        publisher: P,
    ) where
        A: 'static,
        C: 'static,
        P: ModelUpdatePublisher<A> + Send + Sync + 'static,
    {
        let runtime = Arc::downgrade(self);
        let plan: RecoveryPlan<A> = Arc::new(plan);
        let publisher = Arc::new(publisher);
        let start_planning = move || {
            let (runtime, plan, publisher) = (runtime.clone(), plan.clone(), publisher.clone());
            let spawned = std::thread::Builder::new()
                .name("amboss-recovery".into())
                .spawn(move || {
                    if let Some(runtime) = runtime.upgrade() {
                        runtime.run_recovery_plans(&plan, publisher.as_ref());
                    }
                });
            if let Err(error) = spawned {
                log::error!("recovery: the planning thread did not start: {error}");
            }
        };
        if !self.recovery.plan_with(Box::new(start_planning)) {
            log::warn!("on_models_recovered: a recovery plan is set already, this one is ignored");
        }
    }

    /// Runs the app's plan for the models reloaded, until none is left.
    fn run_recovery_plans(&self, plan: &RecoveryPlan<A>, publisher: &impl ModelUpdatePublisher<A>) {
        let mut planned = HashSet::new();
        while let Some(reloaded) = self.recovery.next(&mut planned) {
            log::info!("recovery: planning for {reloaded:?}");
            for event in plan(&reloaded) {
                if let Err(error) = block_on(self.process_event(event, publisher)) {
                    log::error!("recovery: a command for {reloaded:?} failed: {error:?}");
                }
            }
        }
    }

    /// A fact (the app came back, the platforms observed something) is a
    /// command of the model it concerns: [`Self::process_event`] runs it
    /// with all it leads to. This runs it for a caller that must not be
    /// held by what it leads to (the platform event worker): the command's own
    /// step, then its follow-ups as steps in the declared order – an
    /// in-parallel group at once –, each published; what those follow-ups
    /// schedule is handed back unrun (the worker detaches it, so a step
    /// that re-arms itself does not hold the worker). The command's error,
    /// or a follow-up's, ends the fact with it.
    pub async fn run_fact<E: Into<A::Event>>(
        &self,
        event: E,
        publisher: &impl ModelUpdatePublisher<A>,
    ) -> Result<StepsAndScheduled<A>, A::Error> {
        let (mut flags, follow_ups) = self
            .process_one_event(event.into(), publisher, None)
            .await?;
        let mut scheduled = Vec::new();
        for events in follow_ups
            .into_iter()
            .flat_map(|follow_up| self.groups_of(follow_up))
        {
            let (mut step_flags, mut step_follow_ups) =
                self.run_steps_at_once(events, publisher)?;
            flags.append(&mut step_flags);
            scheduled.append(&mut step_follow_ups);
        }
        Ok((flags, scheduled))
    }

    /// Runs `events` at the same time (as [`Self::run_at_once`]), each as
    /// one published step, and collects what they schedule instead of
    /// running it.
    fn run_steps_at_once<P: ModelUpdatePublisher<A>>(
        &self,
        events: Vec<A::Event>,
        publisher: &P,
    ) -> Result<StepsAndScheduled<A>, A::Error> {
        let depth = current_depth();
        std::thread::scope(|scope| {
            let handles: Vec<_> = events
                .into_iter()
                .map(|event| {
                    scope.spawn(move || {
                        within_depth(depth, || {
                            block_on(self.process_one_event(event, publisher, None))
                        })
                    })
                })
                .collect();
            handles.into_iter().try_fold(
                (Vec::new(), Vec::new()),
                |(mut flags, mut scheduled), handle| {
                    let (mut step_flags, mut step_follow_ups) = match handle.join() {
                        Ok(step) => step?,
                        Err(payload) => {
                            let message = panic_message(payload.as_ref());
                            log::error!("a fact's step thread panicked: {message}");
                            let recovered = self.recover_poisoned_models();
                            if !recovered.is_empty() {
                                let _ = block_on(publisher.publish(&recovered));
                            }
                            return Err(A::Error::step_panicked(message));
                        }
                    };
                    flags.append(&mut step_flags);
                    scheduled.append(&mut step_follow_ups);
                    Ok((flags, scheduled))
                },
            )
        })
    }

    /// One step: its change ([`Self::change_one`]), then the calls it asked
    /// for. Returns the change's flags – published already – and the
    /// follow-ups the calls' results scheduled.
    async fn process_one_event(
        &self,
        event: A::Event,
        publisher: &impl ModelUpdatePublisher<A>,
        run: Option<&JobRun>,
    ) -> Result<StepsAndScheduled<A>, A::Error> {
        self.process_one_asked(event, publisher, run)
            .await
            .map(|(_, step)| step)
    }

    /// [`Self::process_one_event`], with whether the change's outcome named
    /// a step ([`CoreOutcome::names_a_step`]) – read before its calls run.
    async fn process_one_asked(
        &self,
        event: A::Event,
        publisher: &impl ModelUpdatePublisher<A>,
        run: Option<&JobRun>,
    ) -> Result<(bool, StepsAndScheduled<A>), A::Error> {
        let (flags, mut outcome, seen) = self.change_one(event, publisher, run).await?;
        let named = outcome.names_a_step();
        let follow_ups = self
            .capabilities
            .run_calls(&mut outcome, &self.actions)
            .await?;
        Ok((named, (flags, self.keep_once_saved(follow_ups, seen))))
    }

    /// One change: the event's domain call – its own model-lock window –,
    /// what it changed recorded for the app state's job (which writes it
    /// at its pace — the change does not wait for the disk) and published.
    /// The calls the command asked for are in the outcome, unrun: no call
    /// runs before the change is told.
    ///
    /// A panic inside the domain call — the part that holds model write
    /// locks — is caught: the models it poisoned are reloaded from the
    /// database and published, and the step reports a panic
    /// ([`CoreError::step_panicked`]). A step that met a model still
    /// poisoned ([`CoreError::is_model_recovering`]) runs the same,
    /// idempotent recovery.
    async fn change_one(
        &self,
        event: A::Event,
        publisher: &impl ModelUpdatePublisher<A>,
        run: Option<&JobRun>,
    ) -> Result<(Flags<A>, A::Outcome, Reloads), A::Error> {
        let step = CappedDebug(&event).to_string();
        debug!("processing event {step}");
        // Read before the change: a model reloaded from here on may have
        // lost it, and what the step names for once it is saved with it.
        let seen = self.reloads();
        // The duration spans the model-lock wait inside `process`: a
        // change the UI waits behind shows here.
        let started = Instant::now();
        let processed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            JobRun::during(run, || {
                self.capabilities.process_event(event, &self.app_state)
            })
        }));
        let failure = match processed {
            Ok(Ok(outcome)) => Ok(outcome),
            Ok(Err(error)) if error.is_model_recovering() => Err(error),
            Ok(Err(error)) => return Err(error),
            Err(payload) => {
                let message = panic_message(payload.as_ref());
                log::error!("a step panicked: {message}");
                Err(A::Error::step_panicked(message))
            }
        };
        let mut outcome = match failure {
            Ok(outcome) => outcome,
            Err(error) => {
                let recovered = self.recover_poisoned_models();
                if !recovered.is_empty() {
                    publisher.publish(&recovered).await?;
                }
                return Err(error);
            }
        };
        log::info!("[change] {step} took {:?}", started.elapsed());
        let updated_models_flag = outcome.take_updated_models();
        debug!(" updated models flag is {:#?}.", updated_models_flag);
        self.record_state_change(&updated_models_flag);
        // After the change is recorded: a check's try writes it too.
        self.carry_out_saving_requests(&outcome.take_saving_requests());
        // The watchers the change fires, one deeper than the firing whose
        // chain this step is (`crate::watching`).
        let watchers = A::Event::watchers_of(&updated_models_flag);
        if !watchers.is_empty() {
            self.watching.lock().note(watchers, current_depth() + 1);
        }
        // After every change the job thread asks again: what the models
        // name as due, and by when, is read from their state – also from
        // state no flag reports (a read stamped, a hold tried again) – and
        // which watchers wait for their firing.
        self.jobs.wake();
        publisher.publish(&updated_models_flag).await?;
        self.publish_owed_standing(publisher).await?;
        Ok((updated_models_flag, outcome, seen))
    }

    /// Process a query against the state. A query that met a poisoned
    /// model triggers its recovery (the caller asks again).
    pub fn process_query<Q: Into<A::Query>>(&self, query: Q) -> Result<A::QueryOutcome, A::Error> {
        let answer = self
            .capabilities
            .process_query(query.into(), &self.app_state);
        if let Err(error) = &answer
            && error.is_model_recovering()
        {
            self.recover_poisoned_models();
        }
        answer
    }

    /// Reloads every model a panicking step poisoned from the database
    /// (see [`CoreState::recover_poisoned_models`]); returns their flags for
    /// publishing. The healthy models' pending changes are flushed first,
    /// so the database is as fresh as it gets — the poisoned models lose
    /// their unpersisted changes (≤ `PERSISTENCE_PACE.latest`; while the
    /// write fails or its saving is paused: everything since), as on a
    /// process kill. Never fails: a recovery that cannot reach the database is
    /// logged, and the next step that meets the model tries again.
    pub(crate) fn recover_poisoned_models(&self) -> Flags<A> {
        if let Err(error) = self.app_state_run_now() {
            log::error!("recovery: flushing the healthy models failed: {error}");
        }
        let Some(mut persistence) = self
            .capabilities
            .persistence()
            .try_write_for(TRY_UNLOCK_TIMEOUT)
        else {
            log::error!("recovery: the persistence lock is not available");
            return Vec::new();
        };
        match persistence.with_transaction(|tx| self.app_state.recover_poisoned_models(tx)) {
            Ok(recovered) => {
                if !recovered.is_empty() {
                    log::error!("recovery: reloaded {recovered:?} from the database");
                    // Under the store's lock: no write lands between the
                    // reload and this, releasing what the reload lost.
                    self.persistence_state.lock().once_saved.lost_unsaved();
                    // Their values kept in files wait for them again.
                    self.files.lock().reloaded();
                    self.jobs.wake();
                    self.recovery
                        .note(recovered.iter().filter_map(CoreFlag::containing_model));
                }
                recovered
            }
            Err(error) => {
                log::error!("recovery: reloading the poisoned models failed: {error}");
                Vec::new()
            }
        }
    }

    /// Writes every pending change before it returns
    /// ([`Self::flush_persistence_now`]). The runtime stays usable — an app
    /// may come back after it — and the app state keeps being written
    /// until the runtime is dropped.
    pub fn shutdown(&self) -> Result<(), A::Error> {
        debug!("Shutdown. Triggering persisting.");
        let _persisted = self.flush_persistence_now()?;
        Ok(())
    }
}

/// What a step's follow-ups mean for the chain running it: exactly one
/// in-sequence follow-up continues the chain in place; anything else is
/// drained as declared (see [`Runtime::drain_follow_ups`]).
fn chain_next<E>(follow_ups: Vec<FollowUp<E>>) -> (Option<E>, Vec<FollowUp<E>>) {
    let mut follow_ups = follow_ups.into_iter();
    match (follow_ups.next(), follow_ups.next()) {
        (Some(FollowUp::InSequence(only)), None) => (Some(only), Vec::new()),
        (first, second) => (
            None,
            first.into_iter().chain(second).chain(follow_ups).collect(),
        ),
    }
}

/// Now on the system's wall clock, epoch milliseconds: the time a user
/// reads – it goes on while the device sleeps, an [`Instant`] does not.
fn wall_clock_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

/// The message a panic carried (`panic!` with a literal or a format).
pub(crate) fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

/// Drives `future` to completion on the current thread: parks until woken.
/// Deliberately no executor of a library: `futures::executor::block_on`
/// refuses to run inside another executor, and capabilities call it inside
/// a step — a library executor's panic in a step that holds a model's write
/// lock poisons the model.
pub fn block_on<F: Future>(future: F) -> F::Output {
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    struct ThreadWaker(std::thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// At most this many bytes of an event's debug form reach the log.
const EVENT_LOG_MAX_BYTES: usize = 300;

/// An event's debug form cut at [`EVENT_LOG_MAX_BYTES`]: an event can carry
/// a file's bytes, and those printed one number a line make a log line of
/// hundreds of megabytes — on a small phone the allocation fails and the
/// app aborts. The writer refuses what is past the cap, which stops the
/// formatting there.
struct CappedDebug<'a, T: std::fmt::Debug>(&'a T);

impl<T: std::fmt::Debug> std::fmt::Display for CappedDebug<'_, T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct Capped<'w, 'f> {
            out: &'w mut std::fmt::Formatter<'f>,
            left: usize,
        }
        impl std::fmt::Write for Capped<'_, '_> {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                let fits = text.len() <= self.left;
                let end = if fits {
                    text.len()
                } else {
                    (0..=self.left)
                        .rev()
                        .find(|&end| text.is_char_boundary(end))
                        .unwrap_or(0)
                };
                self.out.write_str(&text[..end])?;
                self.left -= end;
                if fits {
                    Ok(())
                } else {
                    self.left = 0;
                    Err(std::fmt::Error)
                }
            }
        }
        let mut capped = Capped {
            out: formatter,
            left: EVENT_LOG_MAX_BYTES,
        };
        let written = std::fmt::write(&mut capped, format_args!("{:?}", self.0));
        let cut = capped.left == 0;
        match written {
            Err(_) if cut => formatter.write_str("…"),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use amboss_core::FollowUp;

    use super::{CappedDebug, EVENT_LOG_MAX_BYTES, block_on, chain_next};

    // Scenario: an event carrying 4 MB of received bytes is logged — the
    // line stays short instead of the bytes' hundred megabytes; a small
    // event is logged whole.
    #[test]
    fn a_logged_event_is_cut_short() {
        let bytes = vec![7u8; 4 * 1024 * 1024];
        let line = CappedDebug(&bytes).to_string();
        assert!(line.len() <= EVENT_LOG_MAX_BYTES + '…'.len_utf8());
        assert!(line.ends_with('…'));
        assert_eq!(CappedDebug(&[1u8, 2]).to_string(), "[1, 2]");
    }

    // Scenario: a loop re-arms itself for as long as it runs — one
    // in-sequence follow-up per step, thousands of steps. The chain
    // continues in place (a loop), so its length never grows the stack;
    // a step with several follow-ups, or a parallel group, is drained as
    // declared instead.
    #[test]
    fn a_single_in_sequence_follow_up_continues_the_chain_in_place() {
        let (next, rest) = chain_next(vec![FollowUp::InSequence(1)]);
        assert_eq!(next, Some(1));
        assert!(rest.is_empty());

        let (next, rest) = chain_next(Vec::<FollowUp<u8>>::new());
        assert!(next.is_none());
        assert!(rest.is_empty());

        let (next, rest) = chain_next(vec![FollowUp::InSequence(1), FollowUp::InSequence(2)]);
        assert!(next.is_none());
        assert_eq!(
            rest.len(),
            2,
            "several follow-ups keep their declared order"
        );

        let (next, rest) = chain_next(vec![FollowUp::InParallel(vec![1, 2])]);
        assert!(next.is_none());
        assert!(matches!(rest.as_slice(), [FollowUp::InParallel(group)] if group.len() == 2));
    }

    // Scenario: a step calls a capability that itself runs
    // `futures::executor::block_on`. The library executor refuses to nest;
    // the runtime's own `block_on` lets the inner one run.
    #[test]
    fn a_step_may_run_a_library_executor_inside() {
        let delivered = block_on(async { futures_executor::block_on(async { true }) });
        assert!(delivered);
    }

    // The library executor nested in itself — what the runtime must not do.
    #[test]
    #[should_panic]
    fn the_library_executor_does_not_nest() {
        futures_executor::block_on(async { futures_executor::block_on(async {}) });
    }
}
