//! The platform event worker: the platforms report what they observed into one
//! queue the moment it lands (on their own threads, which never wait on a model
//! lock); one worker takes everything queued whenever it is free and hands it
//! over as one batch — what arrives meanwhile waits for the next take, so a
//! burst costs one command, not one per platform event. Order is kept: the
//! queue is first in, first out. A batch's commands run on the worker as facts,
//! in order ([`Runtime::run_fact`]): each command's own step and its
//! follow-ups; what those schedule — a step that re-arms itself for as long as
//! something lasts — runs detached, so it never holds the worker.
//!
//! What a platform event is, and which commands it means, is the app's: the app
//! passes its handler and installs the sink the worker hands back where its
//! platforms report.

use std::sync::{Arc, Condvar, Mutex, PoisonError};

use amboss_core::{Core, CoreCapabilities, CorePlatformEvents, FollowUp};

use crate::executor::{ModelUpdatePublisher, Runtime, block_on};

/// Where the platforms report a platform event.
pub type PlatformEventSink<PlatformEvent> = Arc<dyn Fn(PlatformEvent) + Send + Sync>;

/// What arrived and was not taken yet.
struct PlatformEventQueue<PlatformEvent> {
    pending: Mutex<Vec<PlatformEvent>>,
    arrived: Condvar,
}

impl<PlatformEvent> Default for PlatformEventQueue<PlatformEvent> {
    fn default() -> Self {
        Self {
            pending: Mutex::new(Vec::new()),
            arrived: Condvar::new(),
        }
    }
}

impl<PlatformEvent> PlatformEventQueue<PlatformEvent> {
    fn push(&self, event: PlatformEvent) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
        self.arrived.notify_one();
    }

    /// Everything queued, oldest first — blocks until there is something.
    fn take_all(&self) -> Vec<PlatformEvent> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        while pending.is_empty() {
            pending = self
                .arrived
                .wait(pending)
                .unwrap_or_else(PoisonError::into_inner);
        }
        std::mem::take(&mut *pending)
    }
}

type Reported<A> = Result<Vec<<A as Core>::Flag>, <A as Core>::Error>;

impl<A, C> Runtime<A, C>
where
    A: Core,
    C: CoreCapabilities<A> + 'static,
{
    /// Starts this runtime's platform event worker on a thread of its own and
    /// hands back the sink the app installs where its platforms report.
    /// `handler` names the commands a batch means, each a model's own (the
    /// domain decides what they do); they run as facts, in order, one that
    /// fails not stopping the next. `on_reported` hears every command's result,
    /// and that of what the batch scheduled.
    pub fn start_platform_event_worker<PlatformEvent, H, P, R>(
        self: &Arc<Self>,
        handler: H,
        publisher: P,
        on_reported: R,
    ) -> std::io::Result<PlatformEventSink<PlatformEvent>>
    where
        PlatformEvent: Send + 'static,
        H: Fn(Vec<PlatformEvent>) -> Vec<A::Event> + Send + 'static,
        P: ModelUpdatePublisher<A> + Send + Sync + 'static,
        R: Fn(Reported<A>) + Send + Sync + 'static,
    {
        let queue = Arc::new(PlatformEventQueue::<PlatformEvent>::default());
        let taken = Arc::clone(&queue);
        let runtime = Arc::clone(self);
        let publisher = Arc::new(publisher);
        let on_reported = Arc::new(on_reported);
        std::thread::Builder::new()
            .name("platform-events".to_string())
            .spawn(move || {
                loop {
                    let events = taken.take_all();
                    let count = events.len();
                    let mut scheduled = Vec::new();
                    for event in handler(events) {
                        match block_on(runtime.run_fact(event, &*publisher)) {
                            Ok((flags, mut more)) => {
                                scheduled.append(&mut more);
                                on_reported(Ok(flags));
                            }
                            Err(error) => on_reported(Err(error)),
                        }
                    }
                    log::info!(
                        "[platform events] {count} platform event(s) taken, {} follow-up(s) detached",
                        scheduled.len()
                    );
                    if !scheduled.is_empty() {
                        runtime.detach_follow_ups(scheduled, &publisher, &on_reported);
                    }
                }
            })?;
        Ok(Arc::new(move |event| queue.push(event)))
    }

    /// Drains `scheduled` on a thread of its own and hands the result to
    /// `on_done`; a thread that cannot be spawned drains here instead.
    fn detach_follow_ups<P, R>(
        self: &Arc<Self>,
        scheduled: Vec<FollowUp<A::Event>>,
        publisher: &Arc<P>,
        on_done: &Arc<R>,
    ) where
        P: ModelUpdatePublisher<A> + Send + Sync + 'static,
        R: Fn(Reported<A>) + Send + Sync + 'static,
    {
        let work = Arc::new(Mutex::new(Some(scheduled)));
        let drain = {
            let runtime = Arc::clone(self);
            let publisher = Arc::clone(publisher);
            let on_done = Arc::clone(on_done);
            let work = Arc::clone(&work);
            move || {
                let taken = work.lock().unwrap_or_else(PoisonError::into_inner).take();
                if let Some(scheduled) = taken {
                    let (flags, errors) = runtime.drain_follow_ups(scheduled, &*publisher);
                    on_done(errors.into_iter().next().map_or(Ok(flags), Err));
                }
            }
        };
        if let Err(error) = std::thread::Builder::new()
            .name("platform-events-follow-ups".to_string())
            .spawn(drain)
        {
            log::error!(
                "the platform events' follow-up thread did not start ({error}); draining here"
            );
            let taken = work.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(scheduled) = taken {
                let (flags, errors) = self.drain_follow_ups(scheduled, &**publisher);
                on_done(errors.into_iter().next().map_or(Ok(flags), Err));
            }
        }
    }
}

