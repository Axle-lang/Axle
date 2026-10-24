//! The task-side sleep: a timer awaited, so the pause costs the thread nothing.
//!
//! Entry: a running task and a duration. Exit: the timer consumed, its deadline
//! passed, the other tasks of the carrier having run through the pause.

use core::time::Duration;

use super::create::axle_timer_create;
use crate::carrier::axle_await;

/// Park the running task for `slice`, on a timer whose deadline this thread's
/// loop wakes it at, so the other tasks sharing the thread run through the
/// pause. A slice under a millisecond still parks one.
///
/// The one task-side sleep: the program's own `sleep`
/// ([`crate::ffi::__axle_sleep`]) comes here.
pub(crate) fn sleep_in_task(slice: Duration) {
    let millis = i64::try_from(slice.as_millis()).unwrap_or(i64::MAX).max(1);
    // SAFETY: `axle_timer_create` has no preconditions; the handle it mints
    // here is consumed exactly once by the await.
    unsafe {
        let timer = axle_timer_create(millis);
        axle_await(timer);
    }
}
