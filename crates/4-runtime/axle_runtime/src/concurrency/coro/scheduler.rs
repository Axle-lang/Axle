//! The event loop's engine room — IO advancement and the idle park.
//! [`crate::coro`] owns the `extern "C"` surface and the consume protocol, and
//! the coroutine resume round lives in [`crate::coro_round`], which drives this
//! module's [`advance_io_round`] and settle helpers. Readiness comes from the
//! persistent [`crate::io_poller`] (epoll / kqueue / event ports / IOCP):
//! a park wakes on the exact fds that fired, and [`advance_io_round`]
//! attempts only those — O(ready), never a rescan of every pending fd.
//!
//! Readiness is therefore the only thing that ever attempts a pending IO
//! future again. A key the queue no longer watches is one no later round can
//! be told about, so every path here settles such a future `Done`, with a
//! raise of its own, rather than filing it back to park for good.

use std::mem;
use std::panic::{self, AssertUnwindSafe};

use axle_common::lang::exception_name;

use crate::coro::types::ResultDrop;
use crate::coro::{IoPollable, StashedException};
use crate::handle_bind::{mint_handle, HandleOwner};
use crate::io_poller::{disarm_key, forget_dropped, rearm, Armed};
use crate::lazy_slot::LazySlot;
use crate::task_table::TaskEntry;
use crate::thread::{file_into_tasks, with_tasks};
use crate::{exception, io_poller, marshal};

#[path = "idle_park.rs"]
mod idle_park;

pub(crate) use idle_park::{park_idle, park_idle_until};

/// The raise a pending IO future carries when the event queue dropped its
/// descriptor's registration: the operation was abandoned, and no later
/// readiness event can report it ready. Every key that loses its registration
/// carries one of its own — see [`settle_orphaned_io`] and [`file_outcomes`].
const ORPHANED_REGISTRATION_MESSAGE: &str =
    "async IO: the event queue dropped this socket's registration";

/// The raise an IO future carries when the event queue refused to watch its
/// socket at registration, so nothing could ever report it ready.
pub(crate) const UNWATCHABLE_SOCKET_MESSAGE: &str =
    "async IO: the event queue would not watch this socket";

/// The raise an IO future carries when its completion attempt panicked: the
/// panic is caught before it reaches the `extern "C"` await boundary, and the
/// awaiter receives this instead.
const COMPLETION_PANICKED_MESSAGE: &str = "async IO: an operation panicked while completing";

thread_local! {
    /// The IO handles this thread's most recent [`idle_park::park_with_cap`] or
    /// [`look_at_reactor_on_budget`] found ready, drained by the next
    /// [`advance_io_round`]. Thread-local, not
    /// global: each event-loop thread parks and advances in its own
    /// sequential order, so one thread's ready set never clobbers another's.
    ///
    /// In a [`LazySlot`] rather than held directly, because a `Vec` has a
    /// destructor and a thread-local that must be dropped costs every
    /// binary its floor (see [`crate::lazy_slot`]). [`teardown`] returns
    /// it at the end of the thread body.
    static READY: LazySlot<Vec<i64>> = const { LazySlot::new() };
}

/// How many steps a thread that keeps progressing takes between two looks at the
/// reactor. A design bound: a look is one non-blocking syscall, so every step
/// would pay it, and never looking starves every armed socket for as long as
/// anything else on the thread has work.
pub(crate) const STEPS_BETWEEN_REACTOR_LOOKS: u32 = 16;

