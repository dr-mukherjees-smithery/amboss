//! What follows a step's panic: the models it poisoned are reloaded from the
//! database – their ephemeral fields back at `Default`, as at a start – and
//! the app's plan for them puts back what the start would have
//! ([`crate::Runtime::on_models_recovered`]).

use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
};

use amboss_core::Core;
use parking_lot::Mutex;

/// The models reloaded and not yet planned for, and whether a plan runs.
pub(crate) struct Recovery<A: Core> {
    book: Mutex<RecoveryBook<A>>,
    /// Starts the thread that runs the app's plans – set once, by
    /// [`crate::Runtime::on_models_recovered`]; without it a reload is the
    /// whole recovery.
    start_planning: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

struct RecoveryBook<A: Core> {
    reloaded: Vec<A::ModelKind>,
    planning: bool,
}

impl<A: Core> Default for Recovery<A> {
    fn default() -> Self {
        Self {
            book: Mutex::new(RecoveryBook {
                reloaded: Vec::new(),
                planning: false,
            }),
            start_planning: OnceLock::new(),
        }
    }
}

impl<A: Core> Recovery<A> {
    /// Sets what starts the planning thread; false: one was set already.
    pub(crate) fn plan_with(&self, start_planning: Box<dyn Fn() + Send + Sync>) -> bool {
        self.start_planning.set(start_planning).is_ok()
    }

    /// `reloaded` came back from the database: noted for the app's plan,
    /// and the planning thread started unless one runs (it takes them).
    pub(crate) fn note(&self, reloaded: impl IntoIterator<Item = A::ModelKind>) {
        let Some(start_planning) = self.start_planning.get() else {
            return;
        };
        let start = {
            let mut book = self.book.lock();
            reloaded.into_iter().for_each(|kind| {
                if !book.reloaded.contains(&kind) {
                    book.reloaded.push(kind);
                }
            });
            !book.reloaded.is_empty() && !std::mem::replace(&mut book.planning, true)
        };
        if start {
            start_planning();
        }
    }

    /// The next models to plan for, those planned already by this thread
    /// left out (logged: their plan panicked them again, or a step did
    /// meanwhile – planning again could loop). None: nothing left, the
    /// thread ends.
    pub(crate) fn next(&self, planned: &mut HashSet<A::ModelKind>) -> Option<Vec<A::ModelKind>> {
        loop {
            let reloaded = {
                let mut book = self.book.lock();
                if book.reloaded.is_empty() {
                    book.planning = false;
                    return None;
                }
                std::mem::take(&mut book.reloaded)
            };
            let (again, fresh): (Vec<_>, Vec<_>) = reloaded
                .into_iter()
                .partition(|kind| planned.contains(kind));
            if !again.is_empty() {
                log::error!(
                    "recovery: {again:?} reloaded again while their recovery ran – not planned again"
                );
            }
            if !fresh.is_empty() {
                planned.extend(fresh.iter().copied());
                return Some(fresh);
            }
        }
    }
}

/// The app's plan for the models a panic reloaded – the commands that put
/// back their ephemeral state.
pub(crate) type RecoveryPlan<A> =
    Arc<dyn Fn(&[<A as Core>::ModelKind]) -> Vec<<A as Core>::Event> + Send + Sync>;
