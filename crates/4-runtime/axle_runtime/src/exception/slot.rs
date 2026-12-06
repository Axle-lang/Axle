//! Thread-local exception slot + the throw / poll / take primitives.
//!
//! Entry: codegen emits `__axle_throw(ptr, class_id)` to stash a pending
//! exception, then `axle_has_exception` after each call inside a
//! may-throw function. Exit: a catch dispatcher reads
//! `axle_current_exception_class_id` (no clear) to choose an arm, then
//! `axle_take_exception` (clear) when it commits to handling. The slot
//! holds at most one in-flight exception per thread between throw and
//! catch.

use core::cell::Cell;
use core::ptr::null_mut;

use axle_common::abi::NO_CLASS_ID;

thread_local! {
    /// The in-flight exception for this thread as a single
    /// `(payload_ptr, class_id)` pair, so a throw / take mutates one
    /// thread-local instead of two. The pointer is the object most
    /// recently passed to `__axle_throw`; the id is its compile-time class
    /// id (mirrors `static_class_id` in the codegen throw lowering,
    /// `NO_CLASS_ID` for non-class throws). The empty slot is
    /// `(null, NO_CLASS_ID)`; a non-null pointer means "pending throw".
    /// Cleared by `axle_take_exception` once a handler binds it.
    static CURRENT_EXCEPTION: Cell<(*mut u8, u32)> =
        const { Cell::new((null_mut(), NO_CLASS_ID)) };
}

/// Cheap "is there a pending throw?" check. Called by codegen after
/// every function call inside a function that may need to propagate.
/// `false` is the fast path; `true` triggers either a try-scope
/// dispatch or a propagation epilogue depending on the caller's context.
///
/// # Safety
/// Reads a thread-local — always safe.
#[no_mangle]
pub unsafe extern "C" fn axle_has_exception() -> bool {
    CURRENT_EXCEPTION.with(|c| !c.get().0.is_null())
}

/// Retrieve the current exception pointer **and clear the slot**. Used
/// by catch dispatchers when they bind the exception variable and commit
/// to handling it. After this call `axle_has_exception()` returns false
/// until the next throw.
///
/// # Safety
/// Caller takes ownership of the pointer; the runtime no longer keeps it
/// alive. `null` is returned when no exception is active.
#[no_mangle]
pub unsafe extern "C" fn axle_take_exception() -> *mut u8 {
    CURRENT_EXCEPTION.with(|c| {
        let (ptr, _) = c.get();
        c.set((null_mut(), NO_CLASS_ID));
        ptr
    })
}

/// Retrieve the current exception's class id **without clearing**. The
/// dispatch chain compares it against each catch's static class id, then
/// calls `axle_take_exception` on a match.
///
/// # Safety
/// Reads a thread-local — always safe. Returns `NO_CLASS_ID` when no
/// exception is active.
#[no_mangle]
pub unsafe extern "C" fn axle_current_exception_class_id() -> u32 {
    CURRENT_EXCEPTION.with(|c| c.get().1)
}

/// A pending exception's `(class_id, pointer)`, read and cleared as one
/// unit by [`take_exception_full`].
pub(crate) struct ExceptionSlot {
    pub class_id: u32,
    pub ptr: *mut u8,
}

/// Read the pending exception's class id and pointer and clear the slot,
/// in a single thread-local access — the merged form of
/// [`axle_current_exception_class_id`] followed by [`axle_take_exception`],
/// for a same-crate caller (the coroutine scheduler's settle path,
/// `axle_thread_spawn`'s capture) that always wants both halves and
/// commits to taking the exception in the same step, so a single
/// `CURRENT_EXCEPTION.with` round-trip replaces two. Merely reading and
/// clearing the `Cell` is safe on its own — as with
/// [`current_exception_ptr`], the caller takes ownership of the returned
/// pointer and must not treat it as still tracked by the runtime.
/// Returns `{ class_id: NO_CLASS_ID, ptr: null }` when no exception is
/// pending.
pub(crate) fn take_exception_full() -> ExceptionSlot {
    let (ptr, class_id) = CURRENT_EXCEPTION.with(|c| {
        let v = c.get();
        c.set((null_mut(), NO_CLASS_ID));
        v
    });
    ExceptionSlot { class_id, ptr }
}

/// The slot's empty value — what a context that has nothing in flight parks.
pub(crate) const EMPTY_SLOT: (*mut u8, u32) = (null_mut(), NO_CLASS_ID);

/// Exchange this thread's in-flight exception with `saved` — one half of the
/// swap a context switch performs, so a throw pending in one context is never
/// what a sibling's post-call poll finds.
pub(crate) fn swap_pending(saved: &mut (*mut u8, u32)) {
    CURRENT_EXCEPTION.with(|c| *saved = c.replace(*saved));
}

