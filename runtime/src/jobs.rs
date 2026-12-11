//! The jobs: after every change the runtime asks the models what is
//! due and by when (`CoreCapabilities::jobs_due`), and starts a run
//! for each thing that is due and has none running – never two runs for
//! one thing, different things at the same time, each on a thread of its
//! own. A run is its command (`#[job_run]`) asked until it names no
//! step: read, merge, write, record. When it ended the models are asked
//! again – a change made meanwhile is in the model, so the thing is named
//! once more.
//!
//! The run's command names one step – a call, with the command that
//! records its result and names nothing –, and when all that step led to
//! has run the runtime asks the command again, the same event on the
//! model as it is then, until its outcome names no step. The command
//! alone chooses what comes next; a change made during the run is in the
//! model at the next asking. It is one run in the book, whatever its
//! steps: one of the thing's runs a second, not looked at by a pause
//! before it ended. A step's error or panic ends it, failed; so do
//! [`STEPS_A_RUN`] askings that each named a step
//! ([`CoreError::run_without_end`]).
//!
//! The first job is the runtime's own: the **app state** in its store
//! ([`JobKey::app_state`]) – one thing, one run of one write (a
//! transaction over the changed models), paced as any thing, in the same
//! book: due, in a run, at rest, flushed and paused as the others.
//!
//! Who starts the runs:
//!
//! - the **job thread** ([`Runtime::start_jobs`]): every thing when it is
//!   due – the models' things on the app's clock, the app state on the
//!   runtime's –, each run on a thread of its own;
//! - **[`Runtime::run_due_jobs`]**: what is due now, on the caller's
//!   thread, one run after the other – a test, a CLI, a shell without the
//!   thread;
//! - **[`Runtime::flush_jobs`]**: everything named, whatever its time –
//!   backgrounding, shutdown.
//!
//! Whoever starts the runs also runs the **follow-ups a write released**
//! – those a step named for once its change is saved
//! (`amboss_core::FollowUp::OnceSaved`, `crate::once_saved`): the job
//! thread on a thread of their own, the other two on the caller's, after
//! the app state's write. They are no job: one after the other in the
//! order named, in no run.
//!
//! **No job spins.** Whatever the models answer, a thing gets at most
//! [`RUNS_A_SECOND`] runs started within a second, and after a run
//! that failed or panicked none for a second ([`RUN_REST`]). A thing that
//! names itself due at once after each run (a rename first, then the
//! delete) gets its next run at once – three times –, then at that rate.
//!
//! The floor counts on the clock the thing is due on: a model's things on
//! the app's clock – the one [`Runtime::start_jobs`] reads, the `now_ms`
//! [`Runtime::run_due_jobs`] is given –, the app state on the runtime's
//! own. A harness that moves its clock a second on passes the rest without
//! sleeping; on the device the app's clock is the time. A clock set back
//! shortens the floor to at most a second from the new time, never more.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use amboss_core::{Core, CoreCapabilities, CoreError, JobAsk, JobKey, JobRun, Watcher};
use amboss_persistence::PersistenceError;
use parking_lot::{Condvar, Mutex};

use crate::executor::{ModelUpdatePublisher, Runtime, RuntimeClock, block_on, panic_message};
use crate::watching::within_depth;

/// How long a thing rests after a run of it failed or panicked, and the
/// window [`RUNS_A_SECOND`] counts in – whatever the model answers: a check
/// that names a thing as due at once, again and again, must not
/// spin. When to try again is the model's to say (a later due time); this
/// is only the floor.
pub const RUN_REST: Duration = Duration::from_secs(1);

/// How many runs of one thing may start within [`RUN_REST`].
pub const RUNS_A_SECOND: usize = 3;

/// [`RUN_REST`] on the floor's clocks, in milliseconds.
const RUN_REST_MS: i64 = 1_000;

/// How often a flush, and a run of the due jobs, gives one thing a run:
/// a run may leave its thing due once more (a change during it, a second
/// step of its work).
const RUNS_A_CALL: usize = 3;

/// How often a run asks its command: one whose command still names a
/// step then is ended as failed
/// ([`CoreError::run_without_end`]) – a command that never names nothing
/// must not hold its thing's run for ever. A guess: several times the
/// steps of the longest run known.
///
/// The same bound guards the watchers' firings (`crate::watching`): a
/// firing fired by a step of a chain of this many firings, each fired by
/// the one before, is not run – only a cycle makes a chain that long.
pub const STEPS_A_RUN: usize = 32;

/// The runs in flight, the things at rest, and what wakes the job
/// thread.
pub(crate) struct JobBook {
    state: Mutex<JobState>,
    changed: Condvar,
    /// The app's clock, which a model's things are due on.
    app_clock: Mutex<AppClock>,
    /// The runtime's own clock, which the app state is due on: the time
    /// since the book was made.
    runtime_clock: RuntimeClock,
    made_at: Instant,
}

impl Default for JobBook {
    fn default() -> Self {
        Self::on_clock(Arc::new(Instant::now))
    }
}

/// Where the book reads the app's clock, epoch milliseconds.
enum AppClock {
    /// Neither the job thread nor a run of the due jobs told it yet: the
    /// system's time.
    Wall,
    /// The `now_ms` the last [`Runtime::run_due_jobs`] was given.
    Told(i64),
    /// The clock [`Runtime::start_jobs`] reads.
    Read(Box<dyn Fn() -> i64 + Send>),
}

