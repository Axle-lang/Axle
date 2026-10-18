//! The live `mmap` blocks of the huge tier — base address → mapped length.
//!
//! The release side asks what a pointer **is** instead of inferring it from its
//! alignment: libc can serve a 2 MiB-sized block on a 2 MiB-aligned base, and
//! `munmap`ping that corrupts an allocator region still in use. One entry per
//! live mapping, touched at each end of a buffer's life.

use std::ffi::c_void;
use std::sync::Mutex;
use std::vec::Vec;

/// Base address → the byte length actually mapped. Keyed by the base because
/// that is what the release holds: `munmap` takes whole mappings.
static LIVE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// Run `f` over the live set. A poisoned lock is recovered rather than
/// propagated: an entry left by a thread that died mid-insert is a smaller
/// fault than every later free reading an inconsistent registry.
fn with_live<T>(f: impl FnOnce(&mut Vec<(usize, usize)>) -> T) -> T {
    match LIVE.lock() {
        Ok(mut live) => f(&mut live),
        Err(poisoned) => f(&mut poisoned.into_inner()),
    }
}

/// Record the block `base` of `len` bytes the huge tier just mapped.
pub(crate) fn record(base: *mut c_void, len: usize) {
    with_live(|live| live.push((base as usize, len)));
}

/// Whether `base` is a live block of the huge tier. Asked by the tests that
/// pin the two answers — `take` is what the release path needs.
#[cfg(test)]
pub(crate) fn contains(base: *mut c_void) -> bool {
    with_live(|live| live.iter().any(|(addr, _)| *addr == base as usize))
}

/// The length `base` was mapped with, removing it from the live set — `None`
/// for a libc block, and for a block already released through here. The caller
/// reads `None` as "not ours" and takes the libc path; on a second release of
/// one mapping that is a double free of a pointer libc never issued, which is
/// the program's fault and not a case this registry can make good.
pub(crate) fn take(base: *mut c_void) -> Option<usize> {
    let addr = base as usize;
    with_live(|live| {
        live.iter()
            .position(|(mapped, _)| *mapped == addr)
            .map(|i| live.swap_remove(i).1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pointer libc never issued, and never dereferenced here — the registry
    /// is an address book, so its tests never read through one.
    fn addr(n: usize) -> *mut c_void {
        n as *mut c_void
    }

    #[test]
    fn test_a_recorded_block_is_taken_once_with_its_length() {
        record(addr(0x1000), 4096);
        assert!(contains(addr(0x1000)));
        assert_eq!(take(addr(0x1000)), Some(4096));
        assert!(!contains(addr(0x1000)));
    }

    #[test]
    fn test_a_second_take_of_the_same_block_answers_none() {
        record(addr(0x2000), 8192);
        assert_eq!(take(addr(0x2000)), Some(8192));
        assert_eq!(take(addr(0x2000)), None);
    }

    #[test]
    fn test_an_unrecorded_pointer_is_never_ours() {
        // What the libc fallback, `malloc`, and a 2 MiB-aligned libc block all
        // answer.
        assert!(!contains(addr(0x20_0000)));
        assert_eq!(take(addr(0x20_0000)), None);
    }
}
