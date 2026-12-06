//! This thread's inbox: the one slot holding it, built on first use, adopted at
//! carrier boot and released at thread end.
//!
//! Entry: [`current_inbox`] mints the inbox on the first handoff, the first wait
//! a plain frame makes or the first OS thread it files. Exit: [`teardown`]
//! releases it; a job still running holds its own `Arc`.

use alloc::sync::Arc;

use crate::lazy_slot::LazySlot;

use super::mailbox::CarrierInbox;

thread_local! {
    /// This thread's inbox, built on first use. A [`LazySlot`] so the slot has
    /// no drop glue — see [`crate::lazy_slot`].
    static INBOX: LazySlot<Arc<CarrierInbox>> = const { LazySlot::new() };
}

/// This thread's inbox, built on first use.
///
/// The closure form rather than a returned `Arc`, so no caller clones one it
/// does not need.
fn with_inbox<R>(f: impl FnOnce(&Arc<CarrierInbox>) -> R) -> R {
    INBOX.with(|slot| slot.with(|| Arc::new(CarrierInbox::new()), |inbox| f(&*inbox)))
}

/// This thread's inbox, cloning the `Arc` for whatever must reach the thread
/// later: a handoff's job, a frame's waiter, the end of a thread it filed.
pub(crate) fn current_inbox() -> Arc<CarrierInbox> {
    with_inbox(Arc::clone)
}

/// Adopt `inbox` as this thread's, and return the one it is using.
///
/// The registry routes results to the inbox it names, so the thread must drain
/// that one. A thread that already has an inbox keeps it and the argument is
/// drained by nobody — why a peer installs before anything can build one.
pub(crate) fn install(inbox: Arc<CarrierInbox>) -> Arc<CarrierInbox> {
    INBOX.with(|slot| slot.with(|| Arc::clone(&inbox), |current| Arc::clone(&*current)))
}

/// Run `f` against this thread's inbox **if it has one**, without building it.
/// `None` on a carrier that has never submitted a handoff, which is the answer
/// [`crate::coro_scheduler::idle_park::park_with_cap`] needs: an inbox nobody submitted to
/// has nothing to wake it.
pub(crate) fn with_existing_inbox<R>(f: impl FnOnce(&Arc<CarrierInbox>) -> R) -> Option<R> {
    INBOX.with(|slot| slot.with_existing(|inbox| f(&*inbox)))
}

/// Release this thread's inbox.
///
/// Called at the end of a thread the runtime spawned: a [`LazySlot`] releases
/// nothing on its own. A job still running holds its own `Arc`.
pub(crate) fn teardown() {
    INBOX.with(|slot| slot.clear());
}
