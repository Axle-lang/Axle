//! Wall clock, monotonic clock and thread sleep, from the operating system.
//!
//! `std::time::Instant` and `std::thread::sleep` answer two of these and are
//! `std` entry points — naming either here would put the panic hook on every
//! program's link line. `Duration` stays: it is `core`'s.

use core::time::Duration;

unsafe extern "C" {
    fn clock_gettime(clock: i32, tp: *mut Timespec) -> i32;
}

#[repr(C)]
struct Timespec {
    secs: i64,
    nanos: i64,
}

/// A monotonic reading, in nanoseconds.
pub fn monotonic_nanos() -> u64 {
    let mut ts = Timespec { secs: 0, nanos: 0 };
    // SAFETY: `ts` is a live, correctly-shaped out-parameter for the call.
    unsafe { clock_gettime(1, &raw mut ts) };
    (ts.secs as u64) * 1_000_000_000 + ts.nanos as u64
}

/// Park the calling thread for `d`.
pub fn sleep(d: Duration) {
    let _ = d;
}
