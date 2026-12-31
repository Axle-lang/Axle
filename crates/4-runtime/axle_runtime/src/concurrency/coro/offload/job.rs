//! One blocking job, from the queue to the outcome its waiter reads.
//!
//! Entry: a [`Job`] and the [`Completion`] that says where its outcome goes. Exit: one
//! outcome per job, whether it ran, panicked, was refused by a full queue or was skipped
//! because nobody waits for it; no raise is left on the worker's exception slot.

use alloc::sync::Arc;
use std::panic::{self, AssertUnwindSafe};

use axle_common::lang::exception_name as exception_class_name;

use super::outcome::{OffloadOutcome, OffloadSlot};
use crate::coro_scheduler;
use crate::inbox::CarrierInbox;

/// A blocking job as the pool runs it: it returns the outcome the worker
/// publishes into the submitter's slot.
pub(super) type Job = Box<dyn FnOnce() -> OffloadOutcome + Send + 'static>;

/// Where a completed job's outcome lands, and who is told about it: the
/// process-wide completion condvar for a coroutine client, one carrier's own
/// inbox, by handle, for a handoff.
pub(super) enum Completion {
    /// [`crate::coro::register_offload`]'s client: publish, then broadcast the
    /// process-wide completion condvar.
    Broadcast(Arc<OffloadSlot>),
    /// [`crate::blocker::handoff::submit`]'s client: publish, then push `handle` onto
    /// the submitting carrier's inbox and notify it.
    Kick {
        slot: Arc<OffloadSlot>,
        inbox: Arc<CarrierInbox>,
        handle: i64,
    },
}

impl Completion {
    /// Whether this completion is announced on the pool's completion condvar. A kick wakes
    /// one inbox instead, so counting it in `in_flight` would leave
    /// `Pool::has_pending` true with nobody to notify.
    pub(super) fn broadcasts(&self) -> bool {
        matches!(self, Completion::Broadcast(_))
    }

    fn slot(&self) -> &Arc<OffloadSlot> {
        match self {
            Completion::Broadcast(slot) | Completion::Kick { slot, .. } => slot,
        }
    }

    /// Whether anyone can still read the outcome: somebody besides this job owns the slot.
    ///
    /// The submitter holds its share before the job is queued, and drops it when it takes
    /// the outcome or gives the wait up. Nobody clones the job's own share, so a slot left
    /// to the job alone stays that way.
    fn is_awaited(&self) -> bool {
        Arc::strong_count(self.slot()) > 1
    }

    /// Run `job` on this worker, or drop it unrun when its wait was given up before it
    /// started: it would hold a worker for nobody. What the job captured is released here
    /// either way, under the same guards as its run.
    ///
    /// The exception slot is drained on both sides of the job, so no job starts under
    /// another's raise. A panic is caught and funnelled into an error outcome: unwinding
    /// would lose the worker for good and leave the slot unpublished, its awaiter waiting
    /// forever.
    pub(super) fn run_if_awaited(&self, job: Job) -> OffloadOutcome {
        let awaited = self.is_awaited();
        discard_stray_raise();
        let ran = panic::catch_unwind(AssertUnwindSafe(move || match awaited {
            true => job(),
            false => OffloadOutcome::ok(0),
        }));
        discard_stray_raise();
        ran.unwrap_or_else(|_| {
            OffloadOutcome::err(
                exception_class_name::ILLEGAL_STATE,
                "offload worker panicked".to_string(),
            )
        })
    }

    /// Publish the outcome, then announce it. In that order, so whoever wakes
    /// on the announcement already has a result to read.
    pub(super) fn finish(self, outcome: OffloadOutcome) {
        match self {
            Completion::Broadcast(slot) => slot.publish(outcome),
            Completion::Kick {
                slot,
                inbox,
                handle,
            } => {
                slot.publish(outcome);
                inbox.kick(handle);
            }
        }
    }
}

/// A queued job paired with where its result goes.
pub(super) struct JobEnvelope {
    pub(super) job: Job,
    pub(super) completion: Completion,
}

/// Take whatever raise this worker's slot holds and free it: no awaiter will
/// ever be shown it, and dropping the capture unfreed would leak a user
/// exception object.
fn discard_stray_raise() {
    if let Some(stray) = coro_scheduler::capture_pending() {
        // SAFETY: just taken off this worker's own slot, so it is neither
        // re-stashed nor delivered to a catch — it is abandoned.
        unsafe { stray.discard() };
    }
}
