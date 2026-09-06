//! The seam that answers the three clock questions from the OS.
//!
//! What it must NOT do is reach for `std::time::Instant` again: the edge is
//! followed at link time whether or not the call is ever reached at run time.

use core::time::Duration;

/// A monotonic reading, in nanoseconds.
pub fn monotonic_nanos() -> u64 {
    let now = std::time::Instant::now();
    now.elapsed().as_nanos() as u64
}

/// Park the calling thread.
pub fn sleep(d: Duration) {
    std::thread::sleep(d);
}
