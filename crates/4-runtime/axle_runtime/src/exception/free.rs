//! The single owner of a thrown exception object's heap allocation.
//!
//! Entry: a thrown `new X()` object is `libc::malloc`'d by codegen and handed
//! to [`super::slot::__axle_throw`] (or, for a stdlib native throw, the
//! per-thread [`super::native_throw`] placeholder is stashed instead). The
//! throw itself frees nothing. Exit: whoever *consumes* the exception without
//! passing it on owns the free — a `catch (e)` binding on every handler exit
//! that abandons the object (normal completion, `return`, `break`, `continue`,
//! and a `throw` / raising call that leaves the handler; codegen emits
//! [`axle_exception_free`]), and the runtime discard paths (`Future::all` non-first child, a cancelled
//! resolved-with-exception future) call [`free_exception`] directly.
//!
//! Single-owner invariant: the free edges (catch normal completion, catch
//! abrupt exit, discard) are mutually exclusive with the pass-it-on edges
//! (rethrow, frame-by-frame propagation, the outer-catch handoff), which
//! re-stash the pointer instead of freeing it. The object is therefore freed
//! exactly once.
//!
//! The object owns its `message` buffer, and the free releases it first. That
//! holds because sema acquires every store into the field
//! (`hir_passes::string_acquire`): the buffer is a literal (immortal, the
//! release skips it), a fresh producer's, or a copy — never a caller's.

use core::ffi::c_void;
use core::ptr;

use super::payload::{placeholder_addr, ExceptionPayload};
use crate::marshal;

/// Whether `ptr` is a heap exception object, as opposed to null or this
/// thread's native-throw placeholder: the two [`free_exception`] leaves alone.
pub(crate) fn is_heap_exception(ptr: *mut u8) -> bool {
    !ptr.is_null() && !ptr::eq(ptr as *const u8, placeholder_addr())
}

/// Free a consumed exception object's heap allocation, and the `message` buffer
/// it owns.
///
/// `libc::free` reclaims the whole allocation from the pointer alone, so a
/// subclass instance whose layout is larger than the base type its `catch`
/// bound it as is fully reclaimed. Two pointers are *not*
/// heap allocations and are skipped:
///
/// - `null` — a non-class throw, or an already-taken slot.
/// - this thread's native-throw **placeholder** — a per-thread `static` cell
///   ([`super::payload`]), never a heap object. Its owned message copy
///   belongs to the [`super::payload::MsgBuf`], which recycles it across
///   throws and the thread-body teardown releases; it is not reclaimed here.
///
/// # Safety
/// `ptr` must be the exact pointer a throw site produced, consumed exactly
/// once. The caller must be the sole final owner: the rethrow / propagation
/// edges pass ownership on (re-stash) rather than calling this, so no other
/// path also frees `ptr`. Its `message` is null or an owned string buffer, a
/// literal included.
pub(crate) unsafe fn free_exception(ptr: *mut u8) {
    // SAFETY: the caller's contract; `object` is the libc block it vouches for.
    unsafe { free_exception_through(ptr, |object| libc::free(object)) };
}

/// [`free_exception`], handing the object's block to `release` instead of
/// `libc::free`: what a measured build counts it through.
///
/// # Safety
/// As [`free_exception`]; `release` returns the block to libc exactly once.
pub(crate) unsafe fn free_exception_through(ptr: *mut u8, release: impl FnOnce(*mut c_void)) {
    if !is_heap_exception(ptr) {
        return;
    }
    // SAFETY: a heap exception object carries its `message` pointer at offset 0
    // (`ExceptionPayload`'s layout), zeroed when no constructor wrote it.
    let message = unsafe { (*(ptr as *const ExceptionPayload)).message };
    // SAFETY: the object is the sole owner of `message` under the contract
    // above; the release is null- and literal-safe.
    unsafe { marshal::axle_string_free(message) };
    // SAFETY: `ptr` is a `libc::malloc`'d class instance (codegen's
    // `emit_struct_malloc`) with no length header, freed exactly once under
    // the single-owner contract documented above.
    release(ptr as *mut c_void);
}

