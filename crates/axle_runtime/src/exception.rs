//! Exception runtime — `try` / `catch` / `throw` via setjmp/longjmp.
//!
//! Audit V4 §18 Phase H.6.1. Real LLVM landing pads are not exposed
//! by inkwell 0.5 and Windows MSVC uses SEH (`__CxxFrameHandler3` /
//! `.pdata` / `.xdata`) which is likewise unreachable from Rust
//! without extra tooling. Instead we emulate C++-style stack
//! unwinding with a thread-local stack of `jmp_buf`s:
//!
//! 1. Codegen lowers a `try { body } catch …` to
//!    `axle_try_enter(jb); if (rv == 0) { body; axle_try_leave(jb); }`
//!    `else { dispatch(); }`.
//! 2. `__axle_throw(exc)` parks `exc` in a thread-local slot, pops
//!    the top `jmp_buf`, and `longjmp`s into it. The corresponding
//!    `axle_try_enter` returns non-zero and control resumes in the
//!    `catch` dispatcher.
//! 3. If the stack is empty, `__axle_throw` prints and exits — the
//!    same behaviour the previous stub had for unhandled exceptions.
//!
//! Limitations carried forward from the setjmp/longjmp model:
//! - No Rust-style stack unwinding: destructors on the Rust side
//!   between try-enter and throw are skipped. The MVP compiles
//!   Axle to straight-line LLVM with no implicit RAII, so this is
//!   acceptable; defers are tracked separately by the codegen.
//! - Single-threaded for now — the runtime does not yet spawn
//!   worker threads, and each thread's JMP_STACK is local.
//!
//! The public ABI is exported via `#[no_mangle] extern "C"` symbols
//! so codegen can emit straight `call`s.

use std::cell::{Cell, RefCell};
use std::os::raw::{c_int, c_void};
use std::ptr::null_mut;

extern "C" {
    fn axle_setjmp(env: *mut c_void) -> c_int;
    fn axle_longjmp(env: *mut c_void, val: c_int) -> !;
    fn axle_jmp_buf_size() -> usize;
}

thread_local! {
    /// Stack of active `jmp_buf`s — the top one is targeted by the
    /// next `__axle_throw`.
    static JMP_STACK: RefCell<Vec<*mut c_void>> = const { RefCell::new(Vec::new()) };
    /// The exception object most recently passed to `__axle_throw`.
    /// Cleared by `axle_clear_exception` after the catch binds it.
    static CURRENT_EXCEPTION: Cell<*mut u8> = const { Cell::new(null_mut()) };
}

/// Returns the size in bytes of the platform's `jmp_buf`. Codegen
/// must allocate at least this many bytes on the stack for the
/// first argument of `axle_try_enter`.
///
/// # Safety
/// Pure query — no pointers consumed or produced.
#[no_mangle]
pub unsafe extern "C" fn axle_runtime_jmp_buf_size() -> usize {
    axle_jmp_buf_size()
}

/// Register `env` as the target of the next `__axle_throw` and call
/// `setjmp`. Returns 0 on the normal (non-throwing) path; non-zero
/// when resumed via `longjmp` (i.e. an exception was thrown).
///
/// # Safety
/// `env` must point to at least `axle_runtime_jmp_buf_size()` bytes
/// of writable storage that stays live until the matching
/// `axle_try_leave` (normal path) or `__axle_throw` (catch path).
#[no_mangle]
pub unsafe extern "C" fn axle_try_enter(env: *mut c_void) -> c_int {
    JMP_STACK.with(|s| s.borrow_mut().push(env));
    axle_setjmp(env)
}

/// Pop the `jmp_buf` registered by the matching `axle_try_enter`.
/// Called on the normal (non-throwing) exit path so the stack
/// stays balanced.
///
/// # Safety
/// Must be paired with a prior `axle_try_enter` on the same thread.
#[no_mangle]
pub unsafe extern "C" fn axle_try_leave(_env: *mut c_void) {
    JMP_STACK.with(|s| {
        let _ = s.borrow_mut().pop();
    });
}

/// Retrieve the exception currently being propagated — populated
/// by `__axle_throw` before the `longjmp`. The catch block reads
/// this, binds it to the local, then clears it.
///
/// # Safety
/// Pointer validity is the thrower's responsibility. Returns
/// `null` when no exception is active.
#[no_mangle]
pub unsafe extern "C" fn axle_current_exception() -> *mut u8 {
    CURRENT_EXCEPTION.with(|c| c.get())
}

/// Reset the current-exception slot. Called by the catch dispatcher
/// once it's bound the exception to a local, so a subsequent clean
/// path doesn't re-observe a stale pointer.
///
/// # Safety
/// No-op on the slot — always safe to call.
#[no_mangle]
pub unsafe extern "C" fn axle_clear_exception() {
    CURRENT_EXCEPTION.with(|c| c.set(null_mut()));
}

/// Propagate `exception` to the nearest enclosing `try`. If no
/// handler is active, print an unhandled-exception diagnostic and
/// exit(1) — mirroring the behaviour of the previous stub.
///
/// # Safety
/// `exception` becomes the `CURRENT_EXCEPTION` for the catch block.
/// Callers must ensure it points to a valid, live Axle exception
/// object for the duration of the catch-handler's body. `longjmp`
/// skips any Rust destructors on the stack between enter and throw;
/// callers must not hold Rust RAII guards across the boundary.
#[no_mangle]
pub unsafe extern "C" fn __axle_throw(exception: *mut u8) -> ! {
    CURRENT_EXCEPTION.with(|c| c.set(exception));
    let top = JMP_STACK.with(|s| s.borrow_mut().pop());
    if let Some(env) = top {
        axle_longjmp(env, 1);
    }
    eprintln!(
        "Axle runtime: unhandled exception at {:p}",
        exception
    );
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Balanced enter/leave must not leave anything on JMP_STACK.
    #[test]
    fn enter_leave_is_balanced() {
        unsafe {
            let size = axle_jmp_buf_size();
            let mut buf = vec![0u8; size];
            let env = buf.as_mut_ptr() as *mut c_void;
            let rv = axle_try_enter(env);
            assert_eq!(rv, 0, "normal-path setjmp returns 0");
            axle_try_leave(env);
            JMP_STACK.with(|s| assert!(s.borrow().is_empty()));
        }
    }

    /// Jmp buf size must at least accommodate a few pointers worth
    /// of state on every platform we care about.
    #[test]
    fn jmp_buf_size_is_reasonable() {
        unsafe {
            let size = axle_jmp_buf_size();
            assert!(size >= 16, "jmp_buf is at least 16 bytes");
            assert!(size <= 1024, "jmp_buf should fit in a KB");
        }
    }

    /// current_exception starts null and is clearable.
    #[test]
    fn current_exception_starts_null() {
        unsafe {
            axle_clear_exception();
            assert!(axle_current_exception().is_null());
        }
    }
}