#[derive(Default)]
struct JobState {
    in_run: HashSet<JobKey>,
    /// The things resting after a failed run, until when – on the thing's
    /// clock ([`JobBook::now_of`]).
    resting: HashMap<JobKey, i64>,
    /// When each thing's last runs started, within [`RUN_REST`], on the
    /// thing's clock.
    started: HashMap<JobKey, VecDeque<i64>>,
    /// How many runs ended, and the count at a thing's last end – what
    /// tells an asking older than that run ([`Asking`]). Kept only while
    /// an asking older than that end is open (`askings`: their marks, and
    /// how many of each).
    ends: u64,
    ended: HashMap<JobKey, u64>,
    askings: BTreeMap<u64, usize>,
    paused: bool,
    stopped: bool,
    /// Raised by everything the thread must look again for: a change, a
    /// run's end, a resume, the clock moved.
    news: u64,
}

/// Whether a run that started at `start` counts at `now` – within the
/// last [`RUN_REST`]. One after `now` (the clock set back) counts no more.
fn is_recent(start: i64, now: i64) -> bool {
    start <= now && now.saturating_sub(start) < RUN_REST_MS
}

impl JobState {
    /// Notes a run of `key` starting at `now`; forgets the starts that do
    /// not count any more.
    fn note_start(&mut self, key: JobKey, now: i64) {
        self.started.retain(|_, starts| {
            starts.retain(|start| is_recent(*start, now));
            !starts.is_empty()
        });
        self.started.entry(key).or_default().push_back(now);
    }

    /// Forgets the ends no open asking is older than: no answer still to
    /// come can be stale by them.
    fn forget_old_ends(&mut self) {
        match self.askings.keys().next().copied() {
            Some(oldest) => self.ended.retain(|_, end| *end > oldest),
            None => self.ended.clear(),
        }
    }
}

/// The moment the models were asked what is due
/// ([`JobBook::asking`], taken before they are asked): an answer naming a
/// thing is older than every run of it that ended since – that run may
/// have synced the thing, or found that it never will be. Open until
/// dropped: the book keeps the ends it may still be shown.
struct Asking<'book> {
    book: &'book JobBook,
    mark: u64,
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let mut state = self.book.state.lock();
        if let Some(open) = state.askings.get_mut(&self.mark) {
            *open -= 1;
            if *open == 0 {
                state.askings.remove(&self.mark);
            }
        }
        state.forget_old_ends();
    }
}

/// Whether a run may start for a thing.
enum Begin {
    Started,
    /// A run of it ended since the models named it: they are asked again
    /// before it gets another.
    Stale,
    /// A run is on its way for it: its end wakes the thread.
    InRun,
    /// Its last run failed, or it had its runs for this second: not
    /// for so long on its clock.
    Resting(Duration),
}

/// How long from `now` until `until`, on the same clock.
fn wait_until(until: i64, now: i64) -> Duration {
    Duration::from_millis(u64::try_from(until.saturating_sub(now)).unwrap_or(0))
}

impl JobBook {
    /// A book whose own things – the app state – are due on
    /// `runtime_clock`.
    pub(crate) fn on_clock(runtime_clock: RuntimeClock) -> Self {
        Self {
            state: Mutex::default(),
            changed: Condvar::new(),
            app_clock: Mutex::new(AppClock::Wall),
            made_at: runtime_clock(),
            runtime_clock,
        }
    }

    /// From now on the app's clock is what `read` reads (the job thread's).
    fn read_app_clock(&self, read: Box<dyn Fn() -> i64 + Send>) {
        *self.app_clock.lock() = AppClock::Read(read);
    }

    /// The app's clock shows `now_ms` (a run of the due jobs), unless the
    /// job thread reads it itself.
    fn tell_app_clock(&self, now_ms: i64) {
        let mut clock = self.app_clock.lock();
        if !matches!(*clock, AppClock::Read(_)) {
            *clock = AppClock::Told(now_ms);
        }
    }

