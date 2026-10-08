//! Thread sleep, from the operating system.
//!
//! Not `std::thread::sleep`, for the reason [`crate::os_time`] gives for the
//! clocks: the linker follows an edge into `std` whether or not it is reached,
//! and it brings `std`'s panic machinery into every program. This module takes
//! the clock's unit conversions from [`crate::os_time`], never the reverse.
//!
//! **The platform lives in the `sys` blocks at the bottom** and nowhere else. A
//! target that is neither Windows nor unix fails to compile rather than losing
//! its sleep silently.
//!
//! Entry: callable at any point, from any thread. Exit: total. A negative
//! duration is a no-op, and a short one is rounded **up** to what the platform
//! can serve, never down to no wait.

use core::time::Duration;

use crate::os_time::duration_nanos;

/// Block the calling thread for `millis` milliseconds.
///
/// A negative duration is a no-op, not a hang: widened unsigned, the sign bit
/// would turn a caller's arithmetic slip into what looks like a deadlock.
pub fn sleep_millis(millis: i64) {
    if millis <= 0 {
        return;
    }
    sys::sleep_millis(millis as u64);
}

/// Block the calling thread for at least `at_least`, at the platform's finest
/// sleep rather than its millisecond one.
///
/// The event loop's idle tick is a fraction of a millisecond, which a default
/// Windows `Sleep(1)` stretches to a whole timer period. Where no finer sleep
/// exists the request is rounded **up**, never down to zero: a park rounded to
/// no pause is a busy loop.
pub(crate) fn sleep_at_least(at_least: Duration) {
    let nanos = duration_nanos(at_least);
    if nanos == 0 {
        return;
    }
    sys::sleep_nanos(nanos);
}

/// Release what this thread's sleeps cached — the high-resolution timer on
/// Windows. Called by [`crate::thread_teardown::run`].
pub(crate) fn teardown() {
    sys::teardown();
}

#[cfg(windows)]
mod sys {
    use core::ffi::c_void;

    use crate::lazy_slot::LazySlot;
    use crate::os_time::NANOS_PER_MILLI;
    use crate::win32;

    // Declared here rather than taken from `windows-sys`, for the reason the
    // clock's own declarations are.
    extern "system" {
        fn Sleep(millis: u32);
        fn CreateWaitableTimerExW(
            attrs: *mut c_void,
            name: *const u16,
            flags: u32,
            access: u32,
        ) -> *mut c_void;
        fn SetWaitableTimer(
            timer: *mut c_void,
            due: *const i64,
            period: i32,
            routine: *mut c_void,
            routine_arg: *mut c_void,
            resume: i32,
        ) -> i32;
    }

    /// A waitable timer that fires at the resolution of the performance
    /// counter rather than at the scheduler's tick.
    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
    /// The access right a timer needs to be both set and waited on.
    const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
    /// Nanoseconds per `FILETIME` interval, the unit a timer's due time is in.
    const NANOS_PER_100NS: u64 = 100;

    /// A high-resolution waitable timer owned by one thread and re-armed for
    /// each sleep, so a sleep costs a wait and not a kernel object.
    struct HighResolutionTimer(*mut c_void);

    impl HighResolutionTimer {
        /// `None` on a system that has none (before Windows 10 1803).
        fn create() -> Option<Self> {
            // SAFETY: null attributes and name, a documented flag and access
            // mask; the call only answers a handle or null.
            let timer = unsafe {
                CreateWaitableTimerExW(
                    core::ptr::null_mut(),
                    core::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            };
            (!timer.is_null()).then_some(Self(timer))
        }

        /// Whether the timer was armed and waited out. A refused wait returns at
        /// once, so it answers `false` and the caller sleeps the long way:
        /// counting it as slept would turn an idle park into a spin.
        fn sleep(&self, nanos: u64) -> bool {
            // Negative: a due time relative to now, in 100 ns intervals.
            let due = -(nanos.div_ceil(NANOS_PER_100NS).min(i64::MAX as u64) as i64);
            // SAFETY: `self.0` is the live handle `create` returned and `due` a
            // live `i64`; no completion routine is registered.
            unsafe {
                let armed = SetWaitableTimer(
                    self.0,
                    &due,
                    0,
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    0,
                ) != 0;
                armed && win32::WaitForSingleObject(self.0, win32::INFINITE) != win32::WAIT_FAILED
            }
        }
    }