/// C-ABI: free the exception object a `catch (e)` binding consumed. Codegen
/// emits one call on every handler exit that abandons the object — the
/// normal-completion edge, each `return` / `break` / `continue` out of the
/// handler body, and a `throw` / raising call that leaves it. A rethrow
/// (`throw e`) is the one edge that does not free: it re-stashes the pointer,
/// handing the object to its next owner. Null- and placeholder-safe (see
/// [`free_exception`]).
///
/// # Safety
/// See [`free_exception`].
#[no_mangle]
pub unsafe extern "C" fn axle_exception_free(ptr: *mut u8) {
    // SAFETY: forwards the C-ABI pointer to the guarded free under the same
    // single-owner contract.
    unsafe { free_exception(ptr) };
}

#[cfg(test)]
mod tests {
    use std::os::raw::c_char;
    use std::thread;

    use axle_common::limits;

    use super::*;
    use crate::exception;
    use crate::exception::slot;
    use crate::string_cache;

    /// A zeroed heap exception object, as a constructor that wrote no `message`
    /// leaves one.
    unsafe fn zeroed_exception() -> *mut ExceptionPayload {
        // SAFETY: a plain allocation, released by `free_exception` in the test.
        unsafe { libc::calloc(1, size_of::<ExceptionPayload>()) as *mut ExceptionPayload }
    }

    /// A heap exception object (a real `libc::calloc` allocation, distinct
    /// from the placeholder) is freed. Run under a leak detector this is the
    /// witness that a caught object does not leak; here we assert the
    /// non-placeholder pointer path is taken (no crash / no early return).
    #[test]
    fn free_releases_a_heap_exception_object() {
        unsafe {
            // A genuine allocation so the free is a real libc free, not UB.
            let obj = zeroed_exception();
            assert!(!obj.is_null());
            free_exception(obj as *mut u8);
            // Reaching here without a double-free/UB is the assertion; a
            // second free of the same pointer would abort under a hardened
            // allocator, so we do NOT free it again.
        }
    }

    /// The buffer the exception owns as its `message` goes back to the string
    /// pool with it. The pool of a fresh thread is empty, so the one block it
    /// then retains is that buffer — a free that left it behind would read 0.
    #[test]
    fn free_releases_the_message_buffer_the_object_owns() {
        thread::spawn(|| unsafe {
            assert_eq!(string_cache::retained_blocks(), 0);
            let obj = zeroed_exception();
            (*obj).message = marshal::alloc_string_raw(b"owned by the exception");
            free_exception(obj as *mut u8);
            assert_eq!(string_cache::retained_blocks(), 1);
        })
        .join()
        .unwrap();
    }

    /// A literal message is immortal: the object's free must neither follow it
    /// into the pool nor free it.
    #[test]
    fn free_leaves_a_literal_message_alone() {
        thread::spawn(|| unsafe {
            // `[ len | static tag ][ "lit" NUL ]`, the layout a literal has.
            let literal: [u64; 2] = [
                3 | limits::STRING_STATIC_LEN_TAG,
                u64::from_le_bytes(*b"lit\0\0\0\0\0"),
            ];
            let obj = zeroed_exception();
            (*obj).message = (literal.as_ptr() as *const u8).add(8) as *const c_char;
            free_exception(obj as *mut u8);
            assert_eq!(string_cache::retained_blocks(), 0);
        })
        .join()
        .unwrap();
    }

    /// A null pointer (non-class throw / empty slot) is a no-op.
    #[test]
    fn free_of_null_is_a_noop() {
        unsafe { free_exception(ptr::null_mut()) };
    }

    /// The per-thread native placeholder is a `static` cell, never heap —
    /// freeing it would corrupt the runtime. `free_exception` must skip it.
    #[test]
    fn free_skips_the_native_placeholder() {
        unsafe {
            slot::reset();
            exception::axle_register_exception_class(c"FreeSkipProbe".as_ptr(), 4242);
            exception::axle_native_throw(c"FreeSkipProbe".as_ptr(), c"boom".as_ptr());
            let placeholder = slot::current_exception_ptr();
            assert!(ptr::eq(placeholder as *const u8, placeholder_addr()));
            // Must NOT free the static placeholder cell.
            free_exception(placeholder);
            // The placeholder is still readable (not freed): its class id
            // survives the guarded no-op.
            assert_eq!(slot::current_class_id(), 4242);
            slot::axle_take_exception();
        }
    }
}
