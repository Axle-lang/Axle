//! The block one execution context's arena blob lives in.
//!
//! # Pipeline role
//!
//! The program mints, saves, loads and releases a blob through four functions
//! it registers ([`super::slot`]); the two that reserve and hand back the block
//! itself call here instead of the module's `malloc` / `free`.
//!
//! A blob is a per-context cache held until its context is dropped, and the
//! thread's own frame (the main thread's included) drops it only at thread
//! end. Reserved through the module's allocator, the `--alloc-stats` build
//! would count it and then report a leak the program never had; reserved here,
//! it is runtime-internal storage like a coroutine frame.
//!
//! # Entry / exit invariants
//!
//! Entry: `size` is the positive byte size of the program's blob struct, the
//! same on the free as on the alloc. Exit: a block aligned to
//! [`ALLOCATION_ALIGN`], the alignment the module's `malloc` gave it, or an
//! abort with a diagnostic; never null.

use alloc::alloc::{self as heap, Layout};

use axle_common::limits::ALLOCATION_ALIGN;

use crate::diag;

/// The layout of a blob of `size` bytes, or `None` when `size` is not a
/// positive byte count a layout can describe.
fn blob_layout(size: i64) -> Option<Layout> {
    let bytes = usize::try_from(size).ok().filter(|bytes| *bytes > 0)?;
    Layout::from_size_align(bytes, ALLOCATION_ALIGN as usize).ok()
}

/// Reserve the block of one arena blob, aborting rather than answering null.
///
/// # Safety
///
/// The block must be returned through [`axle_arena_blob_free`] with the same
/// `size`, exactly once. The contents are uninitialised.
#[no_mangle]
pub unsafe extern "C" fn axle_arena_blob_alloc(size: i64) -> *mut u8 {
    let Some(layout) = blob_layout(size) else {
        diag::abort_with_diag(format_args!(
            "an arena blob cannot be {size} bytes: the program's blob layout is malformed"
        ));
    };
    // SAFETY: `blob_layout` only answers a layout of non-zero size.
    let block = unsafe { heap::alloc(layout) };
    if block.is_null() {
        // Codegen writes through the block at once: abort rather than hand back
        // a null to segfault on.
        diag::abort_with_diag(format_args!(
            "out of memory allocating a {size}-byte arena blob"
        ));
    }
    block
}

/// Hand back a block of [`axle_arena_blob_alloc`]. A null `blob` is a no-op.
///
/// # Safety
///
/// `blob` must be null, or a block [`axle_arena_blob_alloc`] returned for this
/// same `size` that has not been freed since.
#[no_mangle]
pub unsafe extern "C" fn axle_arena_blob_free(blob: *mut u8, size: i64) {
    if blob.is_null() {
        return;
    }
    let Some(layout) = blob_layout(size) else {
        return;
    };
    // SAFETY: the caller guarantees `blob` came from `axle_arena_blob_alloc`
    // with this `size`, so `layout` is the one it was allocated under, and it is
    // released exactly once.
    unsafe { heap::dealloc(blob, layout) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes of a blob in these tests: the program's five words.
    const BLOB_BYTES: i64 = 40;

    /// A block comes back at the alignment `malloc` promised, and goes back
    /// through the pair.
    #[test]
    fn test_blob_alloc_is_aligned_to_the_allocation_alignment_and_frees() {
        // SAFETY: a positive size; the block is freed once with the same size.
        unsafe {
            let blob = axle_arena_blob_alloc(BLOB_BYTES);
            assert!(!blob.is_null());
            assert_eq!(blob as usize % ALLOCATION_ALIGN as usize, 0);
            blob.write_bytes(0, BLOB_BYTES as usize);
            axle_arena_blob_free(blob, BLOB_BYTES);
        }
    }

    /// Freeing nothing frees nothing.
    #[test]
    fn test_blob_free_of_null_is_a_no_op() {
        // SAFETY: null is the documented no-op.
        unsafe { axle_arena_blob_free(core::ptr::null_mut(), BLOB_BYTES) };
    }

    /// A size no layout describes has no layout.
    #[test]
    fn test_blob_layout_refuses_a_non_positive_size() {
        assert!(blob_layout(0).is_none());
        assert!(blob_layout(-1).is_none());
        assert!(blob_layout(BLOB_BYTES).is_some());
    }
}