    impl Drop for HighResolutionTimer {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by this value and closed only here.
            unsafe { win32::CloseHandle(self.0) };
        }
    }

    thread_local! {
        /// This thread's timer, `None` once creation was refused so a system
        /// without one is asked once. A [`LazySlot`] for the reason every
        /// per-thread cache uses one, released by [`teardown`].
        static TIMER: LazySlot<Option<HighResolutionTimer>> = const { LazySlot::new() };
    }

    /// Sleep `nanos` on this thread's high-resolution timer, or — where there
    /// is none — on `Sleep`, rounded up.
    pub(super) fn sleep_nanos(nanos: u64) {
        let slept = TIMER.with(|slot| {
            slot.with(HighResolutionTimer::create, |timer| {
                timer.as_ref().is_some_and(|timer| timer.sleep(nanos))
            })
        });
        if !slept {
            sleep_millis(nanos.div_ceil(NANOS_PER_MILLI));
        }
    }

    /// Close this thread's timer.
    pub(super) fn teardown() {
        TIMER.with(LazySlot::clear);
    }

    pub(super) fn sleep_millis(millis: u64) {
        // `Sleep` takes a `u32`; a longer wait is served by repeating it
        // rather than by truncating, which would return early.
        let mut left = millis;
        while left > 0 {
            let slice = left.min(u64::from(u32::MAX - 1));
            // SAFETY: a scalar-argument call with no failure mode.
            unsafe { Sleep(slice as u32) };
            left -= slice;
        }
    }
}

#[cfg(unix)]
mod sys {
    use crate::os_time::{NANOS_PER_MILLI, NANOS_PER_SEC};

    pub(super) fn sleep_millis(millis: u64) {
        sleep_nanos(millis.saturating_mul(NANOS_PER_MILLI));
    }

    /// Nothing is cached per thread: `nanosleep` needs no kernel object.
    pub(super) fn teardown() {}

    /// A signal cuts `nanosleep` short and reports what is left in `rem`;
    /// resuming with the remainder makes this a sleep of the requested length.
    ///
    /// The loop tests the **remainder**, not `errno`: `EINTR` is the only
    /// failure that leaves one, and the errno slot's spelling is per-platform
    /// (`__errno_location` on glibc, `__error` elsewhere). Any other failure
    /// leaves `rem` zero and ends the loop.
    pub(super) fn sleep_nanos(nanos: u64) {
        let total_nanos = nanos.min(i64::MAX as u64) as i64;
        let mut req = libc::timespec {
            tv_sec: (total_nanos / (NANOS_PER_SEC as i64)) as libc::time_t,
            tv_nsec: (total_nanos % (NANOS_PER_SEC as i64)) as _,
        };
        let mut rem = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        loop {
            // SAFETY: both structs are live for the call, which writes only
            // `rem`.
            let rc = unsafe { libc::nanosleep(&req, &mut rem) };
            if rc == 0 || (rem.tv_sec == 0 && rem.tv_nsec == 0) {
                return;
            }
            req = rem;
            rem = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
        }
    }
}

#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime::os_sleep has no sleep for this target — widen the `sys` \
     blocks in this module, the way `os_thread` names its own seam."
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_time::Monotonic;

    /// A sub-millisecond wait still waits. The assertion is on the clock, since
    /// a park that returned instantly would pass an "it was called" test.
    #[test]
    fn test_sleep_at_least_a_sub_millisecond_wait_is_never_rounded_down() {
        let started = Monotonic::now();
        sleep_at_least(Duration::from_micros(200));
        let waited = Monotonic::now().saturating_duration_since(started);
        assert!(
            waited >= Duration::from_micros(200),
            "a 200 us park returned after {waited:?} — rounded down to nothing"
        );
    }

    #[test]
    fn test_sleep_at_least_a_zero_wait_returns_at_once() {
        let started = Monotonic::now();
        sleep_at_least(Duration::ZERO);
        let waited = Monotonic::now().saturating_duration_since(started);
        assert!(waited < Duration::from_secs(1), "a zero wait blocked");
    }
}
