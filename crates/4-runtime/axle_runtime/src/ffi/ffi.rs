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

// ============ System Functions (available to lli) ============

/// __axle_exit(code) - terminate program with exit code
/// (prefixed __axle_ to avoid shadowing C stdlib exit)
///
/// The single point every compiled program leaves through. It writes no
/// allocation tally — see [`__axle_stats_exit`].
#[no_mangle]
pub extern "C" fn __axle_exit(code: i32) -> ! {
    // libc's `exit`, not `std::process::exit`: the Rust one is reachable
    // from the panic printer, which the linker then keeps. Every write
    // through `axle_printf_*` has already flushed, so nothing is lost.
    //
    // SAFETY: libc's `exit`, which does not return.
    unsafe { libc::exit(code) }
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
    crate::alloc_stats::report();
    // libc's `exit`, for the reason `__axle_exit` gives — and it matters more
    // here, because this function shares a codegen unit with that one: an
    // undefined `std::process::exit` in this object is followed by the linker
    // in *every* program, measured or not.
    //
    // SAFETY: libc's `exit`, which does not return.
    unsafe { libc::exit(code) }
}

/// sleep(millis) - pause execution for N milliseconds
#[no_mangle]
pub extern "C" fn __axle_sleep(millis: i64) {
    crate::os_time::sleep_millis(millis)
}

/// now() - current time in milliseconds since Unix epoch
#[no_mangle]
pub extern "C" fn __axle_now() -> i64 {
    crate::os_time::wall_clock_millis()
}

// ============ Memory / Ownership ============
// Real implementations live in axle_runtime::arena and axle_runtime::refcount.
// Re-exported here for documentation coherence.
pub use crate::arena::{axle_arena_allocate, axle_arena_reset};
pub use crate::refcount::{
    axle_refcount_decrement, axle_refcount_increment, axle_shared_alloc, axle_shared_free,
};

// ============ Concurrency ============
// Real implementations live in `crate::thread` and `crate::spawn_args`. The
// `axle_thread_spawn` / `axle_thread_await` symbols are the uniform ABI
// that `hir_codegen::concurrency` lowers to.
pub use crate::spawn_args::{axle_spawn_args_alloc, axle_spawn_args_free};
pub use crate::thread::{axle_thread_await, axle_thread_spawn};

// ============ Exception Handling ============
// `__axle_throw` lives in `crate::exception` (setjmp/longjmp-backed).

#[cfg(test)]
mod tests {
    use super::*;

    /// The two entry points carry their contract across the C-ABI boundary:
    /// a plausible epoch, and a negative sleep that does not block. What each
    /// answer is built from is `os_time`'s own business, and tested there.
    #[test]
    fn test_now_returns_plausible_epoch_millis() {
        let first = __axle_now();
        assert!(first > 1_672_531_200_000, "implausible epoch ms: {first}");
        assert!(__axle_now() >= first, "the clock must not go backwards");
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
