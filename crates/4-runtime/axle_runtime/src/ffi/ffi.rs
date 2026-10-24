#![allow(clippy::not_unsafe_ptr_arg_deref)]
//! FFI (Foreign Function Interface) exports for LLVM codegen.
//!
//! Provides C-compatible exports (`extern "C"`) for core runtime functions.
//! Available to compiled Axle programs via LLVM linker.
//!
//! # Safety
//!
//! These functions take raw pointers as part of the C FFI boundary. The safety invariants
//! are maintained by the Axle compiler, which generates calls to these functions with
//! valid pointers (e.g., string literals for format strings). Callers are responsible
//! for ensuring pointer validity.

use core::time::Duration;

use crate::os_time::{self, Monotonic};
use crate::task::tcb::current_task_handle;
use crate::{alloc_stats, carrier, coro, halt, os_sleep};

// ============ System Functions (available to lli) ============

/// __axle_exit(code) - terminate program with exit code
/// (prefixed __axle_ to avoid shadowing C stdlib exit)
///
/// The single point every compiled program leaves through. It writes no
/// allocation tally — see [`__axle_stats_exit`].
#[no_mangle]
pub extern "C" fn __axle_exit(code: i32) -> ! {
    // Through [`crate::halt`], which states why this is libc's `exit` and not
    // `std::process::exit`. Every write through `axle_printf_*` has already
    // flushed, so nothing is lost by not unwinding.
    halt::exit(code)
}

/// The `--alloc-stats` exit: write the tally, then leave.
///
/// The redirect table that swaps every allocator for its counting stand-in
/// swaps the exit for this too, so a build that did not ask to be measured
/// never names it.
///
/// Separate from `__axle_exit` because a *runtime* guard cannot keep the cost
/// off an unmeasured build: `report` formats, formatting reaches the panic
/// path, and code that is merely unreachable at runtime is still linked. Only
/// deciding at codegen lets the linker drop the chain.
#[no_mangle]
pub extern "C" fn __axle_stats_exit(code: i32) -> ! {
    alloc_stats::report();
    // Through [`crate::halt`], for the reason `__axle_exit` gives — and it
    // matters more here, because this function shares a codegen unit with that
    // one: an undefined `std::process::exit` in this object is followed by the
    // linker in *every* program, measured or not.
    halt::exit(code)
}

/// sleep(millis) - pause execution for N milliseconds
///
/// A task parks on a timer its carrier settles, so the other tasks sharing the
/// thread keep running through the pause. A plain frame whose thread carries
/// tasks — a carrier, or one holding rows its loop can advance — runs that loop
/// until the deadline, since the tasks it would otherwise hold may be what it
/// is waiting for. A plain frame with nothing to run sleeps the thread. A
/// non-positive duration is a no-op on all three.
#[no_mangle]
pub extern "C" fn __axle_sleep(millis: i64) {
    let Ok(positive) = u64::try_from(millis) else {
        return;
    };
    if positive == 0 {
        return;
    }
    let pause = Duration::from_millis(positive);
    if current_task_handle().is_some() {
        coro::sleep_in_task(pause);
    } else if carrier::frame_has_work() {
        carrier::drive_until(Monotonic::now().saturating_add(pause));
    } else {
        os_sleep::sleep_millis(millis);
    }
}

/// now() - current time in milliseconds since Unix epoch
#[no_mangle]
pub extern "C" fn __axle_now() -> i64 {
    os_time::wall_clock_millis()
}

// ============ Memory / Ownership ============
// Real implementations live in axle_runtime::arena and axle_runtime::refcount.
// Re-exported here for documentation coherence.
pub use crate::arena::{axle_arena_allocate, axle_arena_reset};
pub use crate::refcount::{
    axle_refcount_decrement, axle_refcount_increment, axle_shared_alloc, axle_shared_free,
};

// ============ Exception Handling ============
// `__axle_throw` lives in `crate::exception` (setjmp/longjmp-backed).

#[cfg(test)]
#[path = "contract.rs"]
mod contract;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::carrier::axle_await;

    /// The two entry points carry their contract across the C-ABI boundary:
    /// a plausible epoch, and a negative sleep that does not block. What each
    /// answer is built from is `os_time`'s own business, and tested there.
    #[test]
    fn test_now_returns_plausible_epoch_millis() {
        let first = __axle_now();
        assert!(first > 1_672_531_200_000, "implausible epoch ms: {first}");
        assert!(__axle_now() >= first, "the clock must not go backwards");
    }

    extern "C" fn sleeps_then_answers_one(_arg: *mut u8) -> i64 {
        __axle_sleep(300);
        1
    }

    /// A task that sleeps hands its carrier back instead of holding the thread:
    /// the step that runs it returns at the park, long before the sleep is over.
    #[test]
    fn test_sleep_in_a_task_parks_the_task_instead_of_blocking_the_carrier() {
        std::thread::spawn(|| {
            // SAFETY: the entry reads nothing from its argument.
            let task = unsafe {
                crate::carrier::axle_task_spawn(sleeps_then_answers_one, core::ptr::null_mut())
            };
            let started = std::time::Instant::now();
            assert!(crate::carrier::run_step(), "the task runs and parks");
            assert!(
                started.elapsed() < std::time::Duration::from_millis(150),
                "the carrier was held for the task's whole sleep"
            );
            // SAFETY: `task` was minted by the spawn above on this thread.
            assert_eq!(unsafe { axle_await(task) }, 1);
            crate::thread_teardown::run();
        })
        .join()
        .expect("the carrier thread");
    }

    /// A plain frame that sleeps on a thread carrying tasks runs them through
    /// the pause: a frame polling a flag its tasks set, between sleeps, would
    /// otherwise wait for ever on a carrier with no peer to run them.
    #[test]
    fn test_sleep_on_a_plain_frame_runs_the_tasks_its_thread_carries() {
        use core::sync::atomic::{AtomicBool, Ordering};

        static SET: AtomicBool = AtomicBool::new(false);
        extern "C" fn sets_the_flag(_arg: *mut u8) -> i64 {
            SET.store(true, Ordering::SeqCst);
            0
        }

        std::thread::spawn(|| {
            // SAFETY: the entry reads nothing from its argument.
            let task =
                unsafe { crate::carrier::axle_task_spawn(sets_the_flag, core::ptr::null_mut()) };
            assert_ne!(task, 0, "the thread hosts the task");
            __axle_sleep(20);
            assert!(
                SET.load(Ordering::SeqCst),
                "the sleep held the thread's task instead of running it"
            );
            // SAFETY: `task` was minted by the spawn above on this thread.
            assert_eq!(unsafe { axle_await(task) }, 0);
            crate::thread_teardown::run();
        })
        .join()
        .expect("the sleeping thread");
    }

    #[test]
    fn test_sleep_negative_millis_is_a_noop_not_a_multi_year_hang() {
        let before = __axle_now();
        __axle_sleep(-500);
        assert!(
            __axle_now() - before < 200,
            "a negative-duration sleep must be a no-op, not hang"
        );
    }
}
