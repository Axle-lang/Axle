//! The names the runtime gives its own OS threads — what a debugger, a profiler
//! and a process listing show.
//!
//! One home so a role is spelled once. A leaf of the crate: it imports nothing,
//! so every module that creates a thread names its role here without an edge
//! into the thread seam.

use core::fmt;

/// A peer carrier: a thread running the task scheduler.
pub(crate) const CARRIER: &str = "axle-carrier";

/// A thread a user program `spawn`ed. One name for all of them: they run whatever
/// the program asked for, and the handle says the rest.
pub(crate) const WORKER: &str = "axle-worker";

/// The profiler's interrupt writer, which only a unix host spawns.
#[cfg(unix)]
pub(crate) const PROFILE_WRITER: &str = "axle-prof-writer";

/// The offload pool's workers, followed by their index or `extra`.
const OFFLOAD: &str = "axle-offload";

/// Writes the name of offload worker `index` into `out`.
///
/// Written into the caller's buffer rather than returned as a `String`, so
/// naming a worker allocates nothing.
pub(crate) fn write_offload_worker(out: &mut impl fmt::Write, index: usize) -> fmt::Result {
    write!(out, "{OFFLOAD}-{index}")
}

/// Writes the name of an offload worker the pool grew, which has no fixed index.
pub(crate) fn write_offload_extra_worker(out: &mut impl fmt::Write) -> fmt::Result {
    write!(out, "{OFFLOAD}-extra")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_offload_names_carry_the_prefix_and_the_index() {
        let mut fixed = String::new();
        write_offload_worker(&mut fixed, 3).expect("a String accepts every write");
        assert_eq!(fixed, "axle-offload-3");
        let mut grown = String::new();
        write_offload_extra_worker(&mut grown).expect("a String accepts every write");
        assert_eq!(grown, "axle-offload-extra");
    }
}
