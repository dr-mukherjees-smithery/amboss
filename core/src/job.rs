//! A job: bringing one thing outside – a document's files, the app's
//! stored state, a gallery item, the radio – up to the model.
//!
//! No command triggers a job. A command changes the model; after every
//! change the runtime asks the models, per job, what is due and by
//! when ([`JobDue`], derived from the model's state – the pace lives in
//! that one function, [`Pace`]). When a thing is due and no run is on its way for
//! it, the runtime starts one ([`JobRun`]): read, merge, write, record.
//! Never two runs for one thing; different things at the same time. A
//! change made while a run is on its way is in the model: when the run ended the
//! model is asked again and names the thing once more.
//!
//! A run's command names one step – a call, with the command that
//! records its result – and is asked once more when that step has run,
//! until it names none: the command alone chooses, a step's result only
//! records.

use std::cell::Cell;
use std::hash::Hash;
use std::time::Duration;

/// How a job paces itself: it waits until the thing was left alone for
/// `quiet`, but never longer than `latest` after its first change not
/// synced yet – so a thing changed without a pause is still synced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    pub quiet: Duration,
    pub latest: Duration,
}

impl Pace {
    pub const fn new(quiet: Duration, latest: Duration) -> Self {
        Self { quiet, latest }
    }

    /// When a thing is due, in the milliseconds of the clock its changes
    /// were stamped on: `quiet` after its last change, at most `latest`
    /// after its first change not synced yet.
    pub fn due_ms(&self, first_pending_ms: i64, last_change_ms: i64) -> i64 {
        let millis = |duration: Duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        last_change_ms
            .saturating_add(millis(self.quiet))
            .min(first_pending_ms.saturating_add(millis(self.latest)))
    }
}

/// A thing that is due, and by when – what a model's
/// `#[job_check(…)]` function answers for each. `id` is the thing's
/// identifier (one value or a tuple; `()` for a job of one thing); a thing
/// that failed for good is left out, one to try again later named with a
/// later time.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JobDue<Id> {
    pub id: Id,
    /// Milliseconds on the app's clock.
    pub due_ms: i64,
}

impl<Id> JobDue<Id> {
    pub fn new(id: Id, due_ms: i64) -> Self {
        Self { id, due_ms }
    }
}

/// A [`JobDue`] as the runtime takes it: the thing's key, when it is due,
/// and the run's command (`#[job_run(…)]`). The command names one
/// step; when all that step led to has run it is asked again – this
/// event, with the model as it is then – until its outcome names no step
/// ([`crate::CoreOutcome::names_a_step`]). The command chooses, a step's
/// result only records. Built by the generated `jobs_due` only.
#[derive(Debug, Clone)]
pub struct JobAsk<Event> {
    pub key: JobKey,
    pub due_ms: i64,
    pub run: Event,
}

/// A job whose check failed is not asked this time: logged, the
/// next change asks again. The generated `jobs_due` calls it.
pub fn job_not_asked(job: &str, error: &dyn std::fmt::Display) {
    log::warn!("the job `{job}` could not be asked what is due: {error}");
}

/// The name of the runtime's own job ([`JobKey::app_state`]) – no name
/// an app can declare.
pub const APP_STATE: &str = "app state";

/// The name of the runtime's second job ([`JobKey::app_files`]).
pub const APP_FILES: &str = "app files";

/// The thing a job run is for: the job (`jobs: [list_file]`) and a hash
/// of the thing's id. Two ids of one hash share their runs: a collision
/// runs one after the other, never two at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JobKey {
    job: &'static str,
    id: u64,
}

impl JobKey {
    /// `job`'s thing with `id` – one value, a tuple for a composite id,
    /// `()` for a job of one thing.
    pub fn by_id(job: &'static str, id: &impl Hash) -> Self {
        let mut hasher = std::hash::DefaultHasher::new();
        id.hash(&mut hasher);
        Self {
            job,
            id: std::hash::Hasher::finish(&hasher),
        }
    }

    /// The runtime's own thing: the app's state in its store – the
    /// changed models, written in one transaction. What `on_failed_run`
    /// names when that write failed.
    pub fn app_state() -> Self {
        Self::by_id(APP_STATE, &())
    }

    /// The runtime's other thing: the files of the values the models keep
    /// in files ([`crate::FileBytes`]), read after the load and landed in
    /// the models, then the files no row names removed.
    pub fn app_files() -> Self {
        Self::by_id(APP_FILES, &())
    }

    /// The job's name, as declared in `jobs: […]`; [`APP_STATE`] or
    /// [`APP_FILES`] for the runtime's own.
    pub fn job(&self) -> &'static str {
        self.job
    }
}

/// A job run in flight: one execution of a job for one thing – read,
/// merge, write, record. The runtime starts it and hands it to the run's
/// command (`#[job_run]`) at every asking; every `write` trigger takes
/// it, so a write outside a run does not compile.
#[derive(Debug)]
pub struct JobRun {
    key: JobKey,
}

impl JobRun {
    /// A run for `key`. The runtime's – and a domain unit test's, which
    /// calls a run's command itself. Never the domain's own code: a write
    /// with a run made up for it runs beside the thing's real run.
    pub fn begin(key: JobKey) -> Self {
        Self { key }
    }

    /// The thing this run is for.
    pub fn key(&self) -> JobKey {
        self.key
    }