    /// Now on the app's clock, epoch milliseconds.
    fn app_now(&self) -> i64 {
        match &*self.app_clock.lock() {
            AppClock::Read(read) => read(),
            AppClock::Told(now_ms) => *now_ms,
            AppClock::Wall => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| {
                    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
                }),
        }
    }

    /// Now on the clock `key` is due on: the runtime's for the app state,
    /// the app's for a model's thing.
    fn now_of(&self, key: JobKey) -> i64 {
        if key == JobKey::app_state() {
            let since = (self.runtime_clock)().saturating_duration_since(self.made_at);
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        } else {
            self.app_now()
        }
    }

    /// Something changed: the job thread asks the models again.
    pub(crate) fn wake(&self) {
        self.state.lock().news += 1;
        self.changed.notify_all();
    }

    pub(crate) fn stop(&self) {
        self.state.lock().stopped = true;
        self.changed.notify_all();
    }

    fn set_paused(&self, paused: bool) {
        let mut state = self.state.lock();
        state.paused = paused;
        state.news += 1;
        drop(state);
        self.changed.notify_all();
    }

    pub(crate) fn paused(&self) -> bool {
        self.state.lock().paused
    }

    /// Now, before the models are asked what is due: what
    /// [`Self::begin_asked`] is shown with their answer.
    fn asking(&self) -> Asking<'_> {
        let mut state = self.state.lock();
        let mark = state.ends;
        *state.askings.entry(mark).or_default() += 1;
        Asking { book: self, mark }
    }

    /// [`Self::begin_asked`] for a thing no model was asked about – the
    /// app state, which its run reads itself.
    fn begin(&self, key: JobKey) -> Begin {
        let asked = self.asking();
        self.begin_asked(key, &asked)
    }

    /// Takes `key`'s run, if none runs, none of it ended since the models
    /// named it (`asked`), it does not rest and it had fewer than
    /// [`RUNS_A_SECOND`] within the last [`RUN_REST`] – on its clock.
    fn begin_asked(&self, key: JobKey, asked: &Asking) -> Begin {
        let now = self.now_of(key);
        let mut state = self.state.lock();
        if state.in_run.contains(&key) {
            return Begin::InRun;
        }
        if state.ended.get(&key).is_some_and(|end| *end > asked.mark) {
            return Begin::Stale;
        }
        if let Some(until) = state.resting.get(&key).copied() {
            if until > now {
                // A clock set back rests a second from its new time at most.
                let until = until.min(now.saturating_add(RUN_REST_MS));
                state.resting.insert(key, until);
                return Begin::Resting(wait_until(until, now));
            }
            state.resting.remove(&key);
        }
        let free_again = state.started.get(&key).and_then(|starts| {
            let mut recent = starts
                .iter()
                .copied()
                .filter(|start| is_recent(*start, now));
            let oldest = recent.next()?;
            (recent.count() + 1 >= RUNS_A_SECOND).then(|| oldest.saturating_add(RUN_REST_MS))
        });
        if let Some(until) = free_again {
            return Begin::Resting(wait_until(until, now));
        }
        state.note_start(key, now);
        state.in_run.insert(key);
        Begin::Started
    }

    /// Takes `key`'s run once the one running for it ended – a flush's:
    /// it waits out neither a rest nor the runs of this second.
    fn begin_after_running(&self, key: JobKey) {
        let now = self.now_of(key);
        let mut state = self.state.lock();
        while state.in_run.contains(&key) {
            self.changed.wait(&mut state);
        }
        state.resting.remove(&key);
        state.note_start(key, now);
        state.in_run.insert(key);
    }

    /// [`Self::begin_after_running`] for a thing the models named
    /// (`asked`); false, and no run taken: a run of it ended since – the
    /// one waited for –, the models are asked again first.
    fn begin_after_running_asked(&self, key: JobKey, asked: &Asking) -> bool {
        let now = self.now_of(key);
        let mut state = self.state.lock();
        while state.in_run.contains(&key) {
            self.changed.wait(&mut state);
        }
        if state.ended.get(&key).is_some_and(|end| *end > asked.mark) {
            return false;
        }
        state.resting.remove(&key);
        state.note_start(key, now);
        state.in_run.insert(key);
        true
    }

    fn end(&self, key: JobKey, failed: bool) {
        let now = self.now_of(key);
        let mut state = self.state.lock();
        state.in_run.remove(&key);
        state.ends += 1;
        let ends = state.ends;
        state.ended.insert(key, ends);
        state.forget_old_ends();
        if failed {
            state.resting.insert(key, now.saturating_add(RUN_REST_MS));
        }
        state.news += 1;
        drop(state);
        self.changed.notify_all();
    }
}

/// A thing's run while it runs: given back when dropped – also when the
/// run panicked, then as failed.
struct InRun<'book> {
    book: &'book JobBook,
    key: JobKey,
    failed: bool,
}

impl<'book> InRun<'book> {
    /// A run the caller took (`begin`, `begin_after_running`): failed
    /// until it says otherwise.
    fn taken(book: &'book JobBook, key: JobKey) -> Self {
        Self {
            book,
            key,
            failed: true,
        }
    }
}

impl Drop for InRun<'_> {
    fn drop(&mut self) {
        self.book.end(self.key, self.failed);
    }
}

/// A thing a run is for: one a model named, a watcher's firing, or the
/// runtime's own – the app state's write, the read of its files.
enum Thing<Event> {
    Named(JobAsk<Event>),
    Firing(Watcher<Event>),
    AppState,
    AppFiles,
}

impl<Event> Thing<Event> {
    fn key(&self) -> JobKey {
        match self {
            Thing::Named(ask) => ask.key,
            Thing::Firing(watcher) => firing_key(watcher),
            Thing::AppState => JobKey::app_state(),
            Thing::AppFiles => JobKey::app_files(),
        }
    }
}

/// A watcher's firings in the book: one thing per watcher, by its name –
/// `<Model>::<command>`, which no job's name can be.
fn firing_key<Event>(watcher: &Watcher<Event>) -> JobKey {
    JobKey::by_id(watcher.name, &())
}

/// What [`Runtime::run_due_jobs`] did.
pub struct JobsRan<A: Core> {
    /// Every run that ran, in order – a thing more than once when its
    /// run left it due again.
    pub runs: Vec<JobKey>,
    /// The runs among them that ended with errors or panicked, with what
    /// they reported.
    pub failed: Vec<(JobKey, Vec<A::Error>)>,
}

