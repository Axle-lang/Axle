//! An OS thread as the task table files it: the platform's join handle, and
//! what its end owes the frames that wait for it and the thread that filed it.
//!
//! [`crate::os_thread`] is a leaf and knows nothing of waiting; this is the
//! layer above it that does, and it is a module of its own (`thread_finish`)
//! that names neither `thread` nor `task_table`: the table holds a handle and
//! the thread module builds one, so both import this.
//!
//! The end reaches [`crate::os_thread::spawn_then`] as a hook, and the hook
//! drains [`FinishState`] — the one lock a waiter's test and a waiter's
//! registration share. The fact "the body has ended" is the join handle's own
//! flag, published before the hook takes that lock, so a waiter that looked
//! earlier is on the list the hook drains and one that looks later reads the
//! flag.
//!
//! Entry: [`ThreadHandle::spawn`]. Exit: the hook has woken every waiter and
//! nudged the filer, once, and the state holds neither.

use std::sync::Arc;

use crate::handle_bind::{self, HandleOwner};
use crate::inbox::CarrierInbox;
use crate::os_thread::{self, JoinHandle, Panicked};
use crate::sync::Mutex;
use crate::task::tcb::current_task_handle;
use crate::wait::{self, wait_until, Poll, WaitList};

/// Who is owed a body's end.
struct FinishState {
    /// Frames and tasks waiting in [`ThreadHandle::wait_finished`].
    waiters: WaitList,
    /// The thread that filed this body, owed a nudge so its loop looks at its
    /// table again, and counted running on its inbox until then.
    filer: Option<Arc<CarrierInbox>>,
}

/// A running OS thread and everything its end is owed.
///
/// Dropping one without joining detaches the thread, as [`JoinHandle`] does.
pub(crate) struct ThreadHandle<T> {
    thread: JoinHandle<T>,
    /// Shared with the thread's end hook, which outlives this handle when it is
    /// dropped unjoined.
    finish: Arc<Mutex<FinishState>>,
}

impl<T: Send + 'static> ThreadHandle<T> {
    /// Run `body` on a new OS thread. `None` when the platform refused to create
    /// it — see [`os_thread::spawn`].
    pub(crate) fn spawn<F>(name: &str, body: F) -> Option<Self>
    where
        F: FnOnce() -> T + Send + 'static,
    {
        let finish = Arc::new(Mutex::new(FinishState {
            waiters: WaitList::new(),
            filer: None,
        }));
        let ending = Arc::clone(&finish);
        let thread = os_thread::spawn_then(name, body, move || announce_end(&ending))?;
        Some(Self { thread, finish })
    }
}

impl<T> ThreadHandle<T> {
    /// `false` while the body is still running.
    pub(crate) fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    /// Owe `filer` — the thread that filed this body — a nudge when it ends, and
    /// count the body running on its inbox until then. Nothing is registered when
    /// the body has already ended, or when a filer is already owed: a body has
    /// one filer, and replacing it would leave the first one's count up for good,
    /// since only the filer the end finds is uncounted.
    pub(crate) fn watch_finish(&self, filer: Arc<CarrierInbox>) {
        let mut state = self.finish.lock();
        if self.thread.is_finished() || state.filer.is_some() {
            return;
        }
        filer.note_thread_running();
        state.filer = Some(filer);
    }

    /// Wait until the body has ended, so the join that follows returns at once.
    ///
    /// The wait every primitive of the runtime makes ([`wait_until`]): a task
    /// parks on the body's waiter list and a plain frame drives its loop on its
    /// inbox, so the end reaches either as soon as it happens and neither holds
    /// a thread a carrier needs.
    ///
    /// A task no carrier owns has no route a wake from this body's thread could
    /// take to it ([`HandleOwner::Unbound`]), so it polls the end on a timer
    /// instead: a lost wake there would be a join that never returns.
    pub(crate) fn wait_finished(&self) {
        if current_task_handle().is_some_and(|handle| !is_carrier_owned(handle)) {
            wait::wait_by_polling(|| self.is_finished());
            return;
        }
        wait_until(
            Arc::as_ref(&self.finish),
            |state| &mut state.waiters,
            |_state| {
                if self.thread.is_finished() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            },
        );
    }

    /// Wait for the body and take its value; `Err` when it panicked.
    pub(crate) fn join(self) -> Result<T, Panicked> {
        self.thread.join()
    }
}

/// The body's last step, on its own thread: wake what waited, nudge who filed.
fn announce_end(finish: &Mutex<FinishState>) {
    let (waiters, filer) = {
        let mut state = finish.lock();
        (state.waiters.drain(), state.filer.take())
    };
    // With the lock released: a waiter's wake takes other locks, and the woken
    // waiter takes this one on its way back in.
    wait::wake_all(waiters);
    if let Some(filer) = filer {
        filer.thread_ended();
    }
}

