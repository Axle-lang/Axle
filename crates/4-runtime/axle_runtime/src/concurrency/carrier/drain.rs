//! What a carrier step takes off this carrier's inbox and turns into rows: the
//! handoffs its workers kicked, and the wakes its peers carried here.
//!
//! Every function here runs on the carrier that holds the rows it touches — a
//! worker or a peer only ever pushes onto the inbox ([`crate::inbox`]), and the
//! task table is this thread's own. The loans queue is the third drain, and
//! [`crate::loan::settle_round`] is its.

use alloc::sync::Arc;

use crate::inbox::with_existing_inbox;
use crate::task_table::{TaskEntry, WakeOutcome};
use crate::thread::{file_into_tasks, with_tasks};

/// Settle every handoff this carrier has been kicked for. `true` when at least
/// one row was filed as done.
///
/// One drain per posted step is enough because a kick is never the only thing that
/// makes progress: a handle whose worker has not finished yet is simply not in
/// the queue, and the task waiting on it stays parked until the round that
/// takes its kick. A handle that is no longer a `Handoff` row is dropped from
/// the queue and counted as settled all the same — it was consumed or cancelled
/// while the job ran, and leaving the count high would keep every later park of
/// this carrier on the long ceiling.
pub(crate) fn settle_round() -> bool {
    let Some(carrier_inbox) = with_existing_inbox(Arc::clone) else {
        return false;
    };
    let mut filed = false;
    for handle in carrier_inbox.drain() {
        let slot = with_tasks(|t| match t.get(&handle) {
            Some(TaskEntry::Handoff { slot }) => Some(Arc::clone(slot)),
            Some(TaskEntry::Thread(_))
            | Some(TaskEntry::Coro(_))
            | Some(TaskEntry::Done { .. })
            | Some(TaskEntry::Timer { .. })
            | Some(TaskEntry::Io(_))
            | Some(TaskEntry::PrimitiveWait(_))
            | Some(TaskEntry::Offload(_))
            | Some(TaskEntry::Stackful(_))
            // A loan is settled on the loans queue, never kicked: this queue
            // carries handoff handles only.
            | Some(TaskEntry::OnLoan)
            | None => None,
        })
        .flatten();
        let outcome = slot.and_then(|slot| slot.take());
        if let Some(outcome) = outcome {
            // The raise an error outcome carries is armed and captured here,
            // on the carrier that will consume it — the worker's own exception
            // slot died with its TLS.
            let (result, exception, result_drop) = outcome.into_parts();
            file_into_tasks(|t| {
                t.insert_settled(
                    handle,
                    TaskEntry::Done {
                        result,
                        exception,
                        result_drop,
                    },
                )
            });
            filed = true;
        }
        carrier_inbox.note_settled();
    }
    filed
}

/// Apply every wake a peer carried to this carrier. `true` when at least one
/// made a task runnable.
///
/// **Local by construction: a carried wake stops here.** It was posted to the
/// inbox its waiter named — this carrier's — so this is the table the block
/// is in; re-routing from here would bounce a handle between two carriers when
/// neither holds a row for it.
///
/// The verdict is read for the return value alone. `HeldElsewhere` and `Absent`
/// both mean this table could not make the task runnable, and neither has a
/// second carrier to try: whatever posted the wake resolved the address, and a
/// task whose block is nowhere is a task already gone.
pub(crate) fn wake_round() -> bool {
    let Some(carrier_inbox) = with_existing_inbox(Arc::clone) else {
        return false;
    };
    let mut woke = false;
    for handle in carrier_inbox.take_woken() {
        let applied =
            with_tasks(|t| t.wake_handle(handle) == WakeOutcome::Applied).unwrap_or(false);
        woke = woke || applied;
    }
    woke
}