impl<A: Core> Default for JobsRan<A> {
    fn default() -> Self {
        Self {
            runs: Vec::new(),
            failed: Vec::new(),
        }
    }
}

impl<A: Core> std::fmt::Debug for JobsRan<A> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("JobsRan")
            .field("runs", &self.runs)
            .field("failed", &self.failed)
            .finish()
    }
}

impl<A: Core, C: CoreCapabilities<A>> Runtime<A, C> {
    /// Starts the job thread: from now on a thing a model names as due
    /// (`#[job_check]`) gets its run when its time came on `now_ms` – the
    /// clock the commands stamp their changes on, which the floor against a
    /// spinning job counts on too –, and the changed models
    /// are written to the app's store when their pace lets them (the app
    /// state, on the runtime's own clock). `publisher` receives the runs'
    /// steps; `on_failed_run` every run that ended with errors or
    /// panicked (the thing is free again, and rests a moment) – the app
    /// state's too ([`JobKey::app_state`], a write that failed). The
    /// thread ends when the runtime is dropped.
    ///
    /// The thread also runs the follow-ups a write released – named for
    /// once their step's change is saved –, one after the other on a
    /// thread of their own, published to `publisher`.
    ///
    /// Without it nothing is synced, and nothing written to the store,
    /// until someone asks: [`Self::run_due_jobs`], [`Self::flush_jobs`],
    /// [`Self::flush_persistence_now`] – and no follow-up waiting for the
    /// save runs until one of the first two is called.
    pub fn start_jobs<P, Now, Failed>(
        self: &Arc<Self>,
        now_ms: Now,
        publisher: P,
        on_failed_run: Failed,
    ) -> std::io::Result<()>
    where
        P: ModelUpdatePublisher<A> + Send + Sync + 'static,
        Now: Fn() -> i64 + Send + 'static,
        Failed: Fn(JobKey, &[A::Error]) + Send + Sync + 'static,
        A: 'static,
    {
        let book = Arc::clone(&self.jobs);
        book.read_app_clock(Box::new(now_ms));
        let runtime = Arc::downgrade(self);
        let publisher = Arc::new(publisher);
        let on_failed_run = Arc::new(on_failed_run);
        std::thread::Builder::new()
            .name("jobs".to_string())
            .spawn(move || run_when_due(&book, &runtime, &publisher, &on_failed_run))
            .map(|_| ())
    }

    /// No run starts until [`Self::resume_jobs`] – the app left the
    /// foreground (after its [`Self::flush_jobs`]) –, neither on the job
    /// thread nor by [`Self::run_due_jobs`]; the app state is not written
    /// either, and no follow-up that waited for its write runs (one that
    /// runs ends, the next waits for the resume). A run in flight ends. A
    /// flush still runs.
    pub fn pause_jobs(&self) {
        self.jobs.set_paused(true);
    }

    pub fn resume_jobs(&self) {
        self.jobs.set_paused(false);
    }

    /// The job thread asks the models again – for a clock that moved
    /// without a change (a test's clock set forward).
    pub fn wake_jobs(&self) {
        self.jobs.wake();
    }

    /// Runs what is **due now**, on the caller's thread: every watcher's
    /// pending firing, in the order noted, then every thing a model names
    /// with a due time at or before `now_ms` – and the app state, when its
    /// own pace lets it – gets its run, one after the other in the order
    /// due; then the models are asked again, and a thing due once more – a
    /// watcher fired again – gets another, at most three in one call. A thing not
    /// due yet, in a run, or at rest is left alone; while the jobs are
    /// paused nothing runs. Before each asking the follow-ups a write
    /// released run – those named for once their step's change is saved,
    /// the app state's write of this call included –, one after the other
    /// in the order named. Returns the runs that ran and those that
    /// failed.
    ///
    /// The floor counts on `now_ms` too: a thing that had its three runs,
    /// or whose run failed, is free again in a call a second later on the
    /// caller's clock – a test moves its clock, it does not sleep.
    ///
    /// For a shell without the job thread – a CLI's loop, a test harness:
    /// set the clock, call this, look at the outside. It needs no
    /// [`Self::start_jobs`] and should not run beside it.
    pub fn run_due_jobs<P: ModelUpdatePublisher<A>>(
        &self,
        now_ms: i64,
        publisher: &P,
    ) -> JobsRan<A> {
        self.jobs.tell_app_clock(now_ms);
        let mut run = JobsRan::default();
        let mut runs_of: HashMap<JobKey, usize> = HashMap::new();
        self.publish_owed_standing_now(publisher);
        while !self.jobs.paused() {
            self.run_once_saved(publisher, false);
            let asked = self.jobs.asking();
            let mut due: Vec<JobAsk<A::Event>> = self
                .capabilities
                .jobs_due(&self.app_state)
                .into_iter()
                .filter(|ask| ask.due_ms <= now_ms)
                .collect();
            due.sort_by_key(|ask| ask.due_ms);
            let app_state = self
                .app_state_due_in()
                .is_some_and(|wait| wait.is_zero())
                .then_some(Thing::AppState);
            let app_files = self.app_files_due().then_some(Thing::AppFiles);
            let firings = self.watching.lock().pending();
            let mut ran = false;
            for thing in app_files
                .into_iter()
                .chain(firings.into_iter().map(Thing::Firing))
                .chain(due.into_iter().map(Thing::Named))
                .chain(app_state)
            {
                let key = thing.key();
                let runs = runs_of.entry(key).or_default();
                if *runs >= RUNS_A_CALL
                    || !matches!(self.jobs.begin_asked(key, &asked), Begin::Started)
                {
                    continue;
                }
                *runs += 1;
                ran = true;
                let mut in_run = InRun::taken(&self.jobs, key);
                let errors = self.run_thing(thing, publisher);
                in_run.failed = !errors.is_empty();
                drop(in_run);
                run.runs.push(key);
                if !errors.is_empty() {
                    run.failed.push((key, errors));
                }
            }
            if !ran {
                break;
            }
        }
        run
    }

