//! Reactor advance: attempts the IO futures the last park or look reported
//! ready and files each outcome back into the task table.
//!
//! Readiness is the only thing that ever attempts a pending IO future again. A
//! key the queue no longer watches is one no later round can be told about, so
//! every path here settles such a future `Done`, with a raise of its own, rather
//! than filing it back to park for good.
//!
//! Entry: the thread-local [`READY`] set. Exit: every ready future settled or
//! re-armed, the table borrow never held across an attempt or a raise.

use core::mem;

use axle_common::lang::exception_name;

use crate::coro::types::ResultDrop;
use crate::coro::IoPollable;
use crate::io_poller::{self, disarm_key, forget_dropped, rearm, Armed};
use crate::lazy_slot::LazySlot;
use crate::marshal;
use crate::task_table::TaskEntry;
use crate::thread::{file_into_tasks, with_tasks};

use super::capture::{capture_done, settle_io};
use super::messages::ORPHANED_REGISTRATION_MESSAGE;

thread_local! {
    /// The IO handles the last park or budgeted look found ready, drained by
    /// the next [`advance_io_round`]. Per thread: each event loop parks and
    /// advances in its own order, so one thread's set never clobbers another's.
    ///
    /// In a [`LazySlot`] because a `Vec` has a destructor, and a thread-local
    /// that must be dropped costs every binary its floor (see
    /// [`crate::lazy_slot`]); [`teardown`] returns it.
    pub(super) static READY: LazySlot<Vec<i64>> = const { LazySlot::new() };
}

/// Return this thread's ready set. Called by
/// [`crate::thread_teardown::run`]; a thread that never parked has none.
pub(crate) fn teardown() {
    READY.with(|s| s.clear());
}

/// Attempt only the IO futures the last park or budgeted look reported ready.
/// Each is taken out of the table for its non-blocking attempt — the loop is
/// the only driver, so nothing observes the gap — then settled `Done` (its key
/// released) or re-armed and reinserted on `WouldBlock`. A refused re-arm means
/// the queue dropped the whole descriptor, so its other keys are settled too.
/// Returns `true` when anything completed.
///
/// **A pending IO future is filed back only while the queue still watches its
/// key.** Every key is armed when filed; only this round's refused re-arm can
/// drop one afterwards, so the guard sits at the reinsertion, independent of
/// the order the keys are processed in.
pub(crate) fn advance_io_round() -> bool {
    let ready = READY.with(|s| s.with_existing(mem::take).unwrap_or_default());
    if ready.is_empty() {
        return false;
    }
    // A stale id — settled or cancelled since the park — is skipped.
    let taken: Vec<(i64, Box<dyn IoPollable>)> = with_tasks(|table| {
        ready
            .into_iter()
            .filter_map(|id| table.remove_io(id).map(|io| (id, io)))
            .collect()
    })
    .unwrap_or_default();
    // The syscall and the re-arm run with the table released.
    let mut progressed = false;
    // Settled after the attempts, so their table borrow runs apart from the
    // raise that produced them.
    let mut orphaned: Vec<i64> = Vec::new();
    let outcomes: Vec<KeyedEntry> = taken
        .into_iter()
        .map(|(id, io)| {
            let interest = io.interest();
            match settle_io(io) {
                // Spurious / partial: re-arm the oneshot so it fires again.
                TaskEntry::Io(io) => match rearm(id, interest) {
                    Armed::Watching => (id, TaskEntry::Io(io)),
                    // The queue dropped the whole descriptor: this key settles
                    // here, its siblings in `settle_orphaned_io` below.
                    Armed::Unwatched => {
                        orphaned.extend(forget_dropped(interest.socket));
                        marshal::raise(
                            exception_name::ILLEGAL_STATE,
                            ORPHANED_REGISTRATION_MESSAGE,
                        );
                        progressed = true;
                        (id, capture_done(0, ResultDrop::None))
                    }
                },
                // Its own key only: a sibling on the same handle stays armed.
                done => {
                    disarm_key(id, interest.socket);
                    progressed = true;
                    (id, done)
                }
            }
        })
        .collect();
    settle_orphaned_io(orphaned);
    progressed |= settle_unwatched_outcomes(outcomes);
    progressed
}

