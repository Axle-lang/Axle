//! Windows seam of [`crate::sync`] — the three raw locks, on the kernel's own.
//!
//! Entry: every type here is `const`-constructible, because the platform
//! defines an all-zero value as the initialised state of a slim
//! reader/writer lock and of a condition variable. That is what lets the
//! registries above live in `static`s: a lock needing lazy construction would
//! need a `Once`, and a `Once` is a `std` edge out of the object that carries
//! this crate's `extern "C"` entry points — an edge the linker follows into
//! `std` in every program the compiler produces. Exit: a lock is taken and
//! released by the same thread, and none of them is re-entrant.
//!
//! `SRWLOCK` rather than a hand-rolled futex on `WaitOnAddress`: the address
//! wait lives in an API-set DLL whose import library a `windows-gnu`
//! toolchain does not always carry, while the slim lock and the condition
//! variable are `kernel32` exports present on every target this compiler
//! supports. The declarations are written out here rather than taken from a
//! binding crate, for the reason [`crate::os_time`] gives: the platform
//! surface is a handful of calls, and a dependency the linker must then walk
//! is a poor trade for them.

use core::time::Duration;
use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::ptr;

/// A slim reader/writer lock. One pointer wide, and a null value is the
/// initialised state — the platform's `SRWLOCK_INIT`.
#[repr(C)]
struct Srwlock {
    opaque: *mut c_void,
}

/// A condition variable. One pointer wide, and a null value is the
/// initialised state — the platform's `CONDITION_VARIABLE_INIT`.
#[repr(C)]
struct ConditionVariable {
    opaque: *mut c_void,
}

// kernel32, already on every Axle program's link line.
extern "system" {
    fn AcquireSRWLockExclusive(lock: *mut Srwlock);
    fn ReleaseSRWLockExclusive(lock: *mut Srwlock);
    fn AcquireSRWLockShared(lock: *mut Srwlock);
    /// Answers non-zero when the hold was taken. `BOOLEAN` is a byte, not the
    /// four-byte `BOOL` its siblings return — declaring it wider would read
    /// three bytes the platform never wrote.
    fn TryAcquireSRWLockExclusive(lock: *mut Srwlock) -> u8;
    /// See [`TryAcquireSRWLockExclusive`].
    fn TryAcquireSRWLockShared(lock: *mut Srwlock) -> u8;
    fn ReleaseSRWLockShared(lock: *mut Srwlock);
    fn SleepConditionVariableSRW(
        cond: *mut ConditionVariable,
        lock: *mut Srwlock,
        millis: u32,
        flags: u32,
    ) -> i32;
    fn WakeConditionVariable(cond: *mut ConditionVariable);
    fn WakeAllConditionVariable(cond: *mut ConditionVariable);
}

/// `SleepConditionVariableSRW` with no deadline.
const INFINITE: u32 = u32::MAX;
/// `SleepConditionVariableSRW` flags: the lock is held exclusively.
const EXCLUSIVE_MODE: u32 = 0;

/// Round a wait up to whole milliseconds, which is the granularity the
/// platform sleep takes. Up rather than down, so a sub-millisecond request
/// stays a wait instead of collapsing into a busy loop, and clamped so a very
/// long request becomes a long wait rather than wrapping into a short one.
fn wait_millis(timeout: Option<Duration>) -> u32 {
    match timeout {
        None => INFINITE,
        Some(d) => {
            let millis = d.as_millis() + u128::from(d.subsec_nanos() % 1_000_000 != 0);
            // One below the sentinel: a caller's finite wait must not be
            // silently promoted to an unbounded one.
            millis.min(u128::from(INFINITE - 1)) as u32
        }
    }
}

/// A mutually exclusive lock over nothing — the mechanism [`super::Mutex`]
/// wraps around a value.
pub struct RawMutex {
    lock: UnsafeCell<Srwlock>,
}

// SAFETY: the platform lock is a process-wide object usable from any thread;
// the `UnsafeCell` exists only because the calls take a `*mut`.
unsafe impl Send for RawMutex {}
// SAFETY: as above — serialising concurrent access is what the object is.
unsafe impl Sync for RawMutex {}

impl RawMutex {
    /// A free lock.
    pub const fn new() -> Self {
        Self {
            lock: UnsafeCell::new(Srwlock {
                opaque: ptr::null_mut(),
            }),
        }
    }

    /// Take the lock, blocking until it is free.
    pub fn lock(&self) {
        // SAFETY: the cell holds an initialised `SRWLOCK` for the lifetime of
        // this value, and the platform serialises concurrent calls on it.
        unsafe { AcquireSRWLockExclusive(self.lock.get()) };
    }

    /// Take the lock if it is free right now, answering whether it was taken.
    pub fn try_lock(&self) -> bool {
        // SAFETY: as in `lock`.
        unsafe { TryAcquireSRWLockExclusive(self.lock.get()) != 0 }
    }

