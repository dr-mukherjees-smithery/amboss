//! A future driven by its own wakers: polled first on the thread that
//! emits, then on the thread that wakes it – the runtime's, which answered
//! the change –, and its output handed on once. No thread of its own and
//! no executor: an emitted event's answer reaches the shell from the thread
//! that made the change, the moment it was made.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Wake, Waker};

use crate::{NotMade, caught};

/// Nobody polls it; a wake polls it here.
const IDLE: u8 = 0;
/// A thread polls it now.
const POLLING: u8 = 1;
/// A wake came while a thread polled it: that thread polls it once more.
const WOKEN: u8 = 2;
/// Its output was handed on: nothing polls it again.
const DONE: u8 = 3;

/// Drives `future` to its end and hands its output to `deliver`, exactly
/// once: the output, or why there is none – the future panicked, or it was
/// dropped unfinished (every waker gone, so nothing can wake it again). The
/// first poll runs before this returns; `deliver` may run then too.
pub(crate) fn drive<F, D>(future: F, deliver: D)
where
    F: Future + Send + 'static,
    D: FnOnce(Result<F::Output, NotMade>) + Send + 'static,
{
    let driven = Arc::new(Driven {
        state: AtomicU8::new(IDLE),
        inner: Mutex::new(Inner {
            future: Some(Box::pin(future)),
            deliver: Some(deliver),
        }),
    });
    driven.wake();
}

struct Driven<F: Future, D: FnOnce(Result<F::Output, NotMade>)> {
    state: AtomicU8,
    /// Locked only by the thread that holds the `POLLING` state – and at
    /// the drop, which no other thread can reach.
    inner: Mutex<Inner<F, D>>,
}

struct Inner<F, D> {
    future: Option<Pin<Box<F>>>,
    deliver: Option<D>,
}

impl<F, D> Wake for Driven<F, D>
where
    F: Future + Send + 'static,
    D: FnOnce(Result<F::Output, NotMade>) + Send + 'static,
{
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        loop {
            match self.state.load(Ordering::Acquire) {
                IDLE => {
                    if self
                        .state
                        .compare_exchange(IDLE, POLLING, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        self.poll_until_pending_or_done();
                        return;
                    }
                }
                POLLING => {
                    if self
                        .state
                        .compare_exchange(POLLING, WOKEN, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        return;
                    }
                }
                _ => return,
            }
        }
    }
}

impl<F, D> Driven<F, D>
where
    F: Future + Send + 'static,
    D: FnOnce(Result<F::Output, NotMade>) + Send + 'static,
{
    /// Polls while wakes come during the poll; hands the output on once it
    /// is ready. Only the thread that set `POLLING` runs it.
    fn poll_until_pending_or_done(self: &Arc<Self>) {
        let waker = Waker::from(Arc::clone(self));
        let mut context = Context::from_waker(&waker);
        loop {
            let polled = {
                let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
                match inner.future.as_mut() {
                    // Unreachable: a future is taken only with `DONE` set.
                    None => return,
                    Some(future) => caught(|| future.as_mut().poll(&mut context)),
                }
            };
            match polled {
                Ok(Poll::Pending) => {
                    if self
                        .state
                        .compare_exchange(POLLING, IDLE, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        return;
                    }
                    // Woken during the poll: poll once more.
                    self.state.store(POLLING, Ordering::Release);
                }
                Ok(Poll::Ready(output)) => return self.finish(Ok(output)),
                Err(panicked) => return self.finish(Err(panicked)),
            }
        }
    }

    /// The end: the future dropped, the output handed on – both outside
    /// the lock, as `deliver` calls into the shell.
    fn finish(&self, ended: Result<F::Output, NotMade>) {
        self.state.store(DONE, Ordering::Release);
        let (future, deliver) = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            (inner.future.take(), inner.deliver.take())
        };
        drop(future);
        if let Some(deliver) = deliver
            && caught(|| deliver(ended)).is_err()
        {
            log::error!("handing an emitted event's answer to the shell panicked");
        }
    }
}

impl<F: Future, D: FnOnce(Result<F::Output, NotMade>)> Drop for Driven<F, D> {
    /// Every waker is gone and the future never ended: nothing can wake it
    /// again, so the shell is told the call was not made rather than
    /// waiting for ever.
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(PoisonError::into_inner);
        drop(inner.future.take());
        if let Some(deliver) = inner.deliver.take()
            && caught(|| {
                deliver(Err(NotMade::new(
                    "the runtime dropped the answer unanswered",
                )))
            })
            .is_err()
        {
            log::error!("handing a dropped answer to the shell panicked");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A future that is pending until `open` is called from another thread.
    #[derive(Default)]
    struct Gate {
        state: Mutex<(bool, Option<Waker>)>,
    }

    impl Gate {
        fn open(&self) {
            let waker = {
                let mut state = self.state.lock().expect("gate");
                state.0 = true;
                state.1.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        }

        async fn passed(self: Arc<Self>) -> u8 {
            std::future::poll_fn(|context| {
                let mut state = self.state.lock().expect("gate");
                if state.0 {
                    Poll::Ready(7)
                } else {
                    state.1 = Some(context.waker().clone());
                    Poll::Pending
                }
            })
            .await
        }
    }

    // Scenario: a ready future is handed on before `drive` returns, on the
    // calling thread, once.
    #[test]
    fn a_ready_future_is_handed_on_at_once() {
        let (told, heard) = mpsc::channel();
        drive(async { 3 }, move |ended| {
            told.send(ended.ok()).expect("heard");
        });
        assert_eq!(heard.try_recv().expect("handed on at once"), Some(3));
        assert!(heard.try_recv().is_err());
    }

    // Scenario: a pending future is handed on by the thread that wakes it,
    // once, however often it is woken after.
    #[test]
    fn a_pending_future_is_handed_on_by_its_waker() {
        let gate = Arc::new(Gate::default());
        let (told, heard) = mpsc::channel();
        drive(Arc::clone(&gate).passed(), move |ended| {
            told.send(ended.ok()).expect("heard");
        });
        assert!(heard.try_recv().is_err(), "nothing before the gate opens");

        std::thread::spawn(move || {
            gate.open();
            gate.open();
        })
        .join()
        .expect("the waking thread");
        assert_eq!(
            heard
                .recv_timeout(Duration::from_secs(5))
                .expect("handed on"),
            Some(7)
        );
        assert!(heard.try_recv().is_err(), "handed on once");
    }

    // Scenario: a future that panics is handed on as not made; one that is
    // dropped unfinished – no waker kept – too.
    #[test]
    fn a_panic_or_a_dropped_future_is_not_made() {
        let (told, heard) = mpsc::channel();
        let panicking = told.clone();
        drive(
            async {
                if true {
                    panic!("the change panicked");
                }
            },
            move |ended| {
                panicking.send(ended.err().map(|not| not.0)).expect("heard");
            },
        );
        let reason = heard.try_recv().expect("handed on").expect("not made");
        assert!(reason.contains("the change panicked"), "{reason}");

        drive(std::future::pending::<()>(), move |ended| {
            told.send(ended.err().map(|not| not.0)).expect("heard");
        });
        let reason = heard.try_recv().expect("handed on").expect("not made");
        assert!(reason.contains("dropped"), "{reason}");
    }
}