    /// Runs **everything the models name, whatever its time**, and writes
    /// the app state – for backgrounding and shutdown; it needs no job
    /// thread and does not mind a pause. Not "what is due now": that is
    /// [`Self::run_due_jobs`].
    ///
    /// Every named thing – and every watcher's pending firing – gets a run,
    /// at the same time as the others: one in a run is waited for first,
    /// one at rest does not rest. Then the
    /// models are asked again: a thing still named whose run did not fail
    /// – changed meanwhile, or with a second step of its work – gets one
    /// more, at most three in all; one whose run failed is left for later.
    /// Last the app state is written, and the follow-ups that waited for
    /// that write run – those named for once their step's change is
    /// saved, one after the other in the order named, whatever the pause –;
    /// what they changed is written too, at most three writes in all. A
    /// thing they made due is not run by this call: it is among the things
    /// returned. Returns the things still named after
    /// it – a run failed, the model keeps the thing for later or keeps
    /// changing – and the app state if its write failed; empty: everything
    /// is synced.
    pub fn flush_jobs<P: ModelUpdatePublisher<A>>(&self, publisher: &P) -> Vec<JobKey> {
        let failed: Mutex<HashSet<JobKey>> = Mutex::new(HashSet::new());
        for _ in 0..RUNS_A_CALL {
            let asked = self.jobs.asking();
            let firings = self.watching.lock().pending();
            let things: Vec<Thing<A::Event>> = firings
                .into_iter()
                .map(Thing::Firing)
                .chain(
                    self.capabilities
                        .jobs_due(&self.app_state)
                        .into_iter()
                        .map(Thing::Named),
                )
                .filter(|thing| !failed.lock().contains(&thing.key()))
                .collect();
            if things.is_empty() {
                break;
            }
            std::thread::scope(|scope| {
                for thing in things {
                    let (failed, asked) = (&failed, &asked);
                    scope.spawn(move || {
                        let key = thing.key();
                        if !self.jobs.begin_after_running_asked(key, asked) {
                            // The run waited for may have synced it: the
                            // next asking says.
                            return;
                        }
                        let mut in_run = InRun::taken(&self.jobs, key);
                        let errors = self.run_thing(thing, publisher);
                        for error in &errors {
                            log::warn!("a flushed job run failed: {error}");
                        }
                        in_run.failed = !errors.is_empty();
                        if in_run.failed {
                            failed.lock().insert(key);
                        }
                    });
                }
            });
        }
        let mut written = self.app_state_run_now();
        for _ in 1..RUNS_A_CALL {
            if written.is_err() || !self.run_once_saved(publisher, true) {
                break;
            }
            written = self.app_state_run_now();
        }
        self.publish_owed_standing_now(publisher);
        let app_state = written.is_err();
        let firings = self.watching.lock().pending();
        firings
            .iter()
            .map(firing_key)
            .chain(
                self.capabilities
                    .jobs_due(&self.app_state)
                    .into_iter()
                    .map(|ask| ask.key),
            )
            .chain(app_state.then(JobKey::app_state))
            .collect()
    }

    /// One run of `thing`, whose place in the book the caller holds;
    /// returns its errors.
    fn run_thing<P: ModelUpdatePublisher<A>>(
        &self,
        thing: Thing<A::Event>,
        publisher: &P,
    ) -> Vec<A::Error> {
        match thing {
            Thing::Named(ask) => self.run_job(ask, publisher),
            Thing::Firing(watcher) => self.run_firing(watcher.name, publisher),
            Thing::AppFiles => self
                .read_app_files(publisher)
                .err()
                .map(|error| A::Error::not_persisted(error.to_string(), "app_files".into()))
                .into_iter()
                .collect(),
            Thing::AppState => {
                let written = self.write_app_state(false);
                // The write changed the saving's standing: the views that
                // borrow it are stale.
                self.publish_owed_standing_now(publisher);
                written
                    .err()
                    .map(|error| A::Error::not_persisted(error.to_string(), "app_state".into()))
                    .into_iter()
                    .collect()
            }
        }
    }

    /// The stale notice of the saving's standing published, if the views
    /// that borrow it are owed it – from a thread that holds no step: the
    /// job thread, a flush. A publisher's failure is logged.
    pub(crate) fn publish_owed_standing_now<P: ModelUpdatePublisher<A>>(&self, publisher: &P) {
        if let Err(error) = block_on(self.publish_owed_standing(publisher)) {
            log::warn!("the saving's standing was not told to the views: {error}");
        }
    }

