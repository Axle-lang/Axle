//! Reference-counted heap allocations for `shared<T>` values.
//!
//! # Memory layout
//!
//! Every shared object is allocated with a 16-byte header **preceding** its
//! user data:
//!
//! ```text
//! bytes  0.. 8  — strong count (AtomicU64)
//! bytes  8..16  — weak   count (AtomicU64, reserved for future use)
//! bytes 16..    — user data
//! ```
//!
//! `axle_shared_alloc(size)` returns a pointer to the **user data**, not the
//! header.  The header pointer is computed by subtracting `HEADER_SIZE`.
//!
//! # Safety
//!
//! All unsafe blocks operate on memory that was returned by
//! `std::alloc::alloc` and whose layout is computed deterministically from
//! `size`.  The `user_ptr - HEADER_SIZE` arithmetic is sound as long as the
//! pointer originated from `axle_shared_alloc`.

use std::alloc::{alloc, dealloc, Layout};
use std::sync::atomic::{AtomicU64, Ordering};

/// Byte size of the refcount header that precedes every shared object.
const HEADER_SIZE: usize = 16;
/// Alignment for shared allocations (covers AtomicU64 + any user struct).
const ALIGN: usize = 16;

#[repr(C)]
struct Header {
    strong: AtomicU64,
    _weak: AtomicU64,
}

fn layout_for(user_size: usize) -> Layout {
    Layout::from_size_align(HEADER_SIZE + user_size, ALIGN).expect("shared alloc layout is valid")
}

/// Allocate `size` bytes for a shared object.
///
/// The returned pointer points to the **user data** area (header is hidden
/// before it).  The strong count is initialised to 1.
///
/// Returns null if `size == 0`.
#[no_mangle]
pub extern "C" fn axle_shared_alloc(size: usize) -> *mut u8 {
    if size == 0 {
        return std::ptr::null_mut();
    }
    let layout = layout_for(size);
    // SAFETY: layout is non-zero and well-aligned.
    let mem = unsafe { alloc(layout) };
    assert!(!mem.is_null(), "shared_alloc: out of memory");
    // SAFETY: `mem` points to `HEADER_SIZE + size` bytes just allocated.
    unsafe {
        let header = mem as *mut Header;
        (*header).strong.store(1, Ordering::Release);
        (*header)._weak.store(0, Ordering::Release);
        mem.add(HEADER_SIZE)
    }
}

/// Increment the strong reference count for a shared object.
///
/// No-op if `user_ptr` is null.
// SAFETY rationale: this is an `extern "C"` ABI boundary — Rust cannot
// express `unsafe` to C callers. Null is checked before any dereference;
// the pointer invariant (originates from `axle_shared_alloc`) is upheld
// by the Axle compiler which only emits calls from valid allocation sites.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_refcount_increment(user_ptr: *mut u8) {
    if user_ptr.is_null() {
        return;
    }
    // SAFETY: `user_ptr` originates from `axle_shared_alloc`; subtracting
    // HEADER_SIZE yields the header that was initialised there.
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        (*header).strong.fetch_add(1, Ordering::AcqRel);
    }
}

/// Decrement the strong reference count for a shared object.
///
/// Returns `1` when the count reached zero (caller must invoke the destructor
/// and then call `axle_shared_free`), `0` otherwise.
/// No-op (returns `0`) if `user_ptr` is null.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_refcount_decrement(user_ptr: *mut u8) -> i32 {
    if user_ptr.is_null() {
        return 0;
    }
    // SAFETY: same invariant as `axle_refcount_increment`.
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        let prev = (*header).strong.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            1
        } else {
            0
        }
    }
}

/// Free the backing memory of a shared object.
///
/// Must only be called **after** the destructor has already run.
/// The `size` parameter must match the value passed to `axle_shared_alloc`.
/// No-op if `user_ptr` is null.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_shared_free(user_ptr: *mut u8, size: usize) {
    if user_ptr.is_null() {
        return;
    }
    // SAFETY: `user_ptr` originated from `axle_shared_alloc(size)`.
    unsafe {
        let mem = user_ptr.sub(HEADER_SIZE);
        dealloc(mem, layout_for(size));
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_initialises_count_to_one() {
        let p = axle_shared_alloc(64);
        assert!(!p.is_null());
        // SAFETY: p is the user data pointer from axle_shared_alloc.
        let count = unsafe {
            let header = p.sub(HEADER_SIZE) as *const Header;
            (*header).strong.load(Ordering::Acquire)
        };
        assert_eq!(count, 1);
        axle_shared_free(p, 64);
    }

    #[test]
    fn increment_and_decrement() {
        let p = axle_shared_alloc(32);
        axle_refcount_increment(p);
        // count is now 2 — decrement should not signal drop
        assert_eq!(axle_refcount_decrement(p), 0);
        // count is now 1 — decrement should signal drop
        assert_eq!(axle_refcount_decrement(p), 1);
        axle_shared_free(p, 32);
    }

    #[test]
    fn null_ptr_is_safe() {
        axle_refcount_increment(std::ptr::null_mut());
        assert_eq!(axle_refcount_decrement(std::ptr::null_mut()), 0);
        axle_shared_free(std::ptr::null_mut(), 0);
    }

    #[test]
    fn zero_size_returns_null() {
        assert!(axle_shared_alloc(0).is_null());
    }
}
