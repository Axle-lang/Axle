//! The block that crosses the C-ABI boundary — a spawn's argument struct and
//! a coroutine's frame.
//!
//! Entry: codegen calls [`axle_spawn_args_alloc`] at a spawn or an `async fn`
//! entry and writes through the block immediately, so this module never hands
//! back a null on a positive size — it aborts instead. Exit: the block returns
//! through [`axle_spawn_args_free`], or through [`teardown_coro_frame`] for a
//! frame that owns strings, which releases them first. Both delegate to
//! [`crate::frame_pool`], so a tight spawn/join loop recycles rather than
//! calling the allocator.
//!
//! Separate from `thread`: the thread world decides *who runs*, this module
//! only owns the memory the two sides pass through, and a coroutine frame
//! never involves a thread at all.

use std::os::raw;
use std::ptr;

use crate::{diag, frame_pool, marshal};

/// 8-byte-aligned raw heap allocation used by the codegen to ferry
/// an args struct from a spawn site into its worker thread. Mirror
/// of `std::alloc::alloc` with a C-stable signature.
///
/// # Safety
///
/// `size` must be `> 0`. Returned pointer must be freed exactly once
/// via [`axle_spawn_args_free`] with the same `size`.
#[no_mangle]
pub unsafe extern "C" fn axle_spawn_args_alloc(size: i64) -> *mut u8 {
    if size <= 0 {
        return ptr::null_mut();
    }
    // SAFETY: `size > 0` (checked); the pool hands back a block of
    // exactly `size` bytes, recycling a thread-local parked one when
    // available and falling through to `std::alloc` otherwise.
    let p = frame_pool::alloc(size as usize);
    if p.is_null() {
        // Codegen writes through this block immediately (the `__state`
        // store), so a null would be an unconditional segfault. An
        // allocator failure here is unrecoverable — abort
        // deterministically, the same contract as `next_handle`'s
        // overflow guard, rather than hand back a null.
        diag::abort_with_diag(format_args!(
            "Axle runtime: out of memory allocating a {size}-byte coroutine/spawn frame"
        ));
    }
    p
}

/// Pair of [`axle_spawn_args_alloc`]. `size` must match the original alloc.
///
/// # Safety
///
/// `ptr` must have been returned by [`axle_spawn_args_alloc`] with the same
/// `size`, and must not have been freed already. Null pointers are a
/// no-op.
#[no_mangle]
pub unsafe extern "C" fn axle_spawn_args_free(ptr: *mut u8, size: i64) {
    if ptr.is_null() || size <= 0 {
        return;
    }
    // SAFETY: `ptr` came from `axle_spawn_args_alloc` (→ the pool) with
    // this exact `size`; the caller relinquishes ownership. The pool
    // parks it for reuse or releases it when its bucket is full.
    frame_pool::free(ptr, size as usize);
}

/// Tear down a finished or cancelled coroutine frame: free its owned
/// `AxleString` fields, then release the shell. The single teardown path —
/// shared by completion, exception, and cancellation — so an owned string
/// built in an `async fn` is never leaked and the order is fixed in one place.
///
/// `offsets` (length `count`) are byte-offsets into `frame` of `*const c_char`
/// slots: codegen nulls them at frame creation and the body assigns them, so
/// an unset slot frees null (a no-op).
///
/// # Safety
/// `frame`/`frame_size` came from `axle_spawn_args_alloc`; `offsets`/`count`
/// are the codegen descriptor for this frame. Run exactly once per frame.
pub(crate) unsafe fn teardown_coro_frame(
    frame: *mut u8,
    frame_size: i64,
    offsets: *const i64,
    count: i64,
) {
    if !frame.is_null() && !offsets.is_null() && count > 0 {
        for i in 0..count as usize {
            let off = *offsets.add(i);
            // Bound each offset against the frame: a corrupt or drifted
            // descriptor whose `off` lands outside the allocation would
            // make `frame.add(off)` an out-of-bounds pointer and the
            // following `axle_string_free(*slot)` a free of an arbitrary
            // address. An owned-string slot is a `*const c_char` (8 bytes),
            // so the slot is in-bounds only when `off + 8 <= frame_size`.
            // An out-of-range offset is skipped, not dereferenced. `checked_add`
            // guards the `off + 8` against an `i64` overflow: an `off` near
            // `i64::MAX` (the very corruption this defends against) would
            // otherwise wrap negative and slip past the `<= frame_size` test.
            if off >= 0 && off.checked_add(8).is_some_and(|end| end <= frame_size) {
                let slot = frame.add(off as usize) as *mut *const raw::c_char;
                marshal::axle_string_free(*slot);
                *slot = ptr::null();
            }
        }
    }
    axle_spawn_args_free(frame, frame_size);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_alloc_zero_size_returns_null() {
        unsafe {
            assert!(axle_spawn_args_alloc(0).is_null());
            assert!(axle_spawn_args_alloc(-1).is_null());
        }
    }

    #[test]
    fn test_teardown_ignores_offset_past_frame_end() {
        // A drifted descriptor whose offset lands at/after the frame end
        // (or whose slot would straddle the boundary) must be skipped, not
        // dereferenced — otherwise `axle_string_free` would free an
        // arbitrary address. The frame here holds no real owned strings;
        // every offset is out of range, so teardown must touch none of
        // them and simply release the shell without crashing.
        unsafe {
            let frame_size = 16i64;
            let frame = axle_spawn_args_alloc(frame_size);
            assert!(!frame.is_null());
            // Zero the frame so any erroneously-followed slot would read a
            // null pointer (a benign free) rather than garbage — keeps the
            // test about the bound, not about heap contents.
            ptr::write_bytes(frame, 0, frame_size as usize);
            // off == frame_size: slot fully past the end.
            // off == frame_size - 4: slot (8 bytes) straddles the end.
            // off way past the end: clearly out of bounds.
            let offsets: [i64; 3] = [frame_size, frame_size - 4, 1_000_000];
            // Must not panic, segfault, or free out-of-bounds; it only
            // releases the frame shell.
            teardown_coro_frame(frame, frame_size, offsets.as_ptr(), offsets.len() as i64);
        }
    }
}
