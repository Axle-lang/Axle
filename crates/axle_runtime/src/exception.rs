//! Exception runtime — thread-local exception slot + propagation primitives.
//!
//! `setjmp`/`longjmp`-based `try_enter`/`try_leave` were tried
//! previously but are incompatible with LLVM-generated code on
//! Windows MSVC (setjmp needs SEH unwind metadata LLVM doesn't
//! emit automatically) and with Rust stack frames on any platform
//! (setjmp must be in the caller's frame — wrapping it is UB once
//! the wrapper returns). LLVM's native invoke/landingpad/resume is
//! also blocked: inkwell 0.6 (and every subsequent release) does
//! not expose the MSVC SEH funclet primitives that LLVM IR needs
//! to emit `catchpad`/`catchswitch`/`cleanuppad`, and Itanium-style
//! EH on a MSVC linker has no personality-function support.
//!
//! The current model is **post-call polling**:
//!
//! - `__axle_throw(ptr, class_id)` stashes both into thread-local
//!   slots and **returns normally**. No `process::exit`, no
//!   eprintln.
//! - `axle_has_exception()` is a cheap "is there a pending throw?"
//!   read, called by codegen after every function call inside a
//!   function that may need to propagate.
//! - `axle_take_exception()` / `axle_take_exception_class_id()`
//!   return the current values and clear the slots — used by catch
//!   dispatchers when they decide to handle the exception.
//! - `axle_unhandled_exception()` is the terminal abort path,
//!   called by the codegen epilogue of `main` (or any other
//!   top-level function) when the slot is still set. This replaces
//!   the old `eprintln!` + `process::exit(1)` that lived inside
//!   `__axle_throw`.

use std::cell::Cell;
use std::ptr::null_mut;

thread_local! {
    /// The exception object most recently passed to `__axle_throw`.
    /// Cleared by `axle_take_exception` once a handler binds it,
    /// or by `axle_clear_exception` from user code.
    static CURRENT_EXCEPTION: Cell<*mut u8> = const { Cell::new(null_mut()) };

    /// The compile-time class id of the value most recently passed
    /// to `__axle_throw`. Mirrors `static_class_id` in the codegen
    /// throw lowering. `u32::MAX` means "no class id" (for non-class
    /// throws — today only used as a sentinel).
    static CURRENT_EXCEPTION_CLASS_ID: Cell<u32> = const { Cell::new(u32::MAX) };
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
    CURRENT_EXCEPTION_CLASS_ID.with(|c| c.set(u32::MAX));
}

/// Cheap "is there a pending throw?" check. Called by codegen
/// after every function call inside a function that may need to
/// propagate. Returning `false` is the fast path (no exception);
/// `true` triggers either a try-scope dispatch or a propagation
/// epilogue depending on the caller's context.
///
/// # Safety
/// Reads a thread-local — always safe.
#[no_mangle]
pub unsafe extern "C" fn axle_has_exception() -> bool {
    CURRENT_EXCEPTION.with(|c| !c.get().is_null())
}

/// Retrieve the current exception pointer **and clear the slot**.
/// Used by catch dispatchers when they bind the exception variable
/// and commit to handling it. After this call,
/// `axle_has_exception()` returns false until the next throw.
///
/// # Safety
/// Caller takes ownership of the pointer; the runtime no longer
/// keeps it alive. `null` is returned when no exception is active.
#[no_mangle]
pub unsafe extern "C" fn axle_take_exception() -> *mut u8 {
    let ptr = CURRENT_EXCEPTION.with(|c| {
        let v = c.get();
        c.set(null_mut());
        v
    });
    CURRENT_EXCEPTION_CLASS_ID.with(|c| c.set(u32::MAX));
    ptr
}

/// Retrieve the current exception's class id **without clearing**.
/// Catch dispatchers read this before deciding whether to handle:
/// the dispatch chain compares it against each catch's static
/// class id, then calls `axle_take_exception` on a match.
///
/// # Safety
/// Reads a thread-local — always safe. Returns `u32::MAX` when no
/// exception is active.
#[no_mangle]
pub unsafe extern "C" fn axle_current_exception_class_id() -> u32 {
    CURRENT_EXCEPTION_CLASS_ID.with(|c| c.get())
}

