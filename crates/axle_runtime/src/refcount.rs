//! Reference-counted heap allocations for `shared<T>` values.
//!
//! # Memory layout
//!
//! Every shared object is allocated with a 16-byte header **preceding** its
//! user data:
//!
//! ```text
//! bytes  0.. 8  — strong count (AtomicU64)
//! bytes  8..16  — user-payload size (u64) — written by axle_shared_alloc,
//!                  read by axle_shared_free to recompute the dealloc Layout
//! bytes 16..    — user data
//! ```
//!
//! `axle_shared_alloc(size)` returns a pointer to the **user data**, not the
//! header.  The header pointer is computed by subtracting `HEADER_SIZE`.
//!
//! The size slot lets `axle_shared_free` rebuild the dealloc layout without
//! a caller-supplied argument — a mismatch between alloc and free sizes
//! is physically impossible.
//!
//! # Safety
//!
//! All unsafe blocks operate on memory that was returned by
//! `std::alloc::alloc` and whose layout is computed deterministically from
//! `size`.  The `user_ptr - HEADER_SIZE` arithmetic is sound as long as the
//! pointer originated from `axle_shared_alloc`.

use std::alloc::{alloc, dealloc, Layout};
use std::sync::atomic::{fence, AtomicU64, Ordering};

/// Byte size of the refcount header that precedes every shared object.
const HEADER_SIZE: usize = 16;
/// Alignment for shared allocations (covers AtomicU64 + any user struct).
const ALIGN: usize = 16;

#[repr(C, align(16))]
struct Header {
    strong: AtomicU64,
    /// User-payload size in bytes, stashed by `axle_shared_alloc` so
    /// `axle_shared_free` can recompute the matching dealloc layout
    /// without trusting a caller-supplied size.
    size: u64,
}

/// Compute the backing-allocation layout for a `user_size`-byte payload,
/// returning `None` when `HEADER_SIZE + user_size` overflows `usize`. A
/// silent wrap would build a tiny `Layout` and corrupt the heap on the
/// matching `dealloc`.
fn layout_for(user_size: usize) -> Option<Layout> {
    let total = HEADER_SIZE.checked_add(user_size)?;
    Layout::from_size_align(total, ALIGN).ok()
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
    let Some(layout) = layout_for(size) else {
        // `HEADER_SIZE + size` wrapped — caller asked for ~usize::MAX bytes.
        // Treat as OOM so the call site sees null instead of garbage.
        return std::ptr::null_mut();
    };
    // SAFETY: layout is non-zero and well-aligned.
    let mem = unsafe { alloc(layout) };
    if mem.is_null() {
        // Surface OOM as a catchable Axle exception (matching the
        // graceful path in `marshal::AxleString::from_rust` and the
        // arena allocator) rather than aborting the process.
        crate::marshal::raise(
            axle_hir::stdlib_metadata::exception_class_name::ILLEGAL_STATE,
            "shared_alloc: out of memory",
        );
        return std::ptr::null_mut();
    }
    // SAFETY: `mem` points to `HEADER_SIZE + size` bytes just allocated.
    unsafe {
        let header = mem as *mut Header;
        (*header).strong.store(1, Ordering::Release);
        // Stash the user-payload size so `axle_shared_free` can rebuild
        // the matching `Layout` without a caller-supplied argument.
        (*header).size = size as u64;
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
    // Dev-only: catch a smuggled pointer that doesn't satisfy the
    // 16-byte alignment shared_alloc guarantees. Misaligned atomics
    // aren't UB in Rust but their semantics are platform-dependent.
    debug_assert!(
        (user_ptr as usize).is_multiple_of(ALIGN),
        "axle_refcount_increment: user_ptr {:p} not {}-byte aligned",
        user_ptr,
        ALIGN,
    );
    // SAFETY: `user_ptr` originates from `axle_shared_alloc`; subtracting
    // HEADER_SIZE yields the header that was initialised there.
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        let prev = (*header).strong.fetch_add(1, Ordering::AcqRel);
        // Saturate-then-abort, matching `std::sync::Arc::clone`'s policy:
        // a wrap to zero would cause the next decrement to free still-live
        // data. Reaching `u64::MAX` references is unreachable in practice
        // — if we ever see it, the program state is already pathological.
        if prev == u64::MAX {
            std::process::abort();
        }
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
    debug_assert!(
        (user_ptr as usize).is_multiple_of(ALIGN),
        "axle_refcount_decrement: user_ptr {:p} not {}-byte aligned",
        user_ptr,
        ALIGN,
    );
    // SAFETY: same invariant as `axle_refcount_increment`.
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        // `Release` on the decrement publishes any writes prior to drop;
        // the matching `Acquire` fence on the last decrement synchronises
        // with every prior `Release` decrement from sibling threads, so
        // the destructor sees the latest payload bytes. This is the same
        // pattern std uses in `Arc::drop` (Release fetch_sub + Acquire
        // fence on the last drop).
        let prev = (*header).strong.fetch_sub(1, Ordering::Release);
        debug_assert!(
            prev != 0,
            "axle_refcount_decrement: count was already 0 — double-decrement \
             on {:p}",
            user_ptr,
        );
        if prev == 1 {
            fence(Ordering::Acquire);
            1
        } else {
            0
        }
    }
}

/// Free the backing memory of a shared object.
///
/// Must only be called **after** the destructor has already run. The
/// original allocation size is recovered from the header — callers
/// don't have to track it. No-op if `user_ptr` is null.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
#[no_mangle]
pub extern "C" fn axle_shared_free(user_ptr: *mut u8) {
    if user_ptr.is_null() {
        return;
    }
    // Dev-only: catch a free called with the wrong base pointer
    // (anything not 16-byte aligned can't have come from
    // `axle_shared_alloc`).
    debug_assert!(
        (user_ptr as usize).is_multiple_of(ALIGN),
        "axle_shared_free: user_ptr {:p} not {}-byte aligned",
        user_ptr,
        ALIGN,
    );
    // SAFETY: `user_ptr` originated from `axle_shared_alloc`, so the
    // preceding `HEADER_SIZE` bytes host a valid `Header` whose
    // `size` matches the alloc-time `layout_for`.
    unsafe {
        let header = user_ptr.sub(HEADER_SIZE) as *const Header;
        let size = (*header).size as usize;
        let Some(layout) = layout_for(size) else {
            return;
        };
        let mem = user_ptr.sub(HEADER_SIZE);
        dealloc(mem, layout);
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
        axle_shared_free(p);
    }

    #[test]
    fn increment_and_decrement() {
        let p = axle_shared_alloc(32);
        axle_refcount_increment(p);
        // count is now 2 — decrement should not signal drop
        assert_eq!(axle_refcount_decrement(p), 0);
        // count is now 1 — decrement should signal drop
        assert_eq!(axle_refcount_decrement(p), 1);
        axle_shared_free(p);
    }

    #[test]
    fn null_ptr_is_safe() {
        axle_refcount_increment(std::ptr::null_mut());
        assert_eq!(axle_refcount_decrement(std::ptr::null_mut()), 0);
        axle_shared_free(std::ptr::null_mut());
    }

    #[test]
    fn zero_size_returns_null() {
        assert!(axle_shared_alloc(0).is_null());
    }
}