thread_local! {
    /// Steps taken since this thread last looked at the reactor.
    static STEPS_SINCE_LOOK: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// A non-blocking look at the reactor, taken every [`STEPS_BETWEEN_REACTOR_LOOKS`]
/// steps while a socket is armed.
///
/// The idle park is the only other place readiness is harvested, and a thread
/// reaches it only once a step makes no progress. A thread whose coroutines
/// resolve eagerly, or whose tasks never park, makes progress every step, so
/// without this look the sockets armed beside them are never told they are ready.
pub(crate) fn look_at_reactor_on_budget() {
    let due = STEPS_SINCE_LOOK.with(|steps| {
        let seen = steps.get().wrapping_add(1);
        if seen >= STEPS_BETWEEN_REACTOR_LOOKS {
            steps.set(0);
            true
        } else {
            steps.set(seen);
            false
        }
    });
    if due && io_poller::has_armed() {
        READY.with(|s| {
            s.with(Vec::new, |ready| {
                io_poller::wait_ready(core::time::Duration::ZERO, ready)
            })
        });
    }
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
                        (id, capture_done(0))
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
    progressed |= file_outcomes(outcomes);
    progressed
}

/// Take every key the queue dropped with a refused re-arm's descriptor out of
/// the table and settle it `Done`, waking its awaiter.
///
/// Only a key still filed as `Io` is settled: one also ready this round is in
/// the round's outcomes, caught by [`file_outcomes`]' guard.
///
/// Each orphan gets **its own** raise, outside any table borrow:
/// `capture_done` drains the slot on every call, so one shared raise would
/// leave every sibling but the first with a plain success.
pub(crate) fn settle_orphaned_io(orphaned: Vec<i64>) {
    let keys: Vec<i64> = with_tasks(|table| {
        orphaned
            .into_iter()
            .filter(|key| table.remove_io(*key).is_some())
            .collect()
    })
    .unwrap_or_default();
    if keys.is_empty() {
        return;
    }
    let settled: Vec<KeyedEntry> = keys
        .into_iter()
        .map(|key| {
            marshal::raise(exception_name::ILLEGAL_STATE, ORPHANED_REGISTRATION_MESSAGE);
            (key, capture_done(0))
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
/// Answers whether any outcome was settled for want of a watch. One raise per
/// key, outside the borrow, as in [`settle_orphaned_io`].
fn file_outcomes(outcomes: Vec<KeyedEntry>) -> bool {
    let (live, dropped): (Vec<KeyedEntry>, Vec<KeyedEntry>) = outcomes
        .into_iter()
        .partition(|(id, entry)| !matches!(entry, TaskEntry::Io(_)) || io_poller::is_armed(*id));
    let any_dropped = !dropped.is_empty();
    let settled: Vec<KeyedEntry> = dropped
        .into_iter()
        .map(|(id, _)| {
            marshal::raise(exception_name::ILLEGAL_STATE, ORPHANED_REGISTRATION_MESSAGE);
            (id, capture_done(0))
        })
        .collect();
    file_into_tasks(|table| {
        for (id, entry) in live.into_iter().chain(settled) {
            table.insert_settled(id, entry);
        }
    });
    any_dropped
}

/// Run one non-blocking attempt on `io` and turn the outcome into a task
/// entry: a completed op (or one that raised through the exception slot)
/// becomes `Done`, a `WouldBlock` stays `Io(io)` for a later round. The
/// single source of the attempt→entry transition — shared by the loop's
/// [`advance_io_round`] and the eager [`crate::coro::register_io_eager`]
/// fast path, so the two can never diverge.
///
/// Must run with this thread's task table released (the syscall inside
/// `try_complete` must not run with the borrow held).
pub(crate) fn settle_io(mut io: Box<dyn IoPollable>) -> TaskEntry {
    // A panic must not unwind across the `extern "C"` await boundary.
    match panic::catch_unwind(AssertUnwindSafe(|| io.try_complete())) {
        Ok(Some(result)) => capture_done(result),
        Ok(None) => TaskEntry::Io(io),
        Err(_) => {
            marshal::raise(exception_name::ILLEGAL_STATE, COMPLETION_PANICKED_MESSAGE);
            capture_done(0)
        }
    }
}

/// Drain a pending raise from this thread's exception slot into an owned
/// [`StashedException`], or `None` when nothing is pending. A native throw
/// (whose pointer aliases the per-thread placeholder) is captured here — at
/// the only safe moment, before the next throw on this thread overwrites the
/// cells it reads; a user heap exception keeps its independently-owned
/// pointer.
///
/// Shared with [`crate::thread::axle_thread_spawn`]: a spawned worker captures
/// its pending raise the same way the event loop does for a finished coroutine.
pub(crate) fn capture_pending() -> Option<StashedException> {
    // SAFETY: inspects then takes this thread's exception slot; the capture
    // reads the placeholder and the name stash before the slot is cleared.
    // `take_exception_full` reads the class id and pointer and clears in one
    // TLS round-trip, so the capture must precede it.
    unsafe {
        if !exception::axle_has_exception() {
            return None;
        }
        let native_capture = exception::capture_native();
        let slot = exception::take_exception_full();
        Some(StashedException {
            ptr: slot.ptr,
            class_id: slot.class_id,
            native_capture,
        })
    }
}

/// Wrap an already-computed result into a `Done` entry, draining any raise
/// the producing op left in this thread's exception slot into
/// `Done.exception`. The single point where a result + a pending exception
/// become a settled task entry — shared by [`settle_io`] (the poll path)
/// and [`settle_value`] (the no-poll, already-complete path).
fn capture_done(result: i64) -> TaskEntry {
    TaskEntry::Done {
        result,
        exception: capture_pending(),
        // IO / offload future results carry no `ResultDrop`: the
        // classification rides `axle_coro_create`, the coroutine path.
        result_drop: ResultDrop::None,
    }
}

/// Settle a future that completed without an `IoPollable` to poll — the
/// caller already did the work inline and holds the result. Captures a
/// pending raise exactly as [`settle_io`] does, so a synchronously-resolved
/// op carries its exception identically to a reactor-resolved one.
pub(crate) fn settle_value(result: i64) -> TaskEntry {
    capture_done(result)
}

/// Register a future that is **already complete** — the caller resolved it
/// inline (e.g. a write the kernel accepted in full) with no `IoPollable`
/// left to poll. A pending raise is captured into the entry, as in
/// [`crate::coro::register_io_eager`]. Re-exported from `coro` so the
/// stdlib reaches it on the `coro::` path with the other `register_*`.
pub fn register_ready(result: i64) -> i64 {
    let id = mint_handle(HandleOwner::current());
    let entry = settle_value(result);
    file_into_tasks(|t| t.insert_settled(id, entry));
    id
}

#[cfg(test)]
mod tests {
    use super::{file_outcomes, settle_orphaned_io};
    use crate::coro::{IoPollable, PollInterest};
    use crate::task_table::TaskEntry;
    use crate::thread::with_tasks;

    /// A pending IO future that never completes on its own — the shape the task
    /// table holds for a task parked on a socket.
    struct Pending;

    impl IoPollable for Pending {
        fn interest(&self) -> PollInterest {
            PollInterest {
                socket: 0,
                write: false,
            }
        }

        fn try_complete(&mut self) -> Option<i64> {
            None
        }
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
        let progressed = file_outcomes(vec![(DROPPED, TaskEntry::Io(Box::new(Pending)))]);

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
