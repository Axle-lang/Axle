//! `CountDownLatch` — one-shot counter whose waiters wait until it reaches zero.
//!
//! The runtime's [`TaskLatch`]: a waiting task parks and hands its carrier on,
//! so its opener can run on the same thread. A condition variable would hold
//! the thread, and a waiter and opener sharing a carrier would deadlock.
//!
//! A wait answers on a borrow when the latch is already open and parks on a
//! share of its own otherwise ([`waiting::take_or_wait`]). A null handle is
//! raised as the `InterruptedException` the waits declare; `countDown`
//! declares nothing and ignores it.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::time::Duration;
use std::sync::Arc;

use axle_runtime::marshal::AxleException;
use axle_runtime::wait::TaskLatch;
use axle_stdlib_macros::axle_native;

use super::waiting::{self, Reached};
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
    let reached =
        waiting::take_or_wait::<TaskLatch>(handle, |latch| latch.count() == 0, TaskLatch::wait);
    if reached == Reached::NullHandle {
        waiting::raise_null_handle_as_interrupted(COUNT_DOWN_LATCH);
    }
}

/// `true` once the latch reached zero, `false` on timeout. A null handle
/// raises, and the `false` is then never observed.
#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_waitForWithTimeout(
    handle: i64,
    millis: i64,
    _err: *mut AxleException,
) -> bool {
    let timeout = Duration::from_millis(u64::try_from(millis).unwrap_or(0));
    let Some(latch) = waiting::share::<TaskLatch>(handle) else {
        waiting::raise_null_handle_as_interrupted(COUNT_DOWN_LATCH);
        return false;
    };
    latch.wait_for(timeout)
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch_getCount(handle: i64) -> i32 {
    handles::with_or_default::<SharedLatch, i32>(handle, 0, |latch| latch.count())
}

#[axle_native]
fn __axle_stdlib_concurrent_CountDownLatch___release(handle: i64) {
    handles::release::<SharedLatch>(handle);
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicI64, Ordering};
    use std::time::Instant;

    use axle_common::abi::symbol;
    use axle_common::lang::exception_name;

    use super::*;

    #[test]
    fn test_count_down_latch_opens_at_zero_and_stays_open() {
        let handle = __axle_stdlib_concurrent_CountDownLatch_new(2);
        __axle_stdlib_concurrent_CountDownLatch_countDown(handle);
        assert_eq!(__axle_stdlib_concurrent_CountDownLatch_getCount(handle), 1);
        assert!(
            !__axle_stdlib_concurrent_CountDownLatch_waitForWithTimeout(
                handle,
                5,
                core::ptr::null_mut()
            ),
            "a closed latch times out"
        );
        __axle_stdlib_concurrent_CountDownLatch_countDown(handle);
        __axle_stdlib_concurrent_CountDownLatch_countDown(handle);
        assert_eq!(
            __axle_stdlib_concurrent_CountDownLatch_getCount(handle),
            0,
            "a count-down past zero leaves it at zero"
        );
        __axle_stdlib_concurrent_CountDownLatch_waitFor(handle, core::ptr::null_mut());
        assert!(__axle_stdlib_concurrent_CountDownLatch_waitForWithTimeout(
            handle,
            0,
            core::ptr::null_mut()
        ));
        __axle_stdlib_concurrent_CountDownLatch___release(handle);
    }

    /// A null handle reaches a waiting verb as the `InterruptedException` it
    /// declares, so a `catch` written against the declaration sees it; the
    /// count-down, which declares nothing, raises nothing.
    #[test]
    fn test_null_handle_raises_the_declared_class() {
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

        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_CountDownLatch_countDown(0);
        assert_eq!(raised_class(), None, "countDown declares no exception");
        __axle_stdlib_concurrent_CountDownLatch_waitFor(0, core::ptr::null_mut());
        assert_eq!(raised_class().as_deref(), Some(exception_name::INTERRUPTED));
        __axle_stdlib_concurrent_CountDownLatch_waitForWithTimeout(0, 1, core::ptr::null_mut());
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
        fn axle_coro_wait_for(handle: i64, ms: i64) -> bool;
    }

    #[test]
    fn test_declared_task_entries_are_the_abi_table_spellings() {
        assert_eq!(stringify!(axle_task_spawn), symbol::TASK_SPAWN);
        assert_eq!(stringify!(axle_await), symbol::AWAIT);
        assert_eq!(stringify!(axle_coro_wait_for), symbol::CORO_WAIT_FOR);
    }

    /// The latch handle the waiting task is handed.
    static WAITED_ON: AtomicI64 = AtomicI64::new(0);

    extern "C" fn waits_on_the_latch(_arg: *mut u8) -> i64 {
        __axle_stdlib_concurrent_CountDownLatch_waitFor(
            WAITED_ON.load(Ordering::SeqCst),
            core::ptr::null_mut(),
        );
        1
    }

    /// A task waiting in `waitFor` keeps the latch alive across the owner's
    /// release, and the latch it resumes on is that same one.
    ///
    /// Deterministic by its order: the release comes while the latch is still
    /// closed, so the waiter cannot leave before the liveness is read. A wait
    /// that borrowed instead of holding a share never shows the second strong
    /// count, and fails there rather than as an intermittent use after free.
    #[test]
    fn test_a_waiting_task_holds_the_latch_across_the_owner_release() {
        let handle = __axle_stdlib_concurrent_CountDownLatch_new(1);
        WAITED_ON.store(handle, Ordering::SeqCst);
        let latch = Arc::downgrade(
            &waiting::share::<TaskLatch>(handle).expect("a live handle yields its latch"),
        );
        // SAFETY: the entry reads only the static above and ignores its argument.
        let waiter = unsafe { axle_task_spawn(waits_on_the_latch, core::ptr::null_mut()) };
        assert_ne!(waiter, 0, "the carrier hosts the waiter");

        let started = Instant::now();
        while latch.strong_count() < 2 {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "the waiter never took a share of the latch it waits on"
            );
            // SAFETY: `waiter` was minted above on this thread. Driving the loop
            // for a moment runs the waiter if no peer took it.
            let finished = unsafe { axle_coro_wait_for(waiter, 1) };
            assert!(!finished, "the waiter left a latch nobody opened");
        }

        __axle_stdlib_concurrent_CountDownLatch___release(handle);
        let opener = latch
            .upgrade()
            .expect("the owner's release freed the latch a waiting task still holds");
        opener.count_down();
        drop(opener);

        // SAFETY: as above; the wait ends once the woken task re-tests the latch.
        assert_eq!(unsafe { axle_await(waiter) }, 1);
        assert!(
            latch.upgrade().is_none(),
            "the waiting task's share outlived its wait"
        );
    }
}
