//! What a runtime-spawned thread hands back before it ends.
//!
//! Every per-thread cache in this runtime is reached through a
//! [`LazySlot`](crate::lazy_slot::LazySlot) holding a **raw pointer**,
//! never a value with drop glue. That is not a style choice: a
//! thread-local whose value must be dropped makes the compiler emit a TLS
//! teardown callback, the PE's TLS directory references it, and the
//! linker therefore treats it as a root `/OPT:REF` cannot discard. It
//! reaches std's TLS teardown, the panic hook, the backtrace printer and
//! the symbol demangler — in every binary the compiler produces,
//! including one whose `main` is `return 0`. The measurement is in
//! `.claude/roadmap/perf.md` §6.9.
//!
//! So the teardown is explicit, and this is where it is collected. [`run`]
//! is called at the end of the body of every thread the runtime spawns
//! ([`crate::thread::axle_thread_spawn`]) — the last point at which that
//! thread's slots are still reachable.
//!
//! The **main thread never calls it**, deliberately. Process exit reclaims
//! the same memory, nothing runs afterwards that could observe the
//! difference, and calling it would mean deciding where "the end of main"
//! is for a program that may leave through any of several exits.
//!
//! Each participant's own `teardown` is idempotent and skips a slot the
//! thread never populated, so a second call — or a call on a thread that
//! cached nothing — does nothing. A thread that keeps working afterwards
//! gets fresh caches, not dangling ones.
//!
//! # What this does not cover
//!
//! A thread the runtime did not create never reaches [`run`], and it can
//! populate the same slots: a callback the host calls back on, a native shim
//! that spawns its own worker, an embedding application's thread that calls
//! into Axle. Each such thread that ends leaks what it cached — an arena, a
//! frame pool, a poller (**and its OS descriptor**), and the blocks its
//! recyclers hold.
//!
//! The main thread's exemption above does not extend to these, and the
//! difference is that it is one thread: a host that calls in from a fresh
//! thread per event leaks once per event, unbounded. The exit is a teardown
//! hooked to the FFI entry path, which needs a per-thread first-call marker —
//! and a marker with drop glue is the TLS callback this whole arrangement
//! exists to keep out of the binary. Until an entry-path hook exists that
//! does not reintroduce it, an embedder that spawns its own threads and calls
//! into Axle from them is outside what this module reclaims.

use crate::exception::native_throw;
use crate::{arena, coro_scheduler, frame_pool, io_poller, shared_cache, string_cache};

/// Hand back every per-thread cache of the calling thread.
///
/// The order runs one way: a participant that releases *into* another's cache
/// goes first. It binds at one place — the exception message buffer returns
/// its block to the **string recycler** — so the two block recyclers come
/// last, or they would retain again on the way out.
pub(crate) fn run() {
    // Releases into the string recycler, so it goes first — see above.
    native_throw::teardown();
    // The reactor: its event queue holds an OS descriptor, and the ready
    // set is what the queue fills.
    coro_scheduler::teardown();
    io_poller::teardown();
    // The registry of this thread's live tasks, then the allocation
    // caches that outlive individual tasks.
    crate::thread::teardown();
    arena::teardown();
    frame_pool::teardown();
    // The size-classed recyclers: the depth cap bounds what one live thread
    // retains, this bounds what a program's dead threads retain.
    shared_cache::teardown();
    string_cache::teardown();
}

#[cfg(test)]
mod tests {
    use crate::string_cache;

    #[test]
    fn test_run_on_a_thread_that_cached_nothing_does_nothing() {
        // The ordinary case: a worker that neither spawned, awaited, nor
        // allocated. It must not fault on a slot it never populated.
        std::thread::spawn(super::run)
            .join()
            .expect("teardown must not panic on an untouched thread");
    }

    #[test]
    fn test_run_is_idempotent() {
        std::thread::spawn(|| {
            super::run();
            super::run();
        })
        .join()
        .expect("a second teardown must find every slot already empty");
    }

    /// A thread that keeps working after a teardown gets fresh caches
    /// rather than dangling ones — the property that makes calling `run`
    /// at the end of a body safe even if the body is not quite over.
    #[test]
    fn test_a_thread_still_works_after_its_teardown() {
        std::thread::spawn(|| {
            super::run();
            let handle = crate::thread::next_handle();
            assert!(handle > 0);
            super::run();
        })
        .join()
        .expect("the thread completes after being torn down and used again");
    }

    /// A thread that ends does not carry its retained blocks out of the
    /// program. Without the recycler calls in `run` the class still holds
    /// them and nothing else in the crate notices.
    #[test]
    fn test_run_drains_the_block_recyclers() {
        std::thread::spawn(|| {
            let total = 8 + 7 + 1;
            // SAFETY: every buffer is taken and returned here, and none is
            // referenced after its free.
            unsafe {
                let blocks: Vec<*mut u8> = (0..4)
                    .map(|_| string_cache::axle_string_pool_alloc(total))
                    .collect();
                for b in &blocks {
                    assert!(!b.is_null());
                    string_cache::axle_string_pool_free(*b, total);
                }
            }
            assert!(
                string_cache::retained_blocks() > 0,
                "the pool must be holding something for the drain to observe"
            );
            super::run();
            assert_eq!(
                string_cache::retained_blocks(),
                0,
                "a thread that ends hands its retained blocks back"
            );
        })
        .join()
        .expect("the thread completes");
    }
}
