//! The idle park's offload probe must not be what starts the worker pool.
//!
//! Its own integration binary, and therefore its own process: the property is
//! about the state before *anything* offloads, which a unit test sharing a
//! process with the pool's own tests cannot observe.

/// The reactor's archive, for this test binary.
///
/// It links `axle_runtime`'s rlib, whose object carries `axle_reactor_*` as
/// undefined symbols — the event queue is reached across the C boundary. A
/// test binary has no compiler to put `libaxle_reactor.a` on its link line,
/// so it names the crate here: as `_`, because nothing is imported from it,
/// and without this line rustc drops an rlib no Rust item references.
extern crate axle_reactor as _;

use axle_runtime::coro::{has_pending, pool_is_started};
use axle_runtime::thread::threads_spawned;

/// `coro_scheduler::park_with_cap` calls `has_pending()` on every idle round.
/// A probe that started the pool would give a program that never offloads four
/// OS threads, and would latch the multi-threaded flag — taking every
/// collection handle in the process off its single-threaded path for the rest
/// of the run.
#[test]
fn test_the_idle_park_probe_does_not_start_the_offload_pool() {
    assert!(
        !pool_is_started(),
        "the pool was already started before this test probed anything"
    );

    for _ in 0..8 {
        assert!(!has_pending(), "no job was ever submitted");
    }

    assert!(
        !pool_is_started(),
        "the readiness probe started the offload pool"
    );
    assert!(
        !threads_spawned(),
        "the readiness probe latched the multi-threaded flag"
    );
}
