//! The counting stand-ins that resize a block: libc's `realloc` and the array
//! buffer grow.
//!
//! Entry: a block and the size wanted. Exit: the same contract as the real
//! door, with the new block counted out and the old one counted back.
//!
//! A block the tracker knows is always **moved**, so every pointer kept to the
//! old one reads the freed pattern. One it does not know, or any in a profiled
//! run, goes to the real door.

use core::ptr;
use core::sync::atomic::Ordering;

use axle_common::limits;
use libc::c_void;

use crate::alloc_track::{live_bytes, track_alloc, track_free, Returned};
use crate::{memory, profile};

use super::released_fill::BlockExtent;
use super::{note_block, note_free, retire_block, REALLOC_CALLS};

/// Counting stand-in for `realloc`.
///
/// Counted on both sides: an allocation of `size` bytes, so the byte counter
/// carries the whole new block, and a release of the old one, so a program whose
/// buffers only grow still balances.
///
/// # Safety
///
/// The caller's obligations are `realloc`'s own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    REALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the caller's contract.
    unsafe { Resize::Libc.run(ptr, size) }
}

/// Counting stand-in for `__axle_runtime_buffer_realloc`.
///
/// Counted like [`__axle_stats_realloc`]: the grow happens inside the staticlib,
/// where the libc `realloc` redirect cannot reach it.
///
/// # Safety
///
/// The caller's obligations are the grow door's own.
#[no_mangle]
pub unsafe extern "C" fn __axle_stats_buffer_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    REALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the caller's contract.
    unsafe { Resize::ArrayBuffer.run(ptr, size) }
}

/// The size from which the huge tier may serve a block with a mapping.
const MAPPED_FROM_BYTES: u64 = limits::HUGE_PAGE_MIN_BYTES;

/// Which door a resize stands in for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resize {
    Libc,
    ArrayBuffer,
}

impl Resize {
    /// # Safety
    ///
    /// The contract of the door `self` names.
    unsafe fn run(self, old: *mut c_void, size: usize) -> *mut c_void {
        match live_bytes(old).filter(|_| !profile::is_active()) {
            // SAFETY: the caller's contract; the tracker knows `old` as live.
            Some(old_bytes) => unsafe { self.move_block(old, old_bytes, size) },
            // SAFETY: the caller's contract.
            None => unsafe { self.real_door(old, size) },
        }
    }

    /// Allocate, copy, fill and release: a failed allocation leaves `old` live
    /// and counted, as `realloc` promises.
    ///
    /// # Safety
    ///
    /// `old` is a live block of `old_bytes` requested bytes.
    unsafe fn move_block(self, old: *mut c_void, old_bytes: u64, size: usize) -> *mut c_void {
        let extent = self.extent(old_bytes);
        let fresh = match size {
            0 => ptr::null_mut(),
            // SAFETY: a plain allocation of a non-zero size.
            _ => unsafe { self.allocate(old_bytes, size) },
        };
        if fresh.is_null() && size > 0 {
            return fresh;
        }
        if !fresh.is_null() {
            // SAFETY: two live blocks that cannot overlap, the copy bounded by
            // what each holds.
            unsafe {
                let kept = extent.bytes_of(old, old_bytes).min(size);
                ptr::copy_nonoverlapping(old.cast::<u8>(), fresh.cast::<u8>(), kept);
            }
            note_block(fresh, size as u64);
        }
        // SAFETY: `old` is live until the release below, which is its last use.
        unsafe {
            retire_block(old, extent);
            self.release(old, old_bytes);
        }
        fresh
    }

    /// The real resize, with the old address retired first: once the block is
    /// back, another thread may be handed it and record it live.
    ///
    /// # Safety
    ///
    /// The contract of the door `self` names.
    unsafe fn real_door(self, old: *mut c_void, size: usize) -> *mut c_void {
        let returned = track_free(old);
        // SAFETY: the caller's contract.
        let fresh = unsafe {
            match self {
                Resize::Libc => libc::realloc(old, size),
                Resize::ArrayBuffer => memory::__axle_runtime_buffer_realloc(old, size),
            }
        };
        let failed = fresh.is_null() && size > 0;
        if failed {
            // The old block is still live.
            if let Returned::Known { bytes } = returned {
                track_alloc(old, bytes);
            }
            return fresh;
        }
        if returned.is_counted() {
            note_free();
        }
        note_block(fresh, size as u64);
        fresh
    }

    /// An array buffer at or above the huge threshold may be a mapping.
    fn extent(self, old_bytes: u64) -> BlockExtent {
        match self {
            Resize::ArrayBuffer if old_bytes >= MAPPED_FROM_BYTES => {
                BlockExtent::Stated(old_bytes as usize)
            }
            Resize::ArrayBuffer | Resize::Libc => BlockExtent::Allocator,
        }
    }