/// Take every key the queue dropped with a refused re-arm's descriptor out of
/// the table and settle it `Done`, waking its awaiter.
///
/// Only a key still filed as `Io` is settled: one also ready this round is in
/// the round's outcomes, caught by [`settle_unwatched_outcomes`]' guard.
///
/// Each orphan gets **its own** raise, outside any table borrow:
/// `capture_done` drains the slot on every call, so one shared raise would
/// leave every sibling but the first with a plain success.
///
/// The removed operations are dropped after the table borrow is released:
/// dropping one releases its share of a descriptor and may run any `Drop`,
/// which must not find the table borrowed.
pub(crate) fn settle_orphaned_io(orphaned: Vec<i64>) {
    let (keys, operations): (Vec<i64>, Vec<Box<dyn IoPollable>>) = with_tasks(|table| {
        orphaned
            .into_iter()
            .filter_map(|key| table.remove_io(key).map(|io| (key, io)))
            .unzip()
    })
    .unwrap_or_default();
    drop(operations);
    if keys.is_empty() {
        return;
    }
    let settled: Vec<KeyedEntry> = keys
        .into_iter()
        .map(|key| {
            marshal::raise(exception_name::ILLEGAL_STATE, ORPHANED_REGISTRATION_MESSAGE);
            (key, capture_done(0, ResultDrop::None))
        })
        .collect();
    file_into_tasks(|table| {
        for (key, entry) in settled {
            table.insert_settled(key, entry);
        }
    });
}

/// A task-table row: the key it is filed under, paired with the entry itself.
/// The unit a round's ledger is made of, from the attempt that produces it to
/// the insert that files it.
type KeyedEntry = (i64, TaskEntry);