    /// One run: its command and all the step it named leads to, every
    /// step in the run, and its command once more after that, until it
    /// names no step. A panic outside a domain call is the run's error.
    fn run_job<P: ModelUpdatePublisher<A>>(
        &self,
        ask: JobAsk<A::Event>,
        publisher: &P,
    ) -> Vec<A::Error> {
        let run = JobRun::begin(ask.key);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run_askings(&ask, publisher, &run)
        }))
        .unwrap_or_else(|payload| {
            let message = panic_message(payload.as_ref());
            log::error!("a job run panicked: {message}");
            vec![A::Error::step_panicked(message)]
        })
    }

    /// A watcher's firing: its pending entry taken – none left, another
    /// runner fired it –, its command run with all it leads to, at the
    /// entry's depth. One deeper than [`STEPS_A_RUN`] is not run: the chain
    /// of firings that noted it holds a cycle. A panic outside a domain
    /// call is the firing's error.
    fn run_firing<P: ModelUpdatePublisher<A>>(
        &self,
        name: &'static str,
        publisher: &P,
    ) -> Vec<A::Error> {
        let Some((event, depth)) = self.watching.lock().take(name) else {
            return Vec::new();
        };
        if depth > STEPS_A_RUN {
            log::error!(
                "the watcher `{name}` was fired {STEPS_A_RUN} times in a chain of firings, each fired by the one before: its next firing is not run"
            );
            return vec![A::Error::run_without_end(name, STEPS_A_RUN)];
        }
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            within_depth(depth, || self.run_asked(event, publisher, None).2)
        }))
        .unwrap_or_else(|payload| {
            let message = panic_message(payload.as_ref());
            log::error!("a watcher's firing panicked: {message}");
            vec![A::Error::step_panicked(message)]
        })
    }

    /// A run's askings: its command, all the step it named leads to, and
    /// the command once more – the same event, the model as it is then –
    /// until its outcome names no step. A step's error, the command's own
    /// or any other's, ends the run with it; so do [`STEPS_A_RUN`]
    /// askings that each named a step. Neither the pause nor the book is
    /// looked at between two askings: it is one run, and runs to its end.
    fn run_askings<P: ModelUpdatePublisher<A>>(
        &self,
        ask: &JobAsk<A::Event>,
        publisher: &P,
        run: &JobRun,
    ) -> Vec<A::Error> {
        for _ in 0..STEPS_A_RUN {
            let (named, _, errors) = self.run_asked(ask.run.clone(), publisher, Some(run));
            if !errors.is_empty() {
                return errors;
            }
            if !named {
                return Vec::new();
            }
        }
        log::error!(
            "a run of the job `{}` still named a step after {STEPS_A_RUN} askings",
            ask.key.job()
        );
        vec![A::Error::run_without_end(ask.key.job(), STEPS_A_RUN)]
    }

    /// The app state's run if it is due and free, for a caller that asks
    /// itself ([`Self::flush_pending_persistence`]); None: a run is on its way for
    /// it, or it rests after a failed write.
    pub(crate) fn app_state_run_if_free(&self) -> Option<Result<bool, PersistenceError>> {
        let key = JobKey::app_state();
        matches!(self.jobs.begin(key), Begin::Started).then(|| {
            let mut in_run = InRun::taken(&self.jobs, key);
            let written = self.write_app_state(false);
            in_run.failed = written.is_err();
            written
        })
    }

    /// The app state's saving checked on request
    /// ([`Runtime::check_app_state_saving`], a step's outcome's
    /// `SavingRequest::Check`), after the run that runs for it: a write
    /// that failed again rests as any failed run.
    pub(crate) fn app_state_check_now(&self) {
        let key = JobKey::app_state();
        self.jobs.begin_after_running(key);
        let mut in_run = InRun::taken(&self.jobs, key);
        in_run.failed = self.check_saving();
    }

    /// The app state's run now, whatever its time, after the one that
    /// runs for it.
    pub(crate) fn app_state_run_now(&self) -> Result<bool, PersistenceError> {
        let key = JobKey::app_state();
        self.jobs.begin_after_running(key);
        let mut in_run = InRun::taken(&self.jobs, key);
        let written = self.write_app_state(true);
        in_run.failed = written.is_err();
        written
    }
}