    /// Release the lock.
    ///
    /// # Safety
    /// The calling thread must hold this lock — the platform requires the
    /// releasing thread to be the acquiring one.
    pub unsafe fn unlock(&self) {
        // SAFETY: as in `lock`, plus this function's own contract.
        unsafe { ReleaseSRWLockExclusive(self.lock.get()) };
    }

    /// The pointer a condition-variable wait needs to hand back.
    fn as_ptr(&self) -> *mut Srwlock {
        self.lock.get()
    }
}

/// A reader/writer lock over nothing — the mechanism [`super::RwLock`] wraps
/// around a value.
pub struct RawRwLock {
    lock: UnsafeCell<Srwlock>,
}

// SAFETY: as for `RawMutex` — the same platform object, in its shared mode.
unsafe impl Send for RawRwLock {}
// SAFETY: as for `RawMutex`.
unsafe impl Sync for RawRwLock {}

impl RawRwLock {
    /// A free lock.
    pub const fn new() -> Self {
        Self {
            lock: UnsafeCell::new(Srwlock {
                opaque: ptr::null_mut(),
            }),
        }
    }

    /// Take the lock for reading, blocking while a writer holds it.
    pub fn lock_shared(&self) {
        // SAFETY: the cell holds an initialised `SRWLOCK` for the lifetime of
        // this value.
        unsafe { AcquireSRWLockShared(self.lock.get()) };
    }

    /// Take a read hold if no writer holds the lock right now.
    pub fn try_lock_shared(&self) -> bool {
        // SAFETY: as in `lock_shared`.
        unsafe { TryAcquireSRWLockShared(self.lock.get()) != 0 }
    }

    /// Release a read hold.
    ///
    /// # Safety
    /// The calling thread must hold this lock for reading.
    pub unsafe fn unlock_shared(&self) {
        // SAFETY: as in `lock_shared`, plus this function's own contract.
        unsafe { ReleaseSRWLockShared(self.lock.get()) };
    }

    /// Take the lock for writing, blocking until nobody holds it.
    pub fn lock_exclusive(&self) {
        // SAFETY: as in `lock_shared`.
        unsafe { AcquireSRWLockExclusive(self.lock.get()) };
    }

    /// Take a write hold if nobody holds the lock right now.
    pub fn try_lock_exclusive(&self) -> bool {
        // SAFETY: as in `lock_exclusive`.
        unsafe { TryAcquireSRWLockExclusive(self.lock.get()) != 0 }
    }

    /// Release a write hold.
    ///
    /// # Safety
    /// The calling thread must hold this lock for writing.
    pub unsafe fn unlock_exclusive(&self) {
        // SAFETY: as in `lock_shared`, plus this function's own contract.
        unsafe { ReleaseSRWLockExclusive(self.lock.get()) };
    }
}

/// A condition variable over nothing — the mechanism [`super::Condvar`] pairs
/// with a [`RawMutex`].
pub struct RawCondvar {
    cond: UnsafeCell<ConditionVariable>,
}

// SAFETY: the platform condition variable is a process-wide object waited on
// and woken from any thread; the `UnsafeCell` exists only because the calls
// take a `*mut`.
unsafe impl Send for RawCondvar {}
// SAFETY: as above.
unsafe impl Sync for RawCondvar {}

impl RawCondvar {
    /// A condition variable nobody is waiting on.
    pub const fn new() -> Self {
        Self {
            cond: UnsafeCell::new(ConditionVariable {
                opaque: ptr::null_mut(),
            }),
        }
    }

    /// Release `mutex`, park, and retake it. `timeout` caps the park.
    ///
    /// The platform releases and retakes the lock itself, which is what makes
    /// a notification landing between the two impossible to lose.
    ///
    /// # Safety
    /// The calling thread must hold `mutex`.
    pub unsafe fn wait(&self, mutex: &RawMutex, timeout: Option<Duration>) {
        // SAFETY: both cells hold initialised platform objects for the
        // lifetime of their values, and the caller holds `mutex` as this
        // function's contract requires. A refusal (the timeout elapsing) is
        // answered by the caller's own re-check.
        unsafe {
            SleepConditionVariableSRW(
                self.cond.get(),
                mutex.as_ptr(),
                wait_millis(timeout),
                EXCLUSIVE_MODE,
            );
        }
    }

    /// Wake one waiter, if any is parked.
    pub fn notify_one(&self) {
        // SAFETY: the cell holds an initialised condition variable for the
        // lifetime of this value.
        unsafe { WakeConditionVariable(self.cond.get()) };
    }

    /// Wake every waiter parked on this variable.
    pub fn notify_all(&self) {
        // SAFETY: as in `notify_one`.
        unsafe { WakeAllConditionVariable(self.cond.get()) };
    }
}

impl Default for RawMutex {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for RawRwLock {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for RawCondvar {
    fn default() -> Self {
        Self::new()
    }
}
