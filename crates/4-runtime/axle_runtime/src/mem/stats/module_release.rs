//! The door the runtime returns a module-allocated block through.
//!
//! Entry: a block the compiled module allocated (a task's owned result, an owned
//! frame slot, a join's children buffer) that Rust code inside the staticlib
//! releases, where the `--alloc-stats` redirect of the module's call sites cannot
//! reach, and every string buffer the recycler takes back
//! (`string_cache::axle_string_pool_free` records it). Exit: the very release the
//! site made before, preceded, in a measured build only, by one record of it.
//!
//! The record goes through a hook the counting shims install on their first
//! allocation. An ordinary build installs none, so this door costs it one relaxed
//! load, and this module names no counter, tracker or lock: those stay reachable
//! only from the shims, which is what keeps them out of an unmeasured link.
//!
//! The hook's slot is [`crate::recorder_slot::RecorderSlot`], shared with the
//! other doors that report to a diagnostic build.

use core::ffi::c_void;

use crate::memory;
use crate::recorder_slot::RecorderSlot;

/// One release of a block the module allocated, as the measured build is told of
/// it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ModuleRelease {
    /// A block returned to libc's `free`.
    Block(*mut c_void),
    /// A block returned through the huge tier's deallocator, which is handed the
    /// byte count the allocation requested.
    SizedBlock {
        /// First byte of the allocation.
        base: *mut c_void,
        /// The byte count the allocation requested.
        bytes: usize,
    },
    /// A string buffer returned to the recycler, whoever released it: the
    /// recycler's own release door reports it, so no runtime path that frees a
    /// string can skip the count.
    StringBlock {
        /// First byte of the buffer, its length header.
        base: *mut u8,
        /// The total the allocation requested.
        total: usize,
    },
}

/// The slot the counting shims install into and the doors below read.
pub(crate) static MODULE_RELEASES: RecorderSlot<ModuleRelease> = RecorderSlot::empty();

/// `libc::free` of a block the module allocated, recorded first in a measured
/// build. The record precedes the free: once the block is back, another thread
/// may be handed the same address and mark it live again.
///
/// # Safety
/// As `libc::free`: `ptr` is null or a live libc allocation released exactly once.
pub(crate) unsafe fn release_module_block(ptr: *mut c_void) {
    MODULE_RELEASES.record(ModuleRelease::Block(ptr));
    // SAFETY: the caller's contract, passed through unchanged.
    unsafe { libc::free(ptr) };
}

/// [`memory::__axle_runtime_huge_free`] of a block the module allocated, recorded
/// first in a measured build.
///
/// # Safety
/// As `__axle_runtime_huge_free`: `base` is null or a live block of the huge
/// tier's allocator requested with `bytes`, released exactly once.
pub(crate) unsafe fn release_module_array(base: *mut c_void, bytes: usize) {
    MODULE_RELEASES.record(ModuleRelease::SizedBlock { base, bytes });
    // SAFETY: the caller's contract, passed through unchanged.
    unsafe { memory::__axle_runtime_huge_free(base, bytes) };
}

#[cfg(test)]
mod tests {
    use core::ptr;

    use super::*;

    /// The door still frees exactly the block it is given, recorder or not.
    #[test]
    fn test_release_module_block_frees_the_block_it_is_given() {
        // SAFETY: a fresh libc allocation, released once by the door under test;
        // a null input is the documented no-op.
        unsafe {
            let block = libc::malloc(16);
            assert!(!block.is_null());
            release_module_block(block);
            release_module_block(ptr::null_mut());
        }
    }
}