/// Whether a wake for `handle` can be routed to its row from any thread.
fn is_carrier_owned(handle: i64) -> bool {
    matches!(handle_bind::owner_of(handle), Some(HandleOwner::Carrier(_)))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::*;

    /// How long a test waits for a registration it is certain will happen: it
    /// bounds the *broken* run, so a missing one is a red test and not a hang.
    const REGISTRATION_BUDGET: Duration = Duration::from_secs(5);

    /// A frame that joins a running body registers on its waiter list and is
    /// woken by the body's end; a join that polled — or registered nowhere —
    /// leaves the list empty and the test times out on it.
    #[test]
    fn test_a_frame_joining_a_running_body_registers_and_is_woken() {
        let (release, gate) = mpsc::channel::<()>();
        let h = ThreadHandle::spawn("", move || {
            let _ = gate.recv();
            5i64
        })
        .expect("the platform creates a thread");
        let finish = Arc::clone(&h.finish);
        let joiner = std::thread::spawn(move || {
            h.wait_finished();
            h.join()
        });
        let started = Instant::now();
        while finish.lock().waiters.is_empty() {
            assert!(
                started.elapsed() < REGISTRATION_BUDGET,
                "the joining frame never registered on the body's waiter list"
            );
            std::thread::yield_now();
        }
        release.send(()).expect("the body is still receiving");
        assert!(matches!(
            joiner.join().expect("the joiner thread joins"),
            Ok(5)
        ));
        assert_eq!(
            finish.lock().waiters.len(),
            0,
            "the body's end must leave no waiter behind"
        );
    }

    /// A join on a body that already ended does not register anywhere: the flag
    /// answers, and a registration nobody would drain would be a leaked waiter.
    #[test]
    fn test_a_frame_joining_an_ended_body_registers_nowhere() {
        let h = ThreadHandle::spawn("", || 4i64).expect("the platform creates a thread");
        let started = Instant::now();
        while !h.is_finished() {
            assert!(
                started.elapsed() < REGISTRATION_BUDGET,
                "the body never ended"
            );
            std::thread::yield_now();
        }
        h.wait_finished();
        assert_eq!(h.finish.lock().waiters.len(), 0);
        assert!(matches!(h.join(), Ok(4)));
    }

    /// A filed body is counted running on its filer's inbox until it ends, so the
    /// filer's park waits on that inbox; and one already ended is never counted,
    /// or the count would stay up for good.
    #[test]
    fn test_a_filed_body_is_counted_running_until_it_ends() {
        let (release, gate) = mpsc::channel::<()>();
        let h = ThreadHandle::spawn("", move || {
            let _ = gate.recv();
        })
        .expect("the platform creates a thread");
        let inbox = Arc::new(CarrierInbox::new());
        h.watch_finish(Arc::clone(&inbox));
        assert!(inbox.has_outstanding(), "a running body is outstanding");
        release.send(()).expect("the body is still receiving");
        let started = Instant::now();
        while inbox.has_outstanding() {
            assert!(
                started.elapsed() < REGISTRATION_BUDGET,
                "the body's end never uncounted it"
            );
            std::thread::yield_now();
        }
        assert!(h.is_finished());

        let late = Arc::new(CarrierInbox::new());
        h.watch_finish(Arc::clone(&late));
        assert!(
            !late.has_outstanding(),
            "a body that had already ended was counted running"
        );
        assert!(h.join().is_ok());
    }

    /// A second filer is refused: it is not counted, and the first stays owed,
    /// so the end uncounts exactly the one that was counted. Replacing the filer
    /// would leave the first inbox counting a body nothing would ever uncount.
    #[test]
    fn test_a_second_filer_is_ignored_and_the_first_is_uncounted_at_the_end() {
        let (release, gate) = mpsc::channel::<()>();
        let h = ThreadHandle::spawn("", move || {
            let _ = gate.recv();
        })
        .expect("the platform creates a thread");
        let first = Arc::new(CarrierInbox::new());
        let second = Arc::new(CarrierInbox::new());
        h.watch_finish(Arc::clone(&first));
        h.watch_finish(Arc::clone(&second));
        assert!(first.has_outstanding());
        assert!(
            !second.has_outstanding(),
            "a second filer was counted running"
        );
        release.send(()).expect("the body is still receiving");
        let started = Instant::now();
        while first.has_outstanding() {
            assert!(
                started.elapsed() < REGISTRATION_BUDGET,
                "the body's end never uncounted its filer"
            );
            std::thread::yield_now();
        }
        assert!(h.join().is_ok());
    }
}