    /// The run the step running on this thread belongs to – what a
    /// command taking `run: &JobRun` is handed by the generated API;
    /// None: the step runs outside a run.
    pub fn current() -> Option<JobRun> {
        CURRENT.with(Cell::get).map(|key| JobRun { key })
    }

    /// Runs `step` as one of `run` (None: of no run) – the runtime's,
    /// around a step's domain call.
    pub fn during<R>(run: Option<&JobRun>, step: impl FnOnce() -> R) -> R {
        struct Restore(Option<JobKey>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.with(|current| current.set(self.0));
            }
        }
        let _restore = Restore(CURRENT.with(|current| current.replace(run.map(|run| run.key))));
        step()
    }
}

/// A command's domain call on its model, as the generated dispatch makes
/// it under the model's lock. Outside a run it is just the call. **In a
/// job run a panic of the step is caught and the model put back as it
/// was before the step** – so a run that panics loses nothing the model
/// held: the edits not synced yet, of this thing and of every other, are
/// still there and still named as due (a panic that reached the lock would
/// poison the model, and its reload from the store drops everything not
/// persisted). The run ends with `panicked`'s error, its thing is free
/// and rests.
///
/// The model is cloned before each step of a run. Only the command's own
/// model is put back: a step that changes a second model (`&mut Other`)
/// and then panics leaves that one as the step left it.
pub fn run_step<M: Clone, T, E>(
    model: &mut M,
    panicked: impl FnOnce(String) -> E,
    step: impl FnOnce(&mut M) -> Result<T, E>,
) -> Result<T, E> {
    if JobRun::current().is_none() {
        return step(model);
    }
    let before = model.clone();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| step(model))).unwrap_or_else(
        |payload| {
            *model = before;
            let message = payload
                .downcast_ref::<&str>()
                .map(|message| (*message).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            log::error!("a step of a job run panicked, its model is as before the step: {message}");
            Err(panicked(message))
        },
    )
}

thread_local! {
    /// The run of the step this thread runs ([`JobRun::during`]).
    static CURRENT: Cell<Option<JobKey>> = const { Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a step run in a list's run is handed that run; a
    // step outside a run – before, after, or on another thread meanwhile
    // – gets none; a panicking step leaves no run behind.
    #[test]
    fn a_step_is_handed_the_run_it_runs_in() {
        let run = JobRun::begin(JobKey::by_id("list_file", &7_u32));
        assert!(JobRun::current().is_none());
        JobRun::during(Some(&run), || {
            assert_eq!(JobRun::current().map(|run| run.key()), Some(run.key()));
            let elsewhere = std::thread::spawn(|| JobRun::current().is_none());
            assert!(elsewhere.join().expect("no panic"));
            JobRun::during(None, || assert!(JobRun::current().is_none()));
            assert!(JobRun::current().is_some());
        });
        assert!(JobRun::current().is_none());
        let panicked = std::panic::catch_unwind(|| {
            JobRun::during(Some(&run), || panic!("the step's planned panic"))
        });
        assert!(panicked.is_err());
        assert!(JobRun::current().is_none());
        assert_eq!(run.key().job(), "list_file");
        assert_ne!(run.key(), JobKey::by_id("list_file", &8_u32));
    }

    // Scenario: a list's run records what it wrote, and panics half
    // way: the title is changed already, the record not yet. In the run
    // the model is as before the step – the unsynced title still there –
    // and the step's error says it panicked. The same step outside a run
    // is just the call: its panic is the caller's.
    #[test]
    fn a_step_panicking_in_a_run_leaves_the_model_as_before() {
        #[derive(Clone, Debug, PartialEq)]
        struct TodoList {
            title: String,
            synced: bool,
        }
        let record = |list: &mut TodoList| -> Result<(), String> {
            list.title = "half".to_string();
            panic!("the record step's planned panic")
        };
        let mut list = TodoList {
            title: "edited".to_string(),
            synced: false,
        };
        let before = list.clone();
        let run = JobRun::begin(JobKey::by_id("list_file", &7_u32));
        let ended = JobRun::during(Some(&run), || {
            run_step(&mut list, |message| format!("panicked: {message}"), record)
        });
        assert_eq!(
            ended,
            Err("panicked: the record step's planned panic".to_string())
        );
        assert_eq!(list, before);
        let done = JobRun::during(Some(&run), || {
            run_step(
                &mut list,
                |message| message,
                |list| {
                    list.synced = true;
                    Ok(())
                },
            )
        });
        assert_eq!((done, list.synced), (Ok(()), true));

        let outside = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_step(&mut list, |message| message, record)
        }));
        assert!(outside.is_err(), "outside a run the panic is not caught");
        assert_eq!(JobKey::app_state().job(), APP_STATE);
    }

    // Scenario: text paced 3 s quiet, 10 s latest. Typed once at 1 s: due
    // at 4 s. Typed on without a pause until 9.5 s: 12.5 s would be the
    // quiet time, but the first unsynced change was at 1 s – due at 11 s.
    #[test]
    fn a_thing_is_due_after_its_quiet_time_at_the_latest_after_its_latest() {
        let pace = Pace::new(Duration::from_secs(3), Duration::from_secs(10));
        assert_eq!(pace.due_ms(1_000, 1_000), 4_000);
        assert_eq!(pace.due_ms(1_000, 6_000), 9_000);
        assert_eq!(pace.due_ms(1_000, 9_500), 11_000);
    }
}
