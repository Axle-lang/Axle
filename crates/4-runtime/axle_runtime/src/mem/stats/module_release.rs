//! The door the runtime returns a module-allocated block through.
//!
//! Entry: a block the compiled module allocated (a task's owned result, an owned
//! frame slot, a join's children buffer, an owned string result) that Rust code
//! inside the staticlib releases, where the `--alloc-stats` redirect of the
//! module's call sites cannot reach. Exit: the very release the site made before,
//! preceded, in a measured build only, by one record of it.
//!
//! The record goes through a hook the counting shims install on their first
//! allocation. An ordinary build installs none, so this door costs it one relaxed
//! load, and this module names no counter, tracker or lock: those stay reachable
//! only from the shims, which is what keeps them out of an unmeasured link.
//!
//! The hook is a fn pointer behind an `AtomicPtr`, not a `OnceLock`: every
//! compiled program links this door, and a `OnceLock` names `std`'s `Once` with
//! its poisoning path and the panic printer behind it, the edge `alloc_track`
//! keeps out of the same link for the same reason.

use core::ffi::c_void;
use core::sync::atomic::{AtomicPtr, Ordering};
use core::{mem, ptr};
use std::os::raw::c_char;

use crate::{marshal, memory};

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
    /// An owned `string` data pointer, returned to the recycler by
    /// `axle_string_free`.
    String(*const c_char),
}

/// What a measured build installs to hear of a [`ModuleRelease`].
pub(crate) type ReleaseRecorder = fn(ModuleRelease);

/// Where the recorder lives: null until a counting shim installs one.
///
/// A fn-pointer behind an atomic rather than a `LazyLock` or a lock, so the
/// unmeasured path is one load and the type pulls no `std` synchronisation in.
///
/// Every access is `Relaxed`: the pointer names code, which is immutable, so
/// no write needs publishing with it, and the recorder reaches the counters
/// through their own atomics and locks.
pub(crate) struct RecorderSlot {
    installed: AtomicPtr<()>,
}

// The round trip `record` relies on: a fn pointer stored as a data pointer and
// read back unchanged needs the two to be the same width.
const _: () = assert!(mem::size_of::<ReleaseRecorder>() == mem::size_of::<*mut ()>());

impl RecorderSlot {
    /// A slot nothing has been installed in.
    pub(crate) const fn empty() -> Self {
        Self {
            installed: AtomicPtr::new(ptr::null_mut()),
        }
    }

    /// Install `recorder` unless one is installed already.
    ///
    /// Called on the allocation path, so after the first call it only loads:
    /// a store on every allocation would write one shared cache line from every
    /// thread of the measured program. Two threads racing the first call both
    /// store the same pointer.
    pub(crate) fn install(&self, recorder: ReleaseRecorder) {
        if self.installed.load(Ordering::Relaxed).is_null() {
            self.installed
                .store((recorder as *const ()).cast_mut(), Ordering::Relaxed);
        }
    }

    /// Tell the recorder of `release`, when one is installed.
    pub(crate) fn record(&self, release: ModuleRelease) {
        let installed = self.installed.load(Ordering::Relaxed);
        if installed.is_null() {
            return;
        }
        // SAFETY: `installed` is private and only `install` writes it, with a
        // `ReleaseRecorder` cast to `*const ()`; the slot never holds any other
        // non-null value. The `const` assertion above pins the two pointer
        // widths equal, so the transmute reads back the very fn pointer stored.
        let recorder = unsafe { mem::transmute::<*mut (), ReleaseRecorder>(installed) };
        recorder(release);
    }
}

/// The slot the counting shims install into and the doors below read.
pub(crate) static MODULE_RELEASES: RecorderSlot = RecorderSlot::empty();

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

/// `axle_string_free` of an owned string the module allocated, recorded first in
/// a measured build. The record reads the length header, so it must run before
/// the buffer goes back.
///
/// # Safety
/// As `axle_string_free`: `ptr` is null or an owned-string data pointer, released
/// exactly once.
pub(crate) unsafe fn release_module_string(ptr: *const c_char) {
    MODULE_RELEASES.record(ModuleRelease::String(ptr));
    // SAFETY: the caller's contract, passed through unchanged.
    unsafe { marshal::axle_string_free(ptr) };
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::AtomicUsize;

    use super::*;

    static HEARD: AtomicUsize = AtomicUsize::new(0);

    fn count_release(_release: ModuleRelease) {
        HEARD.fetch_add(1, Ordering::Relaxed);
    }

    /// An empty slot records nothing: the unmeasured path ends at the load, and
    /// calling through the null it holds would crash.
    #[test]
    fn test_record_with_no_recorder_installed_is_silent() {
        let slot = RecorderSlot::empty();
        slot.record(ModuleRelease::Block(ptr::null_mut()));
        assert!(slot.installed.load(Ordering::Relaxed).is_null());
    }

    /// An installed recorder hears each release once.
    #[test]
    fn test_record_with_a_recorder_installed_reaches_it_once() {
        let slot = RecorderSlot::empty();
        slot.install(count_release);
        let before = HEARD.load(Ordering::Relaxed);
        slot.record(ModuleRelease::Block(ptr::null_mut()));
        assert_eq!(HEARD.load(Ordering::Relaxed), before + 1);
    }

    fn ignore_release(_release: ModuleRelease) {}

    /// A second install leaves the first recorder in place: after the first
    /// call the allocation path only reads the slot.
    #[test]
    fn test_install_keeps_the_first_recorder() {
        let slot = RecorderSlot::empty();
        slot.install(count_release);
        slot.install(ignore_release);
        let before = HEARD.load(Ordering::Relaxed);
        slot.record(ModuleRelease::Block(ptr::null_mut()));
        assert_eq!(HEARD.load(Ordering::Relaxed), before + 1);
    }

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
