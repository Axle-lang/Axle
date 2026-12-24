//! Filling a block a counted release is about to give back.
//!
//! Entry: a live block the tracker knows, before the call that returns it. Exit:
//! its bytes read the freed pattern, never past the extent the block truly has.
//! A profiled run fills nothing: it measures time, and it prints no tally.

use libc::c_void;

use crate::block_cache::freed_fill::fill_freed;
use crate::profile;

/// What bounds a write into a released block, beyond the size the tracker holds.
///
/// The tracker can be stale: a block the runtime released without telling it may
/// be handed out again, smaller, at the same address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BlockExtent {
    /// A libc block: the allocator says how much it holds.
    Allocator,
    /// The release states the size, as the huge tier and the string recycler do.
    /// Such a block may be a mapping the allocator knows nothing of.
    Stated(usize),
}

impl BlockExtent {
    /// The bytes of `ptr`, asked for as `tracked`, that may be read or written.
    ///
    /// # Safety
    ///
    /// `ptr` is a live block; an [`BlockExtent::Allocator`] one came from libc.
    pub(super) unsafe fn bytes_of(self, ptr: *mut c_void, tracked: u64) -> usize {
        let tracked = usize::try_from(tracked).unwrap_or(usize::MAX);
        match self {
            // SAFETY: the caller's contract.
            BlockExtent::Allocator => tracked.min(unsafe { usable_bytes(ptr) }),
            BlockExtent::Stated(stated) => tracked.min(stated),
        }
    }

    /// Fill the block at `ptr` with the freed pattern, unless the run is
    /// profiled.
    ///
    /// # Safety
    ///
    /// As [`Self::bytes_of`], and nothing reads the block afterwards.
    pub(super) unsafe fn fill_released(self, ptr: *mut c_void, tracked: u64) {
        if profile::is_active() {
            return;
        }
        // SAFETY: the caller's contract.
        unsafe { self.overwrite(ptr, tracked) };
    }

    /// [`Self::fill_released`] whatever the run is measuring.
    ///
    /// # Safety
    ///
    /// As [`Self::fill_released`].
    unsafe fn overwrite(self, ptr: *mut c_void, tracked: u64) {
        // SAFETY: the caller owns the live block, and the length is clamped to
        // what it holds.
        unsafe { fill_freed(ptr.cast(), self.bytes_of(ptr, tracked)) };
    }
}

/// How many bytes the allocator holds at `ptr`.
///
/// # Safety
///
/// `ptr` is a live libc block.
unsafe fn usable_bytes(ptr: *mut c_void) -> usize {
    #[cfg(windows)]
    {
        extern "C" {
            fn _msize(block: *mut c_void) -> usize;
        }
        // SAFETY: the caller's contract.
        unsafe { _msize(ptr) }
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: the caller's contract.
        unsafe { libc::malloc_usable_size(ptr) }
    }
    #[cfg(target_vendor = "apple")]
    {
        // SAFETY: the caller's contract.
        unsafe { libc::malloc_size(ptr) }
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )))]
    {
        let _ = ptr;
        usize::MAX
    }
}

#[cfg(test)]
mod tests {
    use core::slice;

    use super::*;
    use crate::block_cache::freed_fill::FREED_BYTE;

    const BLOCK_BYTES: usize = 64;
    /// What the block holds before the fill.
    const OLD_BYTE: u8 = 0x11;

    /// A fresh libc block of [`BLOCK_BYTES`] bytes, every one [`OLD_BYTE`].
    fn block() -> *mut c_void {
        // SAFETY: a fresh allocation, written inside its own size.
        unsafe {
            let p = libc::malloc(BLOCK_BYTES);
            assert!(!p.is_null());
            core::ptr::write_bytes(p.cast::<u8>(), OLD_BYTE, BLOCK_BYTES);
            p
        }
    }

    /// The whole block reads the pattern, and a stated size below the tracked one
    /// stops the fill there.
    #[test]
    fn test_overwrite_covers_the_block_and_stops_at_the_stated_size() {
        // SAFETY: each block is live until the `free` after its reads.
        unsafe {
            let whole = block();
            BlockExtent::Allocator.overwrite(whole, BLOCK_BYTES as u64);
            let bytes = slice::from_raw_parts(whole.cast::<u8>(), BLOCK_BYTES);
            assert!(bytes.iter().all(|b| *b == FREED_BYTE));
            libc::free(whole);

            let part = block();
            BlockExtent::Stated(BLOCK_BYTES / 2).overwrite(part, BLOCK_BYTES as u64);
            let bytes = slice::from_raw_parts(part.cast::<u8>(), BLOCK_BYTES);
            assert!(bytes[..BLOCK_BYTES / 2].iter().all(|b| *b == FREED_BYTE));
            assert!(bytes[BLOCK_BYTES / 2..].iter().all(|b| *b == OLD_BYTE));
            libc::free(part);
        }
    }

    /// A stale, over-large tracked size never outruns what the allocator holds.
    #[test]
    fn test_bytes_of_clamps_a_stale_size_to_the_allocator_block() {
        let p = block();
        // SAFETY: a live libc block, released once below.
        unsafe {
            let held = BlockExtent::Allocator.bytes_of(p, u64::MAX);
            assert!(held >= BLOCK_BYTES);
            assert!(held < BLOCK_BYTES * 16);
            assert_eq!(BlockExtent::Allocator.bytes_of(p, 0), 0);
            libc::free(p);
        }
    }
}