/// File the round's outcomes back into the table — every one as it came, except
/// a pending `Io` whose key the queue no longer watches, which settles `Done`
/// with a raise of its own (see the module header). Asked of the queue at the
/// reinsertion, so the round's key order does not matter.
///
/// Answers whether any outcome was settled for want of a watch, an orphaned
/// registration. One raise per key, outside the borrow, as in
/// [`settle_orphaned_io`].
#[must_use = "an orphaned registration settled here is progress the round must report"]
fn settle_unwatched_outcomes(outcomes: Vec<KeyedEntry>) -> bool {
    let (live, dropped): (Vec<KeyedEntry>, Vec<KeyedEntry>) = outcomes
        .into_iter()
        .partition(|(id, entry)| !matches!(entry, TaskEntry::Io(_)) || io_poller::is_armed(*id));
    let any_dropped = !dropped.is_empty();
    let settled: Vec<KeyedEntry> = dropped
        .into_iter()
        .map(|(id, _)| {
            marshal::raise(exception_name::ILLEGAL_STATE, ORPHANED_REGISTRATION_MESSAGE);
            (id, capture_done(0, ResultDrop::None))
        })
        .collect();
    file_into_tasks(|table| {
        for (id, entry) in live.into_iter().chain(settled) {
            table.insert_settled(id, entry);
        }
    });
    any_dropped
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{settle_orphaned_io, settle_unwatched_outcomes};
    use crate::coro::{IoPollable, PollInterest};
    use crate::task_table::TaskEntry;
    use crate::thread::with_tasks;

    /// A pending IO future that never completes on its own — the shape the task
    /// table holds for a task parked on a socket.
    struct Pending;

    impl IoPollable for Pending {
        fn interest(&self) -> PollInterest {
            never_ready_interest()
        }

        fn try_complete(&mut self) -> Option<i64> {
            None
        }
    }

    fn never_ready_interest() -> PollInterest {
        PollInterest {
            socket: 0,
            write: false,
        }
    }

    /// An operation whose `Drop` reaches for the task table, as one releasing a
    /// stream that files a wake would.
    struct ReentersOnDrop {
        reached: &'static AtomicBool,
    }

    impl IoPollable for ReentersOnDrop {
        fn interest(&self) -> PollInterest {
            never_ready_interest()
        }

        fn try_complete(&mut self) -> Option<i64> {
            None
        }
    }

    impl Drop for ReentersOnDrop {
        fn drop(&mut self) {
            let reached = with_tasks(|_| ()).is_some();
            self.reached.store(reached, Ordering::SeqCst);
        }
    }

    /// The removed operation is dropped outside the table borrow, so a `Drop`
    /// that reaches for the table finds it free.
    #[test]
    fn test_settle_orphaned_io_drops_the_operation_outside_the_table_borrow() {
        const KEY: i64 = 0xC_2001;
        static REACHED: AtomicBool = AtomicBool::new(false);

        assert!(
            with_tasks(|table| {
                table.insert_io(KEY, Box::new(ReentersOnDrop { reached: &REACHED }));
            })
            .is_some(),
            "this thread must have a task table to file the pending IO into"
        );

        settle_orphaned_io(vec![KEY]);

        assert!(
            REACHED.load(Ordering::SeqCst),
            "the operation's Drop ran while the task table was still borrowed"
        );
    }

    /// Every key the queue dropped with the descriptor is settled `Done`, not
    /// left `Io`.
    #[test]
    fn test_settle_orphaned_io_marks_every_sibling_done() {
        const FIRST: i64 = 0xC_0001;
        const SECOND: i64 = 0xC_0002;

        assert!(
            with_tasks(|table| {
                table.insert_io(FIRST, Box::new(Pending));
                table.insert_io(SECOND, Box::new(Pending));
            })
            .is_some(),
            "this thread must have a task table to file the pending IO into"
        );

        settle_orphaned_io(vec![FIRST, SECOND]);

        let all_done = with_tasks(|table| {
            [FIRST, SECOND]
                .into_iter()
                .all(|key| matches!(table.get(&key), Some(TaskEntry::Done { .. })))
        });
        assert_eq!(
            all_done,
            Some(true),
            "an orphaned waiter is still pending, so no round can ever advance it"
        );
    }

    /// Every orphaned waiter carries a raise of **its own**, not a plain
    /// success.
    ///
    /// A shared raise would be claimed by the first waiter, leaving its
    /// siblings `Done { exception: None }` — which a bare `Done` check misses.
    #[test]
    fn test_settle_orphaned_io_gives_every_sibling_its_own_exception() {
        const FIRST: i64 = 0xC_1001;
        const SECOND: i64 = 0xC_1002;

        assert!(
            with_tasks(|table| {
                table.insert_io(FIRST, Box::new(Pending));
                table.insert_io(SECOND, Box::new(Pending));
            })
            .is_some(),
            "this thread must have a task table to file the pending IO into"
        );

        settle_orphaned_io(vec![FIRST, SECOND]);

        for key in [FIRST, SECOND] {
            let raised = with_tasks(|table| {
                matches!(
                    table.get(&key),
                    Some(TaskEntry::Done {
                        exception: Some(_),
                        ..
                    })
                )
            });
            assert_eq!(
                raised,
                Some(true),
                "{key:#x} settled without a raise of its own — its awaiter reads a success \
                 it was never given"
            );
        }
    }

    /// A pending `Io` whose key the queue no longer watches is settled, not
    /// filed back.
    ///
    /// The guard asks the queue rather than tracking how the key left, so it
    /// catches the key however it got there.
    #[test]
    fn test_an_io_outcome_whose_key_is_not_armed_settles_done_with_a_raise() {
        const DROPPED: i64 = 0xE_0001;

        // Nothing arms this key on this thread's queue.
        let progressed =
            settle_unwatched_outcomes(vec![(DROPPED, TaskEntry::Io(Box::new(Pending)))]);

        assert!(
            progressed,
            "settling a future no event can reach is progress the loop must see"
        );
        let settled = with_tasks(|table| {
            matches!(
                table.get(&DROPPED),
                Some(TaskEntry::Done {
                    exception: Some(_),
                    ..
                })
            )
        });
        assert_eq!(
            settled,
            Some(true),
            "an unwatched pending IO was filed back as a future no round can advance"
        );
    }
}
