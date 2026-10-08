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
pub(crate) fn teardown() {
    TASKS.with(|s| s.clear());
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
