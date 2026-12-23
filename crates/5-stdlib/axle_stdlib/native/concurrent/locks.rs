//! `ReentrantLock`, `ReadWriteLock`, `Semaphore`.
//!
//! Axle has no RAII, so the ABI exposes explicit lock / unlock pairs. Each class
//! is the runtime's task-aware primitive of the same shape
//! ([`axle_runtime::wait`]): the holder is the running task, and a contended
//! wait parks the task rather than the thread. A thread-held lock would let a
//! second task of the same carrier walk into a section the first is parked in.
//!
//! A call that may park answers on a borrow when it can and waits on a share
//! of its own otherwise ([`waiting::take_or_wait`]).
//!
//! A release the caller holds no acquisition for raises `IllegalStateException`
//! rather than freeing a hold somebody else is inside; the surface declares it,
//! so the raise reaches the caller's own poll. That release is also where a
//! null handle is reported: `lock`, `readLock` and `writeLock` declare nothing,
//! so on a null handle they return without raising.
//!
//! The owner's release closes the primitive, so a task still waiting on it is
//! cut short: `acquire` declares `InterruptedException` and raises it, while
//! `lock`, `readLock` and `writeLock` declare nothing and return without the
//! hold — the lock has no owner left to exclude.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Arc;

use axle_runtime::marshal::AxleException;
use axle_runtime::wait::{TaskLock, TaskRwLock, TaskSemaphore};
use axle_stdlib_macros::axle_native;

use super::waiting::{self, Reached};
use crate::native::class_names::{READ_WRITE_LOCK, REENTRANT_LOCK, SEMAPHORE};
use crate::native::handles::{self, HandleRaise};

/// What a `ReentrantLock` release answers a caller that holds no acquisition.
const NOT_HELD_LOCK: &str = "unlock: the caller does not hold the lock";
/// What a `ReadWriteLock` release answers a caller that holds no such side.
const NOT_HELD_READ: &str = "readUnlock: no read hold to release";
/// The write-side twin of [`NOT_HELD_READ`].
const NOT_HELD_WRITE: &str = "writeUnlock: the caller does not hold the write lock";

/// What a `ReentrantLock` handle registers.
type SharedLock = Arc<TaskLock>;
/// What a `ReadWriteLock` handle registers.
type SharedRwLock = Arc<TaskRwLock>;
/// What a `Semaphore` handle registers.
type SharedSemaphore = Arc<TaskSemaphore>;