/// For an app whose commands take the platform events themselves – marked
/// `#[platform_event(…)]`: the generated API says which registries to install
/// the sink in and which commands a batch means.
impl<A, C> Runtime<A, C>
where
    A: CorePlatformEvents,
    C: CoreCapabilities<A> + 'static,
{
    /// Starts this runtime's platform event worker
    /// ([`Self::start_platform_event_worker`]) for the commands marked
    /// `#[platform_event(…)]` and installs its sink in the registry of every
    /// capability they name – which hands it what arrived before, in order.
    /// From then on a platform's thread only enqueues; the worker fires a batch
    /// as one command per marked command with platform events in it, in the
    /// order of their models' names, each as a fact ([`Self::run_fact`]) before
    /// the next and before the next batch is taken. `on_reported` as for the
    /// worker. Once per process: a registry has one sink, a later install
    /// replaces it.
    pub fn start_platform_events<P, R>(
        self: &Arc<Self>,
        publisher: P,
        on_reported: R,
    ) -> std::io::Result<()>
    where
        P: ModelUpdatePublisher<A> + Send + Sync + 'static,
        R: Fn(Reported<A>) + Send + Sync + 'static,
    {
        let sink = self.start_platform_event_worker(A::commands_of, publisher, on_reported)?;
        A::install_platform_event_sinks(sink);
        Ok(())
    }

    /// A batch delivered on the caller's thread, without the worker and
    /// without a registry – a test harness, a CLI: the same commands as
    /// the worker fires, in the same order, each with all it leads to
    /// ([`Self::process_event`]). Returns every step's flags – or the
    /// first error, once all ran.
    pub async fn report_platform_events(
        &self,
        batch: Vec<A::PlatformEvent>,
        publisher: &impl ModelUpdatePublisher<A>,
    ) -> Reported<A> {
        let mut flags = Vec::new();
        let mut first_error = None;
        for event in A::commands_of(batch) {
            match self.process_event(event, publisher).await {
                Ok(mut more) => flags.append(&mut more),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        first_error.map_or(Ok(flags), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: three platform events land while the worker is busy with the
    // last step. The next take hands all three over at once, oldest first — one
    // fact, one step.
    #[test]
    fn platform_events_queued_while_a_step_runs_go_as_one_fact() {
        let queue = PlatformEventQueue::default();
        for frame in 1..=3u8 {
            queue.push(frame);
        }
        assert_eq!(queue.take_all(), vec![1, 2, 3]);
    }

    // Scenario: nothing queued — the worker waits; a platform event from
    // another thread ends the wait with just that platform event.
    #[test]
    fn the_worker_waits_until_something_arrives() {
        let queue = Arc::new(PlatformEventQueue::default());
        let reporter = Arc::clone(&queue);
        let platform = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            reporter.push("stopped");
        });
        assert_eq!(queue.take_all(), vec!["stopped"]);
        platform.join().expect("the platform thread ends");
    }
}