/// Propagate `exception`. Stashes the pointer + its compile-time
/// class id into the thread-local slots and **returns normally**.
/// The codegen-emitted post-call check (`axle_has_exception`) is
/// what surfaces the throw to a catch handler; this function never
/// terminates the program on its own.
///
/// # Safety
/// `exception` becomes the current exception pointer. Callers must
/// keep the target object live for as long as a handler can reach
/// it (in practice, until the first `axle_take_exception` after
/// the throw).
#[no_mangle]
pub unsafe extern "C" fn __axle_throw(exception: *mut u8, class_id: u32) {
    CURRENT_EXCEPTION.with(|c| c.set(exception));
    CURRENT_EXCEPTION_CLASS_ID.with(|c| c.set(class_id));
}

/// Terminal abort path. Called by the codegen epilogue when an
/// exception reaches a function with no enclosing try-scope and no
/// outer caller (i.e. `main` returns with the slot still set).
/// This replaces the old `eprintln!` + `process::exit(1)` that
/// `__axle_throw` used to do unconditionally.
///
/// # Safety
/// Reads the current exception pointer for the diagnostic. The
/// pointer is not dereferenced.
#[no_mangle]
pub unsafe extern "C" fn axle_unhandled_exception() -> ! {
    let ptr = CURRENT_EXCEPTION.with(|c| c.get());
    let class_id = CURRENT_EXCEPTION_CLASS_ID.with(|c| c.get());
    eprintln!(
        "Axle runtime: unhandled exception at {:p} (class_id={})",
        ptr, class_id
    );
    std::process::exit(1)
}

/// Codegen-side panic path: print a NUL-terminated message to
/// stderr and abort with exit 1. Used by guards that can't
/// possibly arise from user-throwable code (array-size <= 0,
/// `INT_MIN / -1`, division by zero on a runtime divisor, …) so
/// the user sees the actual reason instead of the generic
/// "unhandled exception at 0x0" the throw runtime would print.
///
/// # Safety
/// `msg` must point to a NUL-terminated UTF-8 byte sequence
/// living long enough for the print to read it. Codegen passes
/// pointers into module-global string constants, so the lifetime
/// is the program's.
#[no_mangle]
pub unsafe extern "C" fn axle_panic_msg(msg: *const u8) -> ! {
    let text = if msg.is_null() {
        "axle: panic"
    } else {
        let mut len = 0usize;
        while *msg.add(len) != 0 {
            len += 1;
        }
        let bytes = std::slice::from_raw_parts(msg, len);
        std::str::from_utf8(bytes).unwrap_or("axle: panic (non-utf8 message)")
    };
    eprintln!("axle: {}", text);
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
            assert!(!axle_has_exception());
        }
    }

    #[test]
    fn clear_after_set_is_null() {
        unsafe {
            CURRENT_EXCEPTION.with(|c| c.set(0x1234 as *mut u8));
            assert!(!axle_current_exception().is_null());
            assert!(axle_has_exception());
            axle_clear_exception();
            assert!(axle_current_exception().is_null());
            assert!(!axle_has_exception());
        }
    }

    /// `__axle_throw` is now non-terminal: it stashes the pointer
    /// and class id, and returns normally so the caller can do its
    /// own propagation via `axle_has_exception` polling.
    #[test]
    fn throw_stashes_pointer_and_class_id() {
        unsafe {
            axle_clear_exception();
            __axle_throw(0xdead_beef as *mut u8, 42);
            assert_eq!(axle_current_exception() as usize, 0xdead_beef);
            assert_eq!(axle_current_exception_class_id(), 42);
            assert!(axle_has_exception());
        }
    }

    /// `axle_take_exception` returns the value AND clears both
    /// slots — that's the contract for catch dispatchers binding
    /// the exception variable.
    #[test]
    fn take_exception_returns_and_clears() {
        unsafe {
            axle_clear_exception();
            __axle_throw(0xcafe as *mut u8, 7);
            let taken = axle_take_exception();
            assert_eq!(taken as usize, 0xcafe);
            assert!(!axle_has_exception());
            assert_eq!(axle_current_exception_class_id(), u32::MAX);
        }
    }
}
