//! What a task's owner is owed when a peer is the one running it.
//!
//! Two halves, one channel. A thread that mints a task hands the block to
//! [`crate::injector`] and leaves a marker row behind ([`lend`]); the carrier
//! that ran the task hands the result back ([`post_completed`]), and the owner
//! turns it into the `Done` row its own `await` is waiting for
//! ([`settle_round`]).
//!
//! # Why the result crosses at all
//!
//! Because the handle's row does. The thread that minted a handle owns its row
//! — that is what makes `await` a local affair on the frame that spawned the
//! task — so a result produced elsewhere is a result that must be delivered
//! there. The borrowing carrier is a **borrower** for the whole run: it never
//! settles a row of the owner's table, and it never touches that table. It
//! leaves one thing on the owner's inbox and carries on.
//!
//! # Two kinds of owner, one inbox each
//!
//! A carrier's inbox is found through the registry, from the owner tag the
//! handle carries. A thread outside the pool — a `Thread::run` body spawning
//! once the pool is up — has no row there and mints unbound handles, so its
//! inbox is recorded here at the lend (`HOMES`) and taken out by the one
//! post that answers it. The record also tells a borrower, after a park, that
//! an unbound task in its table is a loan and not its own ([`is_lent_by_a_thread`]).
//!
//! # Why a marker row, and not a hole
//!
//! A handle absent from the owner's table is indistinguishable from one that
//! never existed, so the owner's own `await` would raise
//! `IllegalStateException` at a task that is running perfectly well — and
//! `isAlive` would report a live task as gone. The marker is what keeps every
//! non-owning reader answering "not settled yet" for the length of the loan;
//! [`crate::task_table::TaskEntry::OnLoan`] is its definition.
//!
//! # The result is delivered once, or released
//!
//! A loan whose owner has no serving row is dropped rather than guessed at: a
//! wrong owner frees a payload a live frame may still read. A dropped loan
//! releases its own result ([`discard_releasing`]), so nothing leaks; the price is
//! liveness: the owner's `OnLoan` row is never settled, so an `await` on that
//! handle does not return.

use std::collections::HashMap;
use std::sync::Arc;

use crate::coro::types::ResultDrop;
use crate::handle_bind::HandleOwner;
use crate::hash::FxBuildHasher;
use crate::inbox::{self, CarrierInbox, Loan};
use crate::sync::Mutex;
use crate::task::tcb::{ResultRelease, TaskControlBlock};
use crate::task_table::TaskEntry;
use crate::thread::{file_into_tasks, with_tasks};

/// How many shards the home table is split into: carriers finishing distinct
/// loans must not queue on one lock.
const HOME_SHARD_COUNT: usize = 16;

type HomeMap = HashMap<i64, Arc<CarrierInbox>, FxBuildHasher>;

/// The inbox each loan of a thread outside the pool is owed to, by handle.
///
/// One entry per such task between its lend and the post of its result — or
/// its take-back by the thread that lent it — so nothing grows with the tasks
/// that ever ran.
struct HomeTable {
    shards: [Mutex<HomeMap>; HOME_SHARD_COUNT],
}

impl HomeTable {
    const fn new() -> Self {
        Self {
            shards: [const { Mutex::new(HashMap::with_hasher(FxBuildHasher::new())) };
                HOME_SHARD_COUNT],
        }
    }

    fn shard(&self, handle: i64) -> &Mutex<HomeMap> {
        &self.shards[crate::shard::index(handle as usize, HOME_SHARD_COUNT)]
    }

    fn note(&self, handle: i64, home: Arc<CarrierInbox>) {
        self.shard(handle).lock().insert(handle, home);
    }

    fn take(&self, handle: i64) -> Option<Arc<CarrierInbox>> {
        self.shard(handle).lock().remove(&handle)
    }

    fn contains(&self, handle: i64) -> bool {
        self.shard(handle).lock().contains_key(&handle)
    }
}

static HOMES: HomeTable = HomeTable::new();

/// Hand `block` to the injector, leaving the marker row that keeps the handle
/// pending in this thread's table.
///
/// The marker is filed **before** the publish, so an `await` racing it reads a
/// pending task rather than an unknown handle — and, for a thread outside the
/// pool, so is the home its result is posted to.
///
/// `None` when this thread's task table is being destroyed: the block is
/// dropped, nothing is published, and the caller must not hand out the handle.
///
/// # Safety
///
/// `block` must never have been switched into — it is about to cross to another
/// thread ([`crate::injector::publish`]).
#[must_use = "a lend that found no table filed nothing, and its handle names no task"]
pub(crate) unsafe fn lend(
    handle: i64,
    owner: HandleOwner,
    block: Box<TaskControlBlock>,
) -> Option<()> {
    with_tasks(|t| t.mark_on_loan(handle))?;
    match owner {
        HandleOwner::Carrier(_) => {}
        HandleOwner::Unbound => HOMES.note(handle, inbox::current_inbox()),
    }
    // Before the publish, paired with `settle_round`'s `note_returned`: the
    // count is what parks the owner on the inbox its result arrives on.
    inbox::with_existing_inbox(|own| own.note_lent());
    // SAFETY: the caller's contract.
    unsafe { crate::injector::publish(owner, block) };
    Some(())
}

/// Whether `handle` is the loan of a thread outside the pool, still running —
/// what tells a borrower that an unbound task in its own table, requeued after
/// a park, owes its result elsewhere.
pub(crate) fn is_lent_by_a_thread(handle: i64) -> bool {
    HOMES.contains(handle)
}

