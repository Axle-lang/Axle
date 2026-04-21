//! Exception runtime — `throw` + thread-local exception slot.
//!
//! Audit V4 §18 Phase H.6. Originally this module exported
//! `setjmp`/`longjmp`-based `try_enter`/`try_leave` primitives, but
//! that model is incompatible with LLVM-generated code on Windows
//! MSVC (setjmp there needs SEH unwind metadata that LLVM doesn't
//! emit automatically) and with Rust stack frames on any platform
//! (setjmp must be in the caller's frame — wrapping it is UB once
//! the wrapper returns).
//!
//! The proper cross-platform fix is LLVM's native
//! `invoke`/`landingpad`/`resume` with a personality function; that
//! lands in a follow-up. For now this module keeps only the pieces
//! that remain useful:
//!
//! - `CURRENT_EXCEPTION` — thread-local slot populated by
//!   `__axle_throw`, read by catch dispatchers once landing pads
//!   exist.
//! - `__axle_throw(exc)` — sets the slot, prints + exit(1). No
//!   unwinding happens today, so a `throw` that isn't caught by a
//!   proper landing pad terminates the program (same behaviour as
//!   the pre-H.6 stub).

use std::cell::Cell;
use std::ptr::null_mut;

thread_local! {
    /// The exception object most recently passed to `__axle_throw`.
    /// Cleared by `axle_clear_exception` after the catch binds it
    /// (once real landing pads are wired up).
    static CURRENT_EXCEPTION: Cell<*mut u8> = const { Cell::new(null_mut()) };
}

/// Retrieve the exception currently being propagated.
///
/// # Safety
/// Pointer validity is the thrower's responsibility. Returns
/// `null` when no exception is active.
#[no_mangle]
pub unsafe extern "C" fn axle_current_exception() -> *mut u8 {
    CURRENT_EXCEPTION.with(|c| c.get())
}

/// Reset the current-exception slot.
///
/// # Safety
/// No-op on the slot — always safe to call.
#[no_mangle]
pub unsafe extern "C" fn axle_clear_exception() {
    CURRENT_EXCEPTION.with(|c| c.set(null_mut()));
}

/// Propagate `exception`. Until LLVM landing pads are wired up,
/// this is terminal — parks the pointer in the thread-local slot,
/// prints an unhandled-exception diagnostic, and exit(1).
///
/// # Safety
/// `exception` becomes the `CURRENT_EXCEPTION`. Callers must keep
/// the target object live for at least that duration (today the
/// slot is only ever observed from this same call before exit).
#[no_mangle]
pub unsafe extern "C" fn __axle_throw(exception: *mut u8) -> ! {
    CURRENT_EXCEPTION.with(|c| c.set(exception));
    eprintln!(
        "Axle runtime: unhandled exception at {:p}",
        exception
    );
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_exception_starts_null() {
        unsafe {
            axle_clear_exception();
            assert!(axle_current_exception().is_null());
        }
    }

    #[test]
    fn clear_after_set_is_null() {
        unsafe {
            CURRENT_EXCEPTION.with(|c| c.set(0x1234 as *mut u8));
            assert!(!axle_current_exception().is_null());
            axle_clear_exception();
            assert!(axle_current_exception().is_null());
        }
    }
}
