//! `CountDownLatch` — one-shot counter whose waiters wait until it reaches zero.
//!
//! The runtime's [`TaskLatch`]: a waiting task parks and hands its carrier on,
//! so its opener can run on the same thread. A condition variable would hold
//! the thread, and a waiter and opener sharing a carrier would deadlock.
//!
//! A wait answers on a borrow when the latch is already open and parks on a
//! share of its own otherwise ([`waiting::take_or_wait`]). A null handle is
//! raised as the `InterruptedException` the waits declare; `countDown`
//! declares nothing and ignores it. The owner's release closes the latch, so a
//! task still waiting on it is raised the same `InterruptedException` rather
//! than parked for ever.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::time::Duration;
use std::sync::Arc;

use axle_runtime::marshal::AxleException;
use axle_runtime::os_time::Monotonic;
use axle_runtime::wait::{Closed, Poll, TaskLatch};
use axle_stdlib_macros::axle_native;

use super::waiting;
use crate::native::class_names::COUNT_DOWN_LATCH;
use crate::native::handles;

/// What a `CountDownLatch` handle registers.
type SharedLatch = Arc<TaskLatch>;

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_new(count: i32) -> i64 {
    handles::register::<SharedLatch>(Arc::new(TaskLatch::new(count)))
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_countDown(handle: i64) {
    handles::with_or_default::<SharedLatch, ()>(handle, (), |latch| latch.count_down());
}

/// `waitFor(self) : void` — the surface returns nothing, and so does this: a
/// native whose return disagrees with its declaration is a call two sides read
/// differently.
#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_waitFor(handle: i64, _err: *mut AxleException) {
    waiting::take_or_wait::<TaskLatch>(handle, |latch| latch.count() == 0, TaskLatch::wait)
        .raise_as_interrupted(COUNT_DOWN_LATCH);
}

/// `waitFor`'s suspend form, awaited by a machine in its place.
#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch___pollWaitFor(
    handle: i64,
    _err: *mut AxleException,
) -> i64 {
    waiting::take_or_suspend(
        handle,
        |reached| reached.raise_as_interrupted(COUNT_DOWN_LATCH),
        |latch: &TaskLatch| latch.count() == 0,
        TaskLatch::poll_wait,
    )
}

/// `waitForMillis(self, millis) : void` — an expired deadline raises
/// `TimeoutException`, the one answer every deadline gives.
#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_waitForMillis(
    handle: i64,
    millis: i64,
    _err: *mut AxleException,
) {
    let timeout = duration_of(millis);
    let Some(latch) = waiting::share::<TaskLatch>(handle) else {
        waiting::raise_null_handle_as_interrupted(COUNT_DOWN_LATCH);
        return;
    };
    match latch.wait_for(timeout) {
        Ok(true) => {}
        Ok(false) => waiting::raise_deadline_expired(COUNT_DOWN_LATCH),
        Err(Closed) => waiting::raise_closed_as_interrupted(COUNT_DOWN_LATCH),
    }
}

/// `waitForMillis`'s suspend form. The deadline is read here, where the wait
/// begins, and every look is taken against that instant.
#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch___pollWaitForMillis(
    handle: i64,
    millis: i64,
    _err: *mut AxleException,
) -> i64 {
    let deadline = Monotonic::now().saturating_add(duration_of(millis));
    waiting::suspend(
        handle,
        |reached| reached.raise_as_interrupted(COUNT_DOWN_LATCH),
        move |latch: &TaskLatch| match latch.poll_wait_until(deadline) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(true)) => Poll::Ready(Ok(())),
            Poll::Ready(Ok(false)) => {
                waiting::raise_deadline_expired(COUNT_DOWN_LATCH);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(Closed)) => Poll::Ready(Err(Closed)),
        },
    )
}

