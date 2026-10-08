//! This thread's task table.
//!
//! Entry: a minting site files a row under a handle
//! [`crate::handle_bind::mint_handle`] gave it. Exit: the row is read or
//! removed by a verb running on this same thread; [`teardown`] releases
//! whatever is left when the thread body ends.

use crate::lazy_slot::LazySlot;
use crate::task_table::{TaskEntry, TaskTable};

thread_local! {
    /// This thread's task registry. A row is removed on its first consumption;
    /// a second one sees an absent key and raises `IllegalStateException`.
    ///
    /// **Thread-local, not global** — each thread runs its own event loop, so a
    /// handle's row lives in the table of the thread that minted it; a task
    /// lent to a peer keeps a marker row there
    /// ([`TaskEntry::OnLoan`](crate::task_table::TaskEntry::OnLoan)). A handle
    /// reaching a table with no row for it is a clean throw — the global
    /// [`handle_bind::mint_handle`](crate::handle_bind::mint_handle) never
    /// mints one id twice. That throw is the whole guard: no compile-time check
    /// keeps a handle on the thread that minted it.
    ///
    /// In a [`LazySlot`](crate::lazy_slot::LazySlot) so the slot has no drop
    /// glue; [`teardown`] releases it.
    static TASKS: LazySlot<TaskTable> =
        const { LazySlot::new() };
}

/// Release this thread's task table. Called by
/// [`crate::thread_teardown::run`], after the body has run and therefore
/// after every handle this thread minted has been consumed or abandoned.
///
/// The outcomes abandoned tasks settled are released first: they sit beside the
/// table's rows rather than in them, and dropping the table frees a `Vec` of
/// them without running the release each one owes.
pub(crate) fn teardown() {
    release_abandoned();
    TASKS.with(|s| s.clear());
}

/// Release the outcomes of abandoned tasks that have settled, with the table
/// let go.
///
/// A release runs a destructor, which may enter the runtime and settle another
/// abandoned task, so the table is asked again until it holds none. Shared by
/// the loop's round and the thread's teardown: whichever reaches the outcome
/// first releases it, and the other finds it gone.
pub(crate) fn release_abandoned() {
    loop {
        let released = with_existing_tasks(TaskTable::take_released_later).unwrap_or_default();
        if released.is_empty() {
            return;
        }
        for outcome in released {
            // SAFETY: each outcome left the table when `take_released_later`
            // drained it, and the table is not borrowed here.
            unsafe { outcome.release() };
        }
    }
}

/// Run `f` with exclusive access to THIS thread's task table. Per-thread, so
/// no lock is taken — a plain borrow. The closure must not re-enter
/// [`with_tasks`] (a syscall, a native callback, or a coroutine `resume` — all
/// of which may touch the table — must run with the borrow released; every
/// call site already drops its borrow before such a call).
///
/// `None` means this thread has no task table — which does not arise, since
/// [`TASKS`] carries no destructor. The `Option` is kept so each caller states
/// at the call site the answer it would give with no table, and which way it
/// runs; a caller that only *files* uses [`file_into_tasks`].
pub(crate) fn with_tasks<R>(f: impl FnOnce(&mut TaskTable) -> R) -> Option<R> {
    TASKS.try_with(|slot| slot.with(TaskTable::default, f)).ok()
}

/// [`with_tasks`], but only on a table this thread already has: a thread that
/// never filed a row is not made to build one, and after its teardown it is not
/// handed a fresh one that nothing would release.
///
/// `None` is "no row here" either way — the answer for a wake aimed at a thread
/// that owns nothing.
pub(crate) fn with_existing_tasks<R>(f: impl FnOnce(&mut TaskTable) -> R) -> Option<R> {
    TASKS.try_with(|slot| slot.with_existing(f)).ok().flatten()
}

/// Whether this thread's table holds a row its loop could still advance — a
/// task, a machine, a timer, a lent task's marker; anything but a settled
/// result waiting for its consumer. A thread that never filed one is not made
/// to build a table.
pub(crate) fn holds_unsettled_rows() -> bool {
    with_existing_tasks(|t| {
        t.values()
            .any(|entry| !matches!(entry, TaskEntry::Done { .. }))
    })
    .unwrap_or(false)
}

/// File `f`'s effect into this thread's task table, or drop it.
///
/// Dropped, the handle reads as **absent**, and every consuming verb raises on
/// an absent key — a loud failure, never an endless park; the lost widened
/// `i64` is a leak, never a double free.
///
/// A caller that must *observe* the miss uses [`with_tasks`] directly.
pub(crate) fn file_into_tasks<R>(f: impl FnOnce(&mut TaskTable) -> R) {
    let _unfiled = with_tasks(f);
}

#[cfg(test)]
mod tests {
    use core::cell::Cell;

    use crate::coro::types::ResultDrop;

    use super::*;

    thread_local! {
        /// Per thread: a release runs on the thread whose table held the outcome,
        /// and tests run side by side.
        static RELEASED: Cell<usize> = const { Cell::new(0) };
    }

    extern "C" fn count_release(_object: *mut u8) {
        RELEASED.with(|n| n.set(n.get() + 1));
    }

    /// File the outcome of an abandoned task whose result is a malloc'd object
    /// `count_release` is the destructor of.
    fn settle_an_abandoned_task() {
        // SAFETY: the allocation is handed to the outcome, whose `Owned` release
        // frees it once.
        let object = unsafe { libc::malloc(8) } as i64;
        file_into_tasks(|t| {
            t.insert_plain(41, TaskEntry::OnLoan);
            assert!(t.abandon(41));
            t.insert_done(41, object, None, ResultDrop::Owned(Some(count_release)));
        });
    }

    /// A thread that ends with a settled abandoned outcome still in the table
    /// releases it, once: the outcome owns a result nothing else will free.
    #[test]
    fn test_teardown_releases_an_abandoned_outcome_once() {
        std::thread::spawn(|| {
            settle_an_abandoned_task();
            crate::thread_teardown::run();
            assert_eq!(RELEASED.with(Cell::get), 1);
            crate::thread_teardown::run();
            assert_eq!(
                RELEASED.with(Cell::get),
                1,
                "a second teardown released the outcome again"
            );
        })
        .join()
        .expect("the thread-end path completes");
    }

    /// The loop's round and the teardown share one release: an outcome the round
    /// already released is not the teardown's.
    #[test]
    fn test_release_abandoned_leaves_nothing_for_the_teardown() {
        std::thread::spawn(|| {
            settle_an_abandoned_task();
            release_abandoned();
            assert_eq!(RELEASED.with(Cell::get), 1);
            teardown();
            assert_eq!(RELEASED.with(Cell::get), 1);
        })
        .join()
        .expect("the release completes");
    }
}
