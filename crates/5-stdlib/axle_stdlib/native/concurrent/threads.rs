//! Thread identity for `std/concurrent::Thread`.
//!
//! `Thread` and `ThreadPoolExecutor` are pure Axle
//! (`axle/concurrent/concurrent.axle`). The one thing they take from Rust is a
//! process-wide counter, because Axle has no writable global. Nothing here
//! spawns: the Runnable callback ABI that would let `start()` / `execute()` run
//! anything is not wired, and naming `std::thread` would link `std`'s codegen
//! unit into every compiled program.

use core::sync::atomic::{AtomicI64, Ordering};

use axle_stdlib_macros::axle_native;

/// The id the next `Thread` receives. Starts at 1 so 0 never names a thread.
static NEXT_THREAD_ID: AtomicI64 = AtomicI64::new(1);

#[axle_native]
fn __axle_stdlib_concurrent___nextThreadId() -> i64 {
    NEXT_THREAD_ID.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_next_thread_id_successive_calls_are_distinct_and_nonzero() {
        let first = __axle_stdlib_concurrent___nextThreadId();
        let second = __axle_stdlib_concurrent___nextThreadId();
        assert_ne!(first, 0);
        assert_ne!(first, second);
    }
}