// ============================================================================
// ReentrantLock
// ============================================================================

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_new() -> i64 {
    handles::register::<SharedLock>(Arc::new(TaskLock::new()))
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_lock(handle: i64) {
    waiting::take_or_wait::<TaskLock>(handle, TaskLock::try_lock, TaskLock::lock);
}

/// How `lock`, `readLock` and `writeLock` end when there is no lock to take:
/// they declare no exception, and the unlock paired with them reports it.
fn returns_unlocked(_reached: Reached) {}

/// `lock`'s suspend form, awaited by a machine in its place.
#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock___pollLock(handle: i64) -> i64 {
    waiting::take_or_suspend(
        handle,
        returns_unlocked,
        TaskLock::try_lock,
        TaskLock::poll_lock,
    )
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_tryLock(handle: i64) -> bool {
    handles::with_or_default::<SharedLock, bool>(handle, false, |lock| lock.try_lock())
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_unlock(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<SharedLock, (), &str>(
        handle,
        HandleRaise::illegal_state(REENTRANT_LOCK),
        (),
        |lock| lock.unlock().map_err(|_| NOT_HELD_LOCK),
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock_isLocked(handle: i64) -> bool {
    handles::with_or_default::<SharedLock, bool>(handle, false, |lock| lock.is_locked())
}

// ============================================================================
// ReadWriteLock
// ============================================================================

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_new() -> i64 {
    handles::register::<SharedRwLock>(Arc::new(TaskRwLock::new()))
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_readLock(handle: i64) {
    waiting::take_or_wait::<TaskRwLock>(handle, TaskRwLock::try_read, TaskRwLock::read);
}

/// `readLock`'s suspend form, awaited by a machine in its place.
#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock___pollReadLock(handle: i64) -> i64 {
    waiting::take_or_suspend(
        handle,
        returns_unlocked,
        TaskRwLock::try_read,
        TaskRwLock::poll_read,
    )
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_readUnlock(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<SharedRwLock, (), &str>(
        handle,
        HandleRaise::illegal_state(READ_WRITE_LOCK),
        (),
        |rw| rw.read_unlock().map_err(|_| NOT_HELD_READ),
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_writeLock(handle: i64) {
    waiting::take_or_wait::<TaskRwLock>(handle, TaskRwLock::try_write, TaskRwLock::write);
}

/// `writeLock`'s suspend form, awaited by a machine in its place.
#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock___pollWriteLock(handle: i64) -> i64 {
    waiting::take_or_suspend(
        handle,
        returns_unlocked,
        TaskRwLock::try_write,
        TaskRwLock::poll_write,
    )
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_writeUnlock(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<SharedRwLock, (), &str>(
        handle,
        HandleRaise::illegal_state(READ_WRITE_LOCK),
        (),
        |rw| rw.write_unlock().map_err(|_| NOT_HELD_WRITE),
    );
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_tryReadLock(handle: i64) -> bool {
    handles::with_or_default::<SharedRwLock, bool>(handle, false, |rw| rw.try_read())
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock_tryWriteLock(handle: i64) -> bool {
    handles::with_or_default::<SharedRwLock, bool>(handle, false, |rw| rw.try_write())
}

// ============================================================================
// Semaphore
// ============================================================================

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_new(permits: i32) -> i64 {
    handles::register::<SharedSemaphore>(Arc::new(TaskSemaphore::new(permits)))
}

/// `acquire(self) : void` — the surface returns nothing, and so does this: a
/// native whose return disagrees with its declaration is a call two sides read
/// differently.
#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_acquire(handle: i64, _err: *mut AxleException) {
    waiting::take_or_wait::<TaskSemaphore>(
        handle,
        TaskSemaphore::try_acquire,
        TaskSemaphore::acquire,
    )
    .raise_as_interrupted(SEMAPHORE);
}

/// `acquire`'s suspend form, awaited by a machine in its place.
#[axle_native]
fn __axle_stdlib_concurrent_Semaphore___pollAcquire(handle: i64, _err: *mut AxleException) -> i64 {
    waiting::take_or_suspend(
        handle,
        |reached| reached.raise_as_interrupted(SEMAPHORE),
        TaskSemaphore::try_acquire,
        TaskSemaphore::poll_acquire,
    )
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_tryAcquire(handle: i64) -> bool {
    handles::with_or_default::<SharedSemaphore, bool>(handle, false, |sem| sem.try_acquire())
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_release(handle: i64) {
    handles::with_or_default::<SharedSemaphore, ()>(handle, (), |sem| sem.release());
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore_availablePermits(handle: i64) -> i32 {
    handles::with_or_default::<SharedSemaphore, i32>(handle, 0, |sem| sem.available())
}

// Each release closes its primitive before the registration's share goes: a
// task parked on it holds a share of its own, and with the owner gone nobody
// is left to satisfy it.

#[axle_native]
fn __axle_stdlib_concurrent_ReentrantLock___release(handle: i64) {
    handles::with_or_default::<SharedLock, ()>(handle, (), |lock| lock.close());
    handles::release::<SharedLock>(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_ReadWriteLock___release(handle: i64) {
    handles::with_or_default::<SharedRwLock, ()>(handle, (), |rw| rw.close());
    handles::release::<SharedRwLock>(handle);
}

#[axle_native]
fn __axle_stdlib_concurrent_Semaphore___release(handle: i64) {
    handles::with_or_default::<SharedSemaphore, ()>(handle, (), |sem| sem.close());
    handles::release::<SharedSemaphore>(handle);
}

#[cfg(test)]
mod tests {
    use core::ptr;
    use core::sync::atomic::{AtomicI64, Ordering};
    use core::time::Duration;
    use std::time::Instant;

    use axle_common::lang::exception_name;

    use axle_runtime::marshal::AxleException;
    use axle_runtime::wait::Closed;

    use super::*;

    /// Whether the call just made raised, with the slot cleared for the next.
    fn took_a_raise() -> bool {
        let raised = AxleException::last_raised().is_some();
        AxleException::reset_last_raised();
        // SAFETY: the take hands this thread's armed exception (or null) to
        // this frame, its one owner, and the free releases it once; both are
        // null-safe.
        unsafe {
            axle_runtime::exception::axle_exception_free(
                axle_runtime::exception::axle_take_exception(),
            )
        };
        raised
    }

    #[test]
    fn test_reentrant_lock_is_reentrant_and_refuses_an_extra_unlock() {
        let handle = __axle_stdlib_concurrent_ReentrantLock_new();
        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_ReentrantLock_lock(handle);
        __axle_stdlib_concurrent_ReentrantLock_lock(handle);
        assert!(__axle_stdlib_concurrent_ReentrantLock_isLocked(handle));
        __axle_stdlib_concurrent_ReentrantLock_unlock(handle, ptr::null_mut());
        assert!(
            __axle_stdlib_concurrent_ReentrantLock_isLocked(handle),
            "an inner unlock does not free the lock"
        );
        __axle_stdlib_concurrent_ReentrantLock_unlock(handle, ptr::null_mut());
        assert!(!__axle_stdlib_concurrent_ReentrantLock_isLocked(handle));
        assert!(!took_a_raise(), "a balanced unlock raises nothing");
        __axle_stdlib_concurrent_ReentrantLock_unlock(handle, ptr::null_mut());
        assert!(
            took_a_raise(),
            "an unlock with no hold behind it raises rather than vanishing"
        );
        assert!(!__axle_stdlib_concurrent_ReentrantLock_isLocked(handle));
        __axle_stdlib_concurrent_ReentrantLock___release(handle);
    }

    #[test]
    fn test_semaphore_try_acquire_answers_from_the_permit_count() {
        let handle = __axle_stdlib_concurrent_Semaphore_new(1);
        assert!(__axle_stdlib_concurrent_Semaphore_tryAcquire(handle));
        assert!(!__axle_stdlib_concurrent_Semaphore_tryAcquire(handle));
        __axle_stdlib_concurrent_Semaphore_release(handle);
        assert_eq!(
            __axle_stdlib_concurrent_Semaphore_availablePermits(handle),
            1
        );
        __axle_stdlib_concurrent_Semaphore___release(handle);
    }

    /// A release of a side the caller does not hold raises rather than being
    /// obeyed: obeying it would free a hold somebody else is inside.
    #[test]
    fn test_read_write_lock_refuses_a_release_it_does_not_hold() {
        let handle = __axle_stdlib_concurrent_ReadWriteLock_new();
        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_ReadWriteLock_readUnlock(handle, ptr::null_mut());
        assert!(took_a_raise(), "an unheld read release raises");
        __axle_stdlib_concurrent_ReadWriteLock_writeUnlock(handle, ptr::null_mut());
        assert!(took_a_raise(), "an unheld write release raises");
        __axle_stdlib_concurrent_ReadWriteLock___release(handle);
    }

    /// The class a call raised, with the slot cleared for the next.
    fn raised_class() -> Option<String> {
        let class = AxleException::last_raised().map(|(class, _)| class);
        took_a_raise();
        class
    }

    /// A null handle is answered in the class each verb declares: nothing
    /// from the lock verbs, which declare nothing — their release reports it —
    /// and `InterruptedException` from `acquire`, which declares it.
    #[test]
    fn test_null_handle_raises_only_the_declared_class() {
        AxleException::reset_last_raised();
        __axle_stdlib_concurrent_ReentrantLock_lock(0);
        assert_eq!(raised_class(), None, "lock declares no exception");
        __axle_stdlib_concurrent_ReadWriteLock_readLock(0);
        assert_eq!(raised_class(), None, "readLock declares no exception");
        __axle_stdlib_concurrent_ReadWriteLock_writeLock(0);
        assert_eq!(raised_class(), None, "writeLock declares no exception");
        __axle_stdlib_concurrent_ReentrantLock_unlock(0, ptr::null_mut());
        assert_eq!(
            raised_class().as_deref(),
            Some(exception_name::ILLEGAL_STATE),
            "the paired release reports the handle"
        );
        __axle_stdlib_concurrent_Semaphore_acquire(0, ptr::null_mut());
        assert_eq!(raised_class().as_deref(), Some(exception_name::INTERRUPTED));
    }

    /// A task parked on the lock holds a share the owner's release does not
    /// take: the release drops the registration's share, and the parked task's
    /// re-test reads a live lock.
    #[test]
    fn test_a_waiting_share_survives_the_owner_release() {
        let handle = __axle_stdlib_concurrent_ReentrantLock_new();
        let waiting = waiting::share::<TaskLock>(handle).expect("a live handle yields its lock");
        __axle_stdlib_concurrent_ReentrantLock___release(handle);
        assert!(waiting.try_lock(), "the share reads a live, free lock");
        assert_eq!(Arc::strong_count(&waiting), 1);
    }

    /// The owner's release closes a semaphore a share still waits on, so the
    /// waiter is cut short instead of parked on permits nobody can return.
    #[test]
    fn test_the_owner_release_closes_a_semaphore_a_share_waits_on() {
        let handle = __axle_stdlib_concurrent_Semaphore_new(0);
        let waiting =
            waiting::share::<TaskSemaphore>(handle).expect("a live handle yields its semaphore");
        __axle_stdlib_concurrent_Semaphore___release(handle);
        assert_eq!(waiting.acquire(), Err(Closed));
    }

    /// The same for a read-write lock a writer holds.
    #[test]
    fn test_the_owner_release_closes_a_read_write_lock_a_share_waits_on() {
        let handle = __axle_stdlib_concurrent_ReadWriteLock_new();
        let waiting = waiting::share::<TaskRwLock>(handle).expect("a live handle yields its lock");
        assert!(waiting.try_write());
        __axle_stdlib_concurrent_ReadWriteLock___release(handle);
        assert_eq!(waiting.read(), Err(Closed));
        assert_eq!(waiting.write(), Err(Closed));
        assert_eq!(waiting.write_unlock(), Ok(()));
    }

    // The runtime's task entries, reached by C symbol as compiled code reaches
    // them; the latch tests hold their spellings to the ABI table.
    unsafe extern "C" {
        fn axle_task_spawn(entry: extern "C" fn(*mut u8) -> i64, arg: *mut u8) -> i64;
        fn axle_await(handle: i64) -> i64;
        fn axle_deadline(ms: i64) -> i64;
        fn axle_coro_wait_until(handle: i64, deadline: i64) -> bool;
    }

    /// The lock handle the contending task is handed.
    static CONTENDED: AtomicI64 = AtomicI64::new(0);

    extern "C" fn contends_for_the_lock(_arg: *mut u8) -> i64 {
        __axle_stdlib_concurrent_ReentrantLock_lock(CONTENDED.load(Ordering::SeqCst));
        1
    }

    /// A task waiting in `lock` holds a share of the lock, so the owner's release
    /// of the handle frees nothing under it; the release closes the lock and the
    /// waiter, which declares no exception, returns.
    ///
    /// The release comes while the frame still holds the lock, so the waiter
    /// cannot leave before the liveness is read.
    #[test]
    fn test_a_waiting_task_holds_the_lock_across_the_owner_release() {
        // This thread spawns, so it must not become carrier 0: a libtest worker ends
        // with its test and would strand the task another test parked on it.
        axle_runtime::test_support::stay_outside_the_pool();
        let handle = __axle_stdlib_concurrent_ReentrantLock_new();
        CONTENDED.store(handle, Ordering::SeqCst);
        let lock = Arc::downgrade(
            &waiting::share::<TaskLock>(handle).expect("a live handle yields its lock"),
        );
        __axle_stdlib_concurrent_ReentrantLock_lock(handle);
        // SAFETY: the entry reads only the static above and ignores its argument.
        let waiter = unsafe { axle_task_spawn(contends_for_the_lock, ptr::null_mut()) };
        assert_ne!(waiter, 0, "the carrier hosts the waiter");

        let started = Instant::now();
        while lock.strong_count() < 2 {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "the waiter never took a share of the lock it waits on"
            );
            // SAFETY: `waiter` was minted above on this thread. Driving the loop
            // for a moment runs the waiter if no peer took it.
            let finished = unsafe { axle_coro_wait_until(waiter, axle_deadline(1)) };
            assert!(!finished, "the waiter walked into a lock the frame holds");
        }

        // Taken before the release: the release closes the lock, which lets the
        // waiter go at once, and with it its share.
        let holder = lock
            .upgrade()
            .expect("a waiting task holds a share of the lock it waits on");
        __axle_stdlib_concurrent_ReentrantLock___release(handle);
        assert_eq!(holder.unlock(), Ok(()), "the frame's hold is given up");
        drop(holder);

        // SAFETY: as above; the wait ends once the woken task returns.
        assert_eq!(unsafe { axle_await(waiter) }, 1);
        assert!(
            lock.upgrade().is_none(),
            "the waiting task's share outlived its wait"
        );
    }
}
