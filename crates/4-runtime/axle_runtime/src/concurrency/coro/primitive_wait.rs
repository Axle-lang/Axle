//! A wait on a primitive, held as a row a machine awaits.
//!
//! A lock, a permit, a latch, a channel or a thread's end wakes its waiters
//! itself, so nothing of the loop settles such a row. The machine does, at its
//! re-entry guard: each resume takes one **look**, and the look that ends the
//! wait turns the row into a `Done` the `await` consumes like any other.
//!
//! The look runs with the table released: it takes the primitive's own lock,
//! may raise, and on a frame that is no machine's resume it waits in place.
//!
//! Entry: a look, filed by [`register_wait`]. Exit: the row settled, or the
//! machine registered where the primitive's release wakes it.

use alloc::boxed::Box;

use crate::coro::types::ResultDrop;
use crate::coro::{is_resuming, is_settled, yield_on};
use crate::coro_scheduler::capture_pending;
use crate::handle_bind::{mint_handle, HandleOwner};
use crate::task_table::TaskEntry;
use crate::thread::{axle_thread_await, file_into_tasks, with_tasks};

/// One look at a primitive: `Some` ends the wait with the widened result, or
/// with the exception the look left pending; `None` promises the machine being
/// resumed a wake.
pub(crate) type Look = Box<dyn FnMut() -> Option<i64>>;

/// File a wait and answer the `Future<T>` handle a machine awaits. `look` is
/// not called here: the machine's first guard does it.
pub fn register_wait(look: impl FnMut() -> Option<i64> + 'static) -> i64 {
    let handle = mint_handle(HandleOwner::current());
    file_wait(handle, Box::new(look));
    handle
}

/// The suspend form of a join: a `Future<void>` that ends with the thread and
/// raises what its body raised, or the refusal [`axle_thread_await`] gives.
///
/// The thread's row stays where it is while the machine waits: its end is
/// already watched, so the machine parks on that handle.
pub fn register_join(handle: i64) -> i64 {
    register_wait(move || {
        if is_resuming() && !is_settled(handle) {
            yield_on(handle);
            return None;
        }
        // SAFETY: the handle is a table key, raised on when it names no thread.
        Some(unsafe { axle_thread_await(handle) })
    })
}

fn file_wait(handle: i64, look: Look) {
    file_into_tasks(|table| table.insert_plain(handle, TaskEntry::PrimitiveWait(look)));
}

/// Take one look at the wait `handle` names: `true` once the row is settled,
/// or when it names no wait.
pub(crate) fn look_at(handle: i64) -> bool {
    let taken = with_tasks(|table| match table.get(&handle) {
        Some(TaskEntry::PrimitiveWait(_)) => table.remove(&handle),
        Some(_) | None => None,
    })
    .flatten();
    let Some(TaskEntry::PrimitiveWait(mut look)) = taken else {
        return true;
    };
    let Some(result) = look() else {
        file_wait(handle, look);
        return false;
    };
    let exception = capture_pending();
    file_into_tasks(|table| table.insert_done(handle, result, exception, ResultDrop::None));
    true
}