/// The wait `millis` asks for; a negative one has already ended.
fn duration_of(millis: i64) -> Duration {
    Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_getCount(handle: i64) -> i32 {
    handles::with_or_default::<SharedLatch, i32>(handle, 0, |latch| latch.count())
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch___release(handle: i64) {
    // Closed before the registration's share goes: a task parked on the latch
    // holds a share of its own, and nobody is left to count it down.
    handles::with_or_default::<SharedLatch, ()>(handle, (), |latch| latch.close());
    handles::release::<SharedLatch>(handle);
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicI64, Ordering};
    use std::time::Instant;

    use axle_common::abi::symbol;
    use axle_common::lang::exception_name;

    use super::*;

    /// The class raised on this thread since the last call, which clears it.
    fn raised_class() -> Option<String> {
        let class = AxleException::last_raised().map(|(class, _)| class);
        AxleException::reset_last_raised();
        // SAFETY: the take hands this thread's armed exception (or null)
        // to this frame, its one owner, and the free releases it once.
        unsafe {
            axle_runtime::exception::axle_exception_free(
                axle_runtime::exception::axle_take_exception(),
            )
        };
        class
    }

    #[test]
    fn test_count_down_latch_opens_at_zero_and_stays_open() {
        let handle = __axle_stdlib_concurrent_CountDownLatch_new(2);
        __axle_stdlib_concurrent_CountDownLatch_countDown(handle);
        assert_eq!(__axle_stdlib_concurrent_CountDownLatch_getCount(handle), 1);
        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_CountDownLatch_waitForMillis(handle, 5, core::ptr::null_mut());
        assert_eq!(
            raised_class().as_deref(),
            Some(exception_name::TIMEOUT),
            "a closed latch past its deadline raises TimeoutException"
        );
        __axle_stdlib_concurrent_CountDownLatch_countDown(handle);
        __axle_stdlib_concurrent_CountDownLatch_countDown(handle);
        assert_eq!(
            __axle_stdlib_concurrent_CountDownLatch_getCount(handle),
            0,
            "a count-down past zero leaves it at zero"
        );
        __axle_stdlib_concurrent_CountDownLatch_waitFor(handle, core::ptr::null_mut());
        __axle_stdlib_concurrent_CountDownLatch_waitForMillis(handle, 0, core::ptr::null_mut());
        assert_eq!(
            raised_class(),
            None,
            "an open latch answers within any deadline"
        );
        __axle_stdlib_concurrent_CountDownLatch___release(handle);
    }

    /// A negative count is read as "no count-downs at all", so the latch is
    /// born open and `getCount` reports zero. The other reading — a negative
    /// count that can never be reached — would park every waiter for ever.
    #[test]
    fn test_negative_count_latch_is_born_open() {
        let handle = __axle_stdlib_concurrent_CountDownLatch_new(-3);
        assert_eq!(__axle_stdlib_concurrent_CountDownLatch_getCount(handle), 0);
        __axle_stdlib_concurrent_CountDownLatch_waitFor(handle, core::ptr::null_mut());
        __axle_stdlib_concurrent_CountDownLatch_waitForMillis(handle, 0, core::ptr::null_mut());
        assert_eq!(
            raised_class(),
            None,
            "an open latch answers within any deadline"
        );
        __axle_stdlib_concurrent_CountDownLatch___release(handle);
    }

    /// A null handle reaches a waiting verb as the `InterruptedException` it
    /// declares, so a `catch` written against the declaration sees it; the
    /// count-down, which declares nothing, raises nothing.
    #[test]
    fn test_null_handle_raises_the_declared_class() {
        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_CountDownLatch_countDown(0);
        assert_eq!(raised_class(), None, "countDown declares no exception");
        __axle_stdlib_concurrent_CountDownLatch_waitFor(0, core::ptr::null_mut());
        assert_eq!(raised_class().as_deref(), Some(exception_name::INTERRUPTED));
        __axle_stdlib_concurrent_CountDownLatch_waitForMillis(0, 1, core::ptr::null_mut());
        assert_eq!(raised_class().as_deref(), Some(exception_name::INTERRUPTED));
    }

    /// A waiter's share outlives the owner's release: the opener counts the
    /// latch down and leaves its scope before the woken waiter re-tests it, and
    /// the re-test must read a live latch rather than the freed registration.
    #[test]
    fn test_a_waiting_share_survives_the_owner_release() {
        let handle = __axle_stdlib_concurrent_CountDownLatch_new(1);
        let waiting = waiting::share::<TaskLatch>(handle).expect("a live handle yields its latch");
        __axle_stdlib_concurrent_CountDownLatch_countDown(handle);
        __axle_stdlib_concurrent_CountDownLatch___release(handle);
        assert_eq!(waiting.count(), 0, "the share reads the opened latch");
        assert_eq!(
            Arc::strong_count(&waiting),
            1,
            "the release dropped the registration's share and left the waiter's"
        );
    }

    // The runtime's task entries, reached by C symbol as compiled code reaches
    // them; their spellings are the ABI table's, held below.
    unsafe extern "C" {
        fn axle_task_spawn(entry: extern "C" fn(*mut u8) -> i64, arg: *mut u8) -> i64;
        fn axle_await(handle: i64) -> i64;
        fn axle_deadline(ms: i64) -> i64;
        fn axle_coro_wait_until(handle: i64, deadline: i64) -> bool;
    }

    #[test]
    fn test_declared_task_entries_are_the_abi_table_spellings() {
        assert_eq!(stringify!(axle_task_spawn), symbol::TASK_SPAWN);
        assert_eq!(stringify!(axle_await), symbol::AWAIT);
        assert_eq!(stringify!(axle_coro_wait_until), symbol::CORO_WAIT_UNTIL);
    }

    /// The owner's release closes the latch: a share that waits on it is cut
    /// short rather than parked on a count nobody can reach, and a wait the
    /// count had already satisfied still passes.
    #[test]
    fn test_the_owner_release_ends_the_wait_of_a_share() {
        let handle = __axle_stdlib_concurrent_CountDownLatch_new(1);
        let waiting = waiting::share::<TaskLatch>(handle).expect("a live handle yields its latch");
        __axle_stdlib_concurrent_CountDownLatch___release(handle);
        assert_eq!(
            waiting.wait_for(Duration::from_millis(50)),
            Err(Closed),
            "a wait on a released latch ran to its deadline"
        );
        waiting.count_down();
        assert_eq!(waiting.wait_for(Duration::ZERO), Ok(true));
    }

    /// The latch handle the task of the closed-wait test is handed.
    static CLOSED_ON: AtomicI64 = AtomicI64::new(0);
    /// The class the task of the closed-wait test saw raised.
    static SAW_RAISED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    extern "C" fn waits_on_a_latch_that_closes(_arg: *mut u8) -> i64 {
        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_CountDownLatch_waitForMillis(
            CLOSED_ON.load(Ordering::SeqCst),
            60_000,
            core::ptr::null_mut(),
        );
        let class = AxleException::last_raised().map(|(class, _)| class);
        *SAW_RAISED.lock().expect("the test's own lock") = class;
        AxleException::reset_last_raised();
        // SAFETY: the take hands this task's armed exception (or null) to this
        // frame, its one owner, and the free releases it once.
        unsafe {
            axle_runtime::exception::axle_exception_free(
                axle_runtime::exception::axle_take_exception(),
            )
        };
        1
    }

    /// A task waiting in `waitForMillis` holds a share of the latch, so the
    /// owner's release does not free it under the waiter; the release closes it,
    /// which raises `InterruptedException` in the task long before its deadline,
    /// and the share is dropped when the wait ends.
    #[test]
    fn test_a_parked_task_is_interrupted_by_the_owner_release() {
        // This thread spawns, so it must not become carrier 0: a libtest worker ends
        // with its test and would strand the task another test parked on it.
        axle_runtime::test_support::stay_outside_the_pool();
        let handle = __axle_stdlib_concurrent_CountDownLatch_new(1);
        CLOSED_ON.store(handle, Ordering::SeqCst);
        let latch = Arc::downgrade(
            &waiting::share::<TaskLatch>(handle).expect("a live handle yields its latch"),
        );
        // SAFETY: the entry reads only the statics above and ignores its argument.
        let waiter =
            unsafe { axle_task_spawn(waits_on_a_latch_that_closes, core::ptr::null_mut()) };
        assert_ne!(waiter, 0, "the carrier hosts the waiter");

        let started = Instant::now();
        while latch.strong_count() < 2 {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "the waiter never took a share of the latch it waits on"
            );
            // SAFETY: `waiter` was minted above on this thread.
            let finished = unsafe { axle_coro_wait_until(waiter, axle_deadline(1)) };
            assert!(!finished, "the waiter left a latch nobody opened");
        }

        __axle_stdlib_concurrent_CountDownLatch___release(handle);
        let released_at = Instant::now();
        // SAFETY: as above; the wait ends once the woken task sees the closure.
        assert_eq!(unsafe { axle_await(waiter) }, 1);
        assert!(
            released_at.elapsed() < Duration::from_secs(30),
            "the task waited out its deadline on a released latch"
        );
        assert_eq!(
            SAW_RAISED.lock().expect("the test's own lock").as_deref(),
            Some(exception_name::INTERRUPTED)
        );
        assert!(
            latch.upgrade().is_none(),
            "the waiting task's share outlived its wait"
        );
    }
}