    /// A new block of the family the real door would answer with: an array
    /// buffer stays releasable the way its old block was.
    ///
    /// # Safety
    ///
    /// `size` is non-zero.
    unsafe fn allocate(self, old_bytes: u64, size: usize) -> *mut c_void {
        let huge = self == Resize::ArrayBuffer
            && old_bytes >= MAPPED_FROM_BYTES
            && size as u64 >= MAPPED_FROM_BYTES;
        // SAFETY: a non-zero request.
        unsafe {
            match huge {
                true => memory::__axle_runtime_huge_alloc(size),
                false => libc::malloc(size),
            }
        }
    }

    /// # Safety
    ///
    /// `old` is a live block of the family `self` resizes, released once.
    unsafe fn release(self, old: *mut c_void, old_bytes: u64) {
        // SAFETY: the caller's contract.
        unsafe {
            match self {
                Resize::Libc => libc::free(old),
                Resize::ArrayBuffer => {
                    memory::__axle_runtime_huge_free(old, old_bytes as usize);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use core::slice;

    use super::*;
    use crate::alloc_stats::{
        __axle_stats_free, __axle_stats_malloc, FREE_CALLS, SERIAL_COUNTER_TESTS,
    };
    use crate::alloc_track::block_no_shim_saw;

    /// What the tests write before resizing.
    const OLD_BYTE: u8 = 0x22;
    const SMALL: usize = 64;
    const LARGE: usize = 4096;

    /// A counted block of [`SMALL`] bytes, every one [`OLD_BYTE`].
    fn counted_block() -> *mut c_void {
        // SAFETY: a fresh counted allocation, written inside its size.
        unsafe {
            let p = __axle_stats_malloc(SMALL);
            assert!(!p.is_null());
            ptr::write_bytes(p.cast::<u8>(), OLD_BYTE, SMALL);
            p
        }
    }

    /// Both doors move a known block, keep its contents, and leave exactly one
    /// block out: the old one released once, the new one live. Driven on the
    /// move itself: another test of this binary may have armed the profiler,
    /// which sends the shims to the real door.
    #[test]
    fn test_resize_moves_a_known_block_and_keeps_its_contents() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        for door in [Resize::Libc, Resize::ArrayBuffer] {
            // SAFETY: each block is resized once and released once.
            unsafe {
                let old = counted_block();
                let frees = FREE_CALLS.load(Ordering::Relaxed);
                let grown = door.move_block(old, SMALL as u64, LARGE);
                assert!(!grown.is_null());
                assert_ne!(grown, old, "the block is moved, never resized in place");
                assert_eq!(live_bytes(grown), Some(LARGE as u64));
                assert_eq!(FREE_CALLS.load(Ordering::Relaxed), frees + 1);
                let kept = slice::from_raw_parts(grown.cast::<u8>(), SMALL);
                assert!(kept.iter().all(|b| *b == OLD_BYTE));
                __axle_stats_free(grown);
            }
        }
    }

    /// Shrinking to the same or a smaller size moves too, and copies no further
    /// than the new block.
    #[test]
    fn test_resize_to_a_smaller_size_copies_what_fits() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        // SAFETY: as above.
        unsafe {
            let old = counted_block();
            let shrunk = Resize::Libc.move_block(old, SMALL as u64, SMALL / 4);
            assert!(!shrunk.is_null());
            let kept = slice::from_raw_parts(shrunk.cast::<u8>(), SMALL / 4);
            assert!(kept.iter().all(|b| *b == OLD_BYTE));
            __axle_stats_free(shrunk);
        }
    }

    /// A resize from null releases nothing, so it cannot balance a leak; a
    /// resize to zero releases the block and hands nothing out.
    #[test]
    fn test_resize_from_null_and_to_zero_count_one_side_only() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        // SAFETY: as above.
        unsafe {
            let frees = FREE_CALLS.load(Ordering::Relaxed);
            let fresh = __axle_stats_realloc(ptr::null_mut(), SMALL);
            assert_eq!(FREE_CALLS.load(Ordering::Relaxed), frees);
            assert!(__axle_stats_realloc(fresh, 0).is_null());
            assert_eq!(FREE_CALLS.load(Ordering::Relaxed), frees + 1);
            assert_eq!(live_bytes(fresh), None);
        }
    }

    /// A block no shim handed out is resized by the real door and its release is
    /// not counted.
    #[test]
    fn test_resize_of_an_unknown_block_counts_no_release() {
        let _serial = SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        // SAFETY: a plain libc block, resized and released once.
        unsafe {
            let foreign = block_no_shim_saw(SMALL);
            let frees = FREE_CALLS.load(Ordering::Relaxed);
            let grown = __axle_stats_realloc(foreign, LARGE);
            assert!(!grown.is_null());
            assert_eq!(FREE_CALLS.load(Ordering::Relaxed), frees);
            __axle_stats_free(grown);
        }
    }
}