/// Deliver a finished task's result to the thread that owns its row.
///
/// Called on the borrowing carrier, which holds no row of the owner's table and
/// touches none: what it leaves is one entry on the owner's inbox. An owner
/// that can no longer be posted to has the loan discarded here, its result
/// released ([`discard_releasing`]).
pub(crate) fn post_completed(owner: HandleOwner, loan: Loan) {
    let home = match owner {
        HandleOwner::Carrier(id) => crate::carrier_registry::inbox_of(id),
        HandleOwner::Unbound => HOMES.take(loan.handle()),
    };
    match home {
        Some(owner_inbox) => owner_inbox.post_loan(loan),
        None => discard_releasing(loan),
    }
}

/// Take back a task this thread lent while no carrier has taken it yet, and
/// file it here as runnable — the awaiter's shortcut, see
/// [`crate::injector::withdraw`]. `true` when the block is back in this table.
///
/// Only a handle this table holds as a live loan is asked for: an abandoned
/// one reads as absent, and its task stays with whichever peer takes it.
pub(crate) fn take_back(handle: i64) -> bool {
    let lent = with_tasks(|t| matches!(t.row(handle), Some(TaskEntry::OnLoan))).unwrap_or(false);
    if !lent {
        return false;
    }
    let Some(block) = crate::injector::withdraw(handle) else {
        return false;
    };
    // Back home before it runs: a block with a home entry would read, once it
    // parks here, as a loan owed to this very thread.
    drop(HOMES.take(handle));
    inbox::with_existing_inbox(|own| own.note_returned());
    file_into_tasks(|t| t.insert_stackful(handle, block.into_block()));
    true
}

/// File every result this thread has been posted. `true` when at least one row
/// was filed as done.
///
/// The `Done` row it writes is the same one a task that finished here would have
/// written, so nothing downstream — `await`, `isAlive`, a waiter edge — tells
/// the two apart.
pub(crate) fn settle_round() -> bool {
    let Some(loans) = inbox::with_existing_inbox(|own| own.take_loans()) else {
        return false;
    };
    if loans.is_empty() {
        return false;
    }
    for loan in loans {
        match loan {
            Loan::Completed {
                handle,
                result,
                exception,
                release,
            } => {
                let result_drop = ResultDrop::of_task(release);
                file_into_tasks(|t| t.insert_done(handle, result, exception, result_drop));
            }
        }
        // Paired with the `note_lent` the lending thread did at the publish,
        // one per entry taken off the queue.
        inbox::with_existing_inbox(|own| own.note_returned());
    }
    true
}

/// Drop every result posted to this thread that its table will never file.
///
/// Called by the thread's teardown, after its table is gone: the rows these
/// results were owed to went with it, and nobody awaits them any more. Each is
/// discarded releasing its result ([`discard_releasing`]), and a result that
/// raised carries a capture only this drop can free.
pub(crate) fn discard_unsettled() {
    let Some(loans) = inbox::with_existing_inbox(|own| own.take_loans()) else {
        return;
    };
    loans.into_iter().for_each(discard_releasing);
}

/// Discard `loan` after releasing the owned result it carries, exactly once.
///
/// The release pair travels with the loan because nobody awaits the result.
/// Decoding it belongs to the coroutine engine, so the release is here rather
/// than in `Loan::discard`. The loan is rebuilt with its result emptied before
/// the discard: a `discard` that also releases then sees a null result under
/// [`ResultRelease::NONE`], which every release branch treats as a no-op, so
/// the result can never be released twice whichever side owns the release.
fn discard_releasing(loan: Loan) {
    let Loan::Completed {
        handle,
        result,
        exception,
        release,
    } = loan;
    // SAFETY: `result` is the value the task returned and this loan is its only
    // holder; it is released here and replaced by null below, so no later
    // release can observe it. The release is null-safe for a task that threw
    // before its `return`.
    unsafe { ResultDrop::of_task(release).release(result) };
    Loan::Completed {
        handle,
        result: 0,
        exception,
        release: ResultRelease::NONE,
    }
    .discard();
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        static DESTRUCTED: Cell<usize> = const { Cell::new(0) };
    }

    extern "C" fn count_destruction(_object: *mut u8) {
        DESTRUCTED.with(|count| count.set(count.get() + 1));
    }

    fn loan_owning_a_heap_object() -> Loan {
        // SAFETY: a plain allocation handed to `ResultDrop::Owned`, which frees it.
        let object = unsafe { libc::malloc(8) } as i64;
        Loan::Completed {
            handle: 1,
            result: object,
            exception: None,
            release: ResultRelease {
                kind: axle_common::abi::ASYNC_DROP_OWNED,
                dtor: Some(count_destruction),
            },
        }
    }

    /// A discarded loan runs the result's destructor once, and a loan with no
    /// owned result runs none.
    #[test]
    fn test_discard_releasing_runs_the_result_destructor_once() {
        let before = DESTRUCTED.with(Cell::get);
        discard_releasing(loan_owning_a_heap_object());
        assert_eq!(DESTRUCTED.with(Cell::get), before + 1);

        discard_releasing(Loan::Completed {
            handle: 2,
            result: 0,
            exception: None,
            release: ResultRelease::NONE,
        });
        assert_eq!(DESTRUCTED.with(Cell::get), before + 1);
    }

    /// The teardown drain releases every posted result.
    #[test]
    fn test_discard_unsettled_releases_posted_results() {
        let before = DESTRUCTED.with(Cell::get);
        inbox::current_inbox().post_loan(loan_owning_a_heap_object());
        discard_unsettled();
        assert_eq!(DESTRUCTED.with(Cell::get), before + 1);
    }
}