/// The job thread: asks, starts what is due, waits for news or the next
/// due time – until the runtime is gone.
fn run_when_due<A, C, P, Failed>(
    book: &Arc<JobBook>,
    runtime: &Weak<Runtime<A, C>>,
    publisher: &Arc<P>,
    on_failed_run: &Arc<Failed>,
) where
    A: Core + 'static,
    C: CoreCapabilities<A>,
    P: ModelUpdatePublisher<A> + Send + Sync + 'static,
    Failed: Fn(JobKey, &[A::Error]) + Send + Sync + 'static,
{
    loop {
        let seen = {
            let mut state = book.state.lock();
            while state.paused && !state.stopped {
                book.changed.wait(&mut state);
            }
            if state.stopped {
                return;
            }
            state.news
        };
        let Some(runtime) = runtime.upgrade() else {
            return;
        };
        // A standing changed off this thread (a pause, a resume, a check):
        // its stale notice.
        runtime.publish_owed_standing_now(&**publisher);
        if runtime.begin_once_saved(false) {
            start_once_saved(&runtime, publisher);
        }
        let now = book.app_now();
        let asked = book.asking();
        // Each thing with how long until it is due: a firing now.
        let firings = runtime.watching.lock().pending();
        let app_files = runtime
            .app_files_due()
            .then_some((Thing::AppFiles, Duration::ZERO));
        let things: Vec<(Thing<A::Event>, Duration)> = app_files
            .into_iter()
            .chain(
                firings
                    .into_iter()
                    .map(|watcher| (Thing::Firing(watcher), Duration::ZERO)),
            )
            .chain(
                runtime
                    .capabilities
                    .jobs_due(&runtime.app_state)
                    .into_iter()
                    .map(|ask| {
                        let wait = u64::try_from(ask.due_ms.saturating_sub(now)).unwrap_or(0);
                        (Thing::Named(ask), Duration::from_millis(wait))
                    }),
            )
            .chain(
                runtime
                    .app_state_due_in()
                    .map(|wait| (Thing::AppState, wait)),
            )
            .collect();
        // How long until the next thing is due, if nothing wakes before.
        let mut wait: Option<Duration> = None;
        let mut sooner = |until: Duration| {
            wait = Some(wait.map_or(until, |wait| wait.min(until)));
        };
        for (thing, due_in) in things {
            if !due_in.is_zero() {
                sooner(due_in);
                continue;
            }
            match book.begin_asked(thing.key(), &asked) {
                // Its run's end wakes the thread, or woke it already.
                Begin::InRun | Begin::Stale => {}
                Begin::Resting(rest) => sooner(rest),
                Begin::Started => start_run(book, &runtime, thing, publisher, on_failed_run),
            }
        }
        drop(asked);
        drop(runtime);
        let mut state = book.state.lock();
        if state.news == seen && !state.stopped {
            match wait {
                Some(wait) => {
                    book.changed.wait_for(&mut state, wait);
                }
                None => book.changed.wait(&mut state),
            }
        }
    }
}

/// A run on a thread of its own; its thing is free again when it ended,
/// however it ended.
fn start_run<A, C, P, Failed>(
    book: &Arc<JobBook>,
    runtime: &Arc<Runtime<A, C>>,
    thing: Thing<A::Event>,
    publisher: &Arc<P>,
    on_failed_run: &Arc<Failed>,
) where
    A: Core + 'static,
    C: CoreCapabilities<A>,
    P: ModelUpdatePublisher<A> + Send + Sync + 'static,
    Failed: Fn(JobKey, &[A::Error]) + Send + Sync + 'static,
{
    let key = thing.key();
    let run_book = Arc::clone(book);
    let runtime = Arc::clone(runtime);
    let publisher = Arc::clone(publisher);
    let on_failed_run = Arc::clone(on_failed_run);
    let started = std::thread::Builder::new()
        .name(format!("job run {}", key.job()))
        .spawn(move || {
            let mut in_run = InRun::taken(&run_book, key);
            let errors = runtime.run_thing(thing, &*publisher);
            in_run.failed = !errors.is_empty();
            if in_run.failed {
                on_failed_run(key, &errors);
            }
        });
    if let Err(error) = started {
        log::error!("a job run's thread could not be started: {error}");
        book.end(key, true);
    }
}

