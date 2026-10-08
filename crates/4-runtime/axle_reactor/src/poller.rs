//! THIS thread's event queue: the handle the reactor arms and waits on, opened
//! on first use and shared with the one other thread that may wake a wait on it.
//!
//! [`crate::queue`] decides what is armed and drained; this file owns the queue
//! itself — who opens it, who may hold it, when it is released.

use std::sync::Arc;

use polling::Poller;

use crate::slot::Slot;

thread_local! {
    /// THIS thread's event queue. `Option`, because `Poller::new` can fail and
    /// a refusal must reach the program as a catchable throw at the operation
    /// that needed it, never as a panic crossing the C boundary.
    ///
    /// Shared, because another thread holds a clone for the length of a park to
    /// wake this one out of [`crate::queue::wait`] — see [`notifier`].
    static POLLER: Slot<Option<Arc<Poller>>> = const { Slot::new() };
}

/// Run `f` against this thread's queue, opening it on first use.
///
/// `None` means there is no queue, from either of two causes the callers answer
/// identically: the operating system refused to create it (the slot keeps the
/// refusal, so it is not retried on every arm), or thread-local storage did not
/// answer. Neither panics: [`crate::queue::Watch`] lets the operation that
/// needed the queue raise a throw the program can catch, where a panic would
/// cross the C boundary.
pub(crate) fn with_poller<R>(f: impl FnOnce(&Poller) -> R) -> Option<R> {
    POLLER
        .try_with(|slot| slot.with(open_poller, |p| p.as_deref().map(f)))
        .ok()
        .flatten()
}

fn open_poller() -> Option<Arc<Poller>> {
    Poller::new().ok().map(Arc::new)
}

/// A handle another thread wakes THIS thread's [`crate::queue::wait`] with, or
/// `None` when this thread has no queue.
///
/// The clone keeps the queue's descriptor open after the thread's teardown for
/// as long as it is held, so a late notify lands on a live descriptor rather
/// than on one the operating system reassigned.
pub(crate) fn notifier() -> Option<Arc<Poller>> {
    POLLER
        .try_with(|slot| {
            // Cloned for another thread to hold: the shared ownership a
            // notifier is.
            slot.with(open_poller, |p| p.clone())
        })
        .ok()
        .flatten()
}

/// Release THIS thread's handle on its queue; a notifier another thread still
/// holds keeps the descriptor open until it lets go.
pub(crate) fn teardown() {
    let _ = POLLER.try_with(Slot::clear);
}
