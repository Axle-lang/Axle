//! The live `mmap` blocks of the huge tier — base address → mapped length.
//!
//! The release side asks what a pointer **is** instead of inferring it from its
//! alignment: libc can serve a 2 MiB-sized block on a 2 MiB-aligned base, and
//! `munmap`ping that corrupts an allocator region still in use. One entry per
//! live mapping, touched at each end of a buffer's life.
//!
//! ## Boundary fast reject
//!
//! Every base ever recorded sits on a [`limits::HUGE_PAGE_MIN_BYTES`] boundary:
//! the allocator only keeps a mapping it has carved onto one, because the kernel
//! promotes nothing else. So an address off that boundary cannot be in the set,
//! and [`take`] / [`contains`] answer without touching the lock. This matters
//! because the release of *every* dynamic array reaches [`take`], and almost all
//! of them are small libc blocks whose 16-byte alignment fails the test at once.
//! The test is a necessary condition only: a libc block that happens to sit on a
//! 2 MiB boundary passes it and still goes through the lock and the scan, which
//! is what tells it apart from a mapping.

use alloc::vec::Vec;
use core::ffi::c_void;
use std::sync::Mutex;

use axle_common::limits;

/// The alignment every recorded base has: the huge-page size mappings are
/// carved to.
const BOUNDARY: usize = limits::HUGE_PAGE_MIN_BYTES as usize;

/// Base address → the byte length actually mapped. Keyed by the base because
/// that is what the release holds: `munmap` takes whole mappings.
static LIVE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// Whether `addr` lies on the boundary every recorded base lies on.
fn on_boundary(addr: usize) -> bool {
    addr & (BOUNDARY - 1) == 0
}

/// Run `f` over the live set. A poisoned lock is recovered rather than
/// propagated: an entry left by a thread that died mid-insert is a smaller
/// fault than every later free reading an inconsistent registry.
fn with_live<T>(f: impl FnOnce(&mut Vec<(usize, usize)>) -> T) -> T {
    match LIVE.lock() {
        Ok(mut live) => f(&mut live),
        Err(poisoned) => f(&mut poisoned.into_inner()),
    }
}

/// Record the block `base` of `len` bytes the huge tier just mapped. `base` is
/// on the huge-page boundary: the fast reject in [`take`] relies on it.
pub(crate) fn record(base: *mut c_void, len: usize) {
    debug_assert!(
        on_boundary(base as usize),
        "a recorded mapping must start on the huge-page boundary: {base:p}"
    );
    with_live(|live| live.push((base as usize, len)));
}

/// Whether `base` is a live block of the huge tier. Asked by the tests that
/// pin the two answers — `take` is what the release path needs.
#[cfg(test)]
pub(crate) fn contains(base: *mut c_void) -> bool {
    let addr = base as usize;
    on_boundary(addr) && with_live(|live| live.iter().any(|(mapped, _)| *mapped == addr))
}

/// How many live blocks start inside `[base, base + len)`. Lets a test assert a
/// grown mapping left exactly one entry behind without reading the whole set,
/// which other tests mutate concurrently.
#[cfg(test)]
pub(crate) fn entries_within(base: *mut c_void, len: usize) -> usize {
    let start = base as usize;
    let end = start.saturating_add(len);
    with_live(|live| {
        live.iter()
            .filter(|(mapped, _)| (start..end).contains(mapped))
            .count()
    })
}

/// The length `base` was mapped with, removing it from the live set — `None`
/// for a libc block, and for a block already released through here. The caller
/// reads `None` as "not ours" and takes the libc path; on a second release of
/// one mapping that is a double free of a pointer libc never issued, which is
/// the program's fault and not a case this registry can make good.
pub(crate) fn take(base: *mut c_void) -> Option<usize> {
    let addr = base as usize;
    if !on_boundary(addr) {
        return None;
    }
    with_live(|live| {
        live.iter()
            .position(|(mapped, _)| *mapped == addr)
            .map(|i| live.swap_remove(i).1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE_BYTES: usize = 4096;
    const SMALL_MAPPING_BYTES: usize = 2 * PAGE_BYTES;

    /// A pointer libc never issued, and never dereferenced here — the registry
    /// is an address book, so its tests never read through one. `slot` picks a
    /// distinct boundary-aligned address per test so concurrent tests never
    /// share a key.
    fn boundary_addr(slot: usize) -> *mut c_void {
        (BOUNDARY * slot) as *mut c_void
    }

    #[test]
    fn test_a_recorded_block_is_taken_once_with_its_length() {
        let base = boundary_addr(1);
        record(base, PAGE_BYTES);
        assert!(contains(base));
        assert_eq!(take(base), Some(PAGE_BYTES));
        assert!(!contains(base));
    }

    #[test]
    fn test_a_second_take_of_the_same_block_answers_none() {
        let base = boundary_addr(2);
        record(base, SMALL_MAPPING_BYTES);
        assert_eq!(take(base), Some(SMALL_MAPPING_BYTES));
        assert_eq!(take(base), None);
    }

    #[test]
    fn test_an_aligned_but_unrecorded_pointer_is_never_ours() {
        // What a 2 MiB-aligned libc block answers: it passes the boundary test
        // and the scan is what rejects it.
        let base = boundary_addr(3);
        assert!(!contains(base));
        assert_eq!(take(base), None);
    }

    #[test]
    fn test_an_off_boundary_pointer_is_rejected_without_taking_the_lock() {
        // With the lock held by this thread, a `take` that reached for it would
        // never return. Answering at all is the proof it did not.
        let off_boundary = (BOUNDARY * 4 + 16) as *mut c_void;
        let held = LIVE.lock();
        assert_eq!(take(off_boundary), None);
        assert!(!contains(off_boundary));
        drop(held);
    }
}