/// The follow-ups a write released, on a thread of their own: they hold
/// neither the job thread nor a job's run.
fn start_once_saved<A, C, P>(runtime: &Arc<Runtime<A, C>>, publisher: &Arc<P>)
where
    A: Core + 'static,
    C: CoreCapabilities<A>,
    P: ModelUpdatePublisher<A> + Send + Sync + 'static,
{
    let running = Arc::clone(runtime);
    let publisher = Arc::clone(publisher);
    let started = std::thread::Builder::new()
        .name("follow-ups once saved".to_string())
        .spawn(move || {
            running.run_released_once_saved(&*publisher, false);
        });
    if let Err(error) = started {
        log::error!("the thread of the follow-ups once saved could not be started: {error}");
        runtime.end_once_saved();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A book whose app clock shows `now_ms`.
    fn book_at(now_ms: i64) -> JobBook {
        let book = JobBook::default();
        book.tell_app_clock(now_ms);
        book
    }

    // Scenario: a list names itself due at once after each of its
    // runs, on an app clock that stands still. Three runs start one
    // after the other; the fourth is put off a second after the first – on
    // that clock: 999 ms on, still; a second on, it starts. A flush does not
    // wait for it. Another list is not held up.
    #[test]
    fn a_thing_gets_three_runs_a_second_on_its_clock() {
        let book = book_at(5_000);
        let list = JobKey::by_id("list_file", &1_u32);
        for _ in 0..RUNS_A_SECOND {
            assert!(matches!(book.begin(list), Begin::Started));
            assert!(matches!(book.begin(list), Begin::InRun));
            book.end(list, false);
        }
        let Begin::Resting(rest) = book.begin(list) else {
            panic!("a fourth run within the second");
        };
        assert_eq!(rest, RUN_REST, "free a second after the first run");
        assert!(matches!(
            book.begin(JobKey::by_id("list_file", &2_u32)),
            Begin::Started
        ));
        book.tell_app_clock(5_999);
        assert!(
            matches!(book.begin(list), Begin::Resting(rest) if rest == Duration::from_millis(1))
        );
        book.tell_app_clock(6_000);
        assert!(matches!(book.begin(list), Begin::Started));
        book.end(list, false);
        book.begin_after_running(list);
        book.end(list, false);
    }

    // Scenario: the job thread asks the models while a list's run
    // still runs – the run's own steps wake it – and is told the list
    // is due. Before the thread takes the run, the running one ends: it
    // wrote the list, or found it refused for good. The old answer
    // starts no run; asked again after that end, a list still named
    // gets its run. Another list's answer of the same asking holds.
    // A flush that waited for the running run takes none on its old
    // answer either.
    #[test]
    fn an_answer_older_than_the_things_last_run_starts_none() {
        let book = book_at(0);
        let (list, other) = (
            JobKey::by_id("list_file", &1_u32),
            JobKey::by_id("list_file", &2_u32),
        );
        assert!(matches!(book.begin(list), Begin::Started));
        let asked = book.asking();
        assert!(matches!(book.begin_asked(list, &asked), Begin::InRun));
        book.end(list, false);
        assert!(matches!(book.begin_asked(list, &asked), Begin::Stale));
        assert!(!book.begin_after_running_asked(list, &asked));
        assert!(matches!(book.begin_asked(other, &asked), Begin::Started));
        let asked_anew = book.asking();
        assert!(matches!(
            book.begin_asked(list, &asked_anew),
            Begin::Started
        ));
        book.end(list, false);
        assert!(book.begin_after_running_asked(list, &book.asking()));
    }

    // Scenario: the book remembers a run's end only while an asking older
    // than it is open – only that one's answer can be stale by it. A
    // thousand lists synced with no asking open leave nothing behind;
    // an end during an open asking is kept until that asking is dropped,
    // a second asking older than it open keeps it on.
    #[test]
    fn a_runs_end_is_remembered_only_while_an_older_asking_is_open() {
        let book = book_at(0);
        let remembered = || book.state.lock().ended.len();
        for list in 0..1_000_u32 {
            let list = JobKey::by_id("list_file", &list);
            assert!(matches!(book.begin(list), Begin::Started));
            book.end(list, false);
        }
        assert_eq!(remembered(), 0);
        assert!(book.state.lock().askings.is_empty());

        let list = JobKey::by_id("list_file", &1_u32);
        let (first, second) = (book.asking(), book.asking());
        assert!(matches!(book.begin_asked(list, &first), Begin::Started));
        book.end(list, false);
        assert_eq!(remembered(), 1);
        drop(first);
        assert_eq!(remembered(), 1, "the second asking is as old");
        assert!(matches!(book.begin_asked(list, &second), Begin::Stale));
        drop(second);
        assert_eq!(remembered(), 0);
        assert!(book.state.lock().askings.is_empty());
    }

    // Scenario: a list's run failed: no run for a second on the app's
    // clock, whatever the model answers; a second on, it starts again.
    #[test]
    fn a_thing_rests_after_a_failed_run_on_its_clock() {
        let book = book_at(100);
        let list = JobKey::by_id("list_file", &1_u32);
        assert!(matches!(book.begin(list), Begin::Started));
        book.end(list, true);
        assert!(matches!(book.begin(list), Begin::Resting(rest) if rest == RUN_REST));
        book.tell_app_clock(1_099);
        assert!(matches!(book.begin(list), Begin::Resting(_)));
        book.tell_app_clock(1_100);
        assert!(matches!(book.begin(list), Begin::Started));
    }

    // Scenario: the app's clock is set back an hour after a failed run
    // and three runs: the list rests a second from the new time, not
    // an hour; the runs before count no more.
    #[test]
    fn a_clock_set_back_rests_a_second_at_most() {
        let hour = 3_600_000;
        let book = book_at(hour);
        let (restless, failing) = (
            JobKey::by_id("list_file", &1_u32),
            JobKey::by_id("list_file", &2_u32),
        );
        for _ in 0..RUNS_A_SECOND {
            assert!(matches!(book.begin(restless), Begin::Started));
            book.end(restless, false);
        }
        assert!(matches!(book.begin(failing), Begin::Started));
        book.end(failing, true);
        book.tell_app_clock(0);
        assert!(matches!(book.begin(restless), Begin::Started));
        book.end(restless, false);
        assert!(matches!(book.begin(failing), Begin::Resting(rest) if rest == RUN_REST));
        book.tell_app_clock(RUN_REST_MS);
        assert!(matches!(book.begin(failing), Begin::Started));
    }

    // Scenario: the app state rests on the runtime's own clock, whatever
    // the app's clock shows: its failed write keeps it resting while the
    // app's clock is moved a minute on.
    #[test]
    fn the_app_state_rests_on_the_runtimes_clock() {
        let book = book_at(0);
        let app_state = JobKey::app_state();
        assert!(matches!(book.begin(app_state), Begin::Started));
        book.end(app_state, true);
        book.tell_app_clock(60_000);
        assert!(matches!(book.begin(app_state), Begin::Resting(_)));
    }
}