/// Propagate `exception`. Stashes the pointer + its compile-time class id
/// into the thread-local slots and **returns normally** — the
/// codegen-emitted post-call `axle_has_exception` check is what surfaces
/// the throw to a handler; this function never terminates the program.
///
/// # Safety
/// `exception` becomes the current exception pointer. Callers must keep
/// the target object live until the first `axle_take_exception` after the
/// throw.
#[no_mangle]
pub unsafe extern "C" fn __axle_throw(exception: *mut u8, class_id: u32) {
    CURRENT_EXCEPTION.with(|c| c.set((exception, class_id)));
}

/// Read the pending exception pointer without clearing — for the
/// unhandled-exception diagnostic ([`super::panic`]) and tests.
pub(crate) fn current_exception_ptr() -> *mut u8 {
    CURRENT_EXCEPTION.with(|c| c.get().0)
}

/// Read the pending class id without clearing — for the
/// unhandled-exception diagnostic and tests.
pub(crate) fn current_class_id() -> u32 {
    CURRENT_EXCEPTION.with(|c| c.get().1)
}

/// Clear the slot. Test-only reset between cases; production clears
/// only through `axle_take_exception` when a handler binds the value.
#[cfg(test)]
pub(crate) fn reset() {
    CURRENT_EXCEPTION.with(|c| c.set((null_mut(), NO_CLASS_ID)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_starts_empty() {
        unsafe {
            reset();
            assert!(!axle_has_exception());
            assert_eq!(axle_current_exception_class_id(), NO_CLASS_ID);
        }
    }

    /// `__axle_throw` is non-terminal: it stashes the pointer and class
    /// id and returns normally so the caller propagates via polling.
    #[test]
    fn throw_stashes_pointer_and_class_id() {
        unsafe {
            reset();
            __axle_throw(0xdead_beef as *mut u8, 42);
            assert_eq!(current_exception_ptr() as usize, 0xdead_beef);
            assert_eq!(axle_current_exception_class_id(), 42);
            assert!(axle_has_exception());
            axle_take_exception();
        }
    }

    /// `axle_take_exception` returns the value AND clears both slots —
    /// the contract for catch dispatchers binding the exception variable.
    #[test]
    fn take_exception_returns_and_clears() {
        unsafe {
            reset();
            __axle_throw(0xcafe as *mut u8, 7);
            let taken = axle_take_exception();
            assert_eq!(taken as usize, 0xcafe);
            assert!(!axle_has_exception());
            assert_eq!(axle_current_exception_class_id(), NO_CLASS_ID);
        }
    }

    /// The merged `(ptr, class_id)` slot round-trips as one unit: a second
    /// throw overwrites both halves together, and `take` clears both — the
    /// pointer and class id can never desynchronise across the pair.
    #[test]
    fn merged_slot_round_trips_both_halves_together() {
        unsafe {
            reset();
            __axle_throw(0x1111 as *mut u8, 3);
            assert!(axle_has_exception());
            assert_eq!(current_exception_ptr() as usize, 0x1111);
            assert_eq!(axle_current_exception_class_id(), 3);
            // A second throw replaces both halves atomically w.r.t. the slot.
            __axle_throw(0x2222 as *mut u8, NO_CLASS_ID);
            assert_eq!(current_exception_ptr() as usize, 0x2222);
            assert_eq!(axle_current_exception_class_id(), NO_CLASS_ID);
            assert!(axle_has_exception());
            let taken = axle_take_exception();
            assert_eq!(taken as usize, 0x2222);
            assert!(!axle_has_exception());
            assert_eq!(current_exception_ptr(), null_mut());
        }
    }

    /// `take_exception_full` reads both halves and clears the slot in one
    /// call — equivalent to `axle_current_exception_class_id` followed by
    /// `axle_take_exception`, but a single thread-local round-trip.
    #[test]
    fn take_exception_full_reads_both_halves_and_clears() {
        unsafe {
            reset();
            __axle_throw(0xbeef as *mut u8, 99);
            let full = take_exception_full();
            assert_eq!(full.ptr as usize, 0xbeef);
            assert_eq!(full.class_id, 99);
            assert!(!axle_has_exception());
            assert_eq!(axle_current_exception_class_id(), NO_CLASS_ID);
        }
    }

    /// An empty slot yields the documented sentinel pair rather than a
    /// stale or partially-read value.
    #[test]
    fn take_exception_full_on_empty_slot_returns_sentinel() {
        reset();
        let full = take_exception_full();
        assert_eq!(full.ptr, null_mut());
        assert_eq!(full.class_id, NO_CLASS_ID);
    }
}
