//! The huge-page tier's sizing and kernel hints, shared by the allocator that
//! maps a block and the relocation that moves one.
//!
//! Both of those modules need the same threshold, the same rounding and the same
//! hint chain; keeping them beneath the two lets the imports run one way.
//!
//! Entry: sizes in bytes. Exit: sizes rounded to the huge-page multiple, and
//! best-effort advice applied to a 2 MiB-aligned region.

#[cfg(target_os = "linux")]
use std::os::raw::c_void;

#[cfg(any(target_os = "linux", test))]
use axle_common::limits;

/// Allocator threshold, derived from the shared SSOT so the codegen
/// routing decision (`limits::HUGE_PAGE_MIN_BYTES`) and the runtime
/// allocator can never disagree on which sizes take the huge-page path.
/// Read on Linux, the one target with a huge tier, and by the tests that pin
/// the threshold everywhere.
#[cfg(any(target_os = "linux", test))]
pub(crate) const HUGE_THRESHOLD: usize = limits::HUGE_PAGE_MIN_BYTES as usize;

/// Round `size` up to a multiple of `HUGE_THRESHOLD` (2 MiB). Saturating
/// so a `size` near `usize::MAX` can't wrap to a tiny value — allocation
/// would under-map and the paired free would `munmap` a mismatched length.
/// Alloc and free share this so their rounding can never diverge.
#[cfg(target_os = "linux")]
#[inline]
pub(crate) fn round_up_to_huge(size: usize) -> usize {
    size.saturating_add(HUGE_THRESHOLD - 1) & !(HUGE_THRESHOLD - 1)
}

/// Apply the THP hint chain to a 2 MiB-aligned region: madvise
/// HUGEPAGE → madvise POPULATE_WRITE → manual prefault. Each step
/// is best-effort; failures degrade to the next.
#[cfg(target_os = "linux")]
pub(crate) unsafe fn apply_huge_hints(ptr: *mut c_void, size: usize) {
    // Step 1: mark the VMA huge-page-eligible. Required under
    // `transparent_hugepage/enabled=madvise`, harmless under `always`.
    let _ = libc::madvise(ptr, size, libc::MADV_HUGEPAGE);

    // Step 2: force eager population. On success (0) the kernel has
    // already faulted in every page honouring the hugepage hint, so the
    // manual prefault below is redundant — skip it and save one volatile
    // write per 2 MiB. Pre-5.14 returns EINVAL (and other configs may
    // no-op with a non-zero result), where step 3 covers the gap.
    let populated = libc::madvise(ptr, size, libc::MADV_POPULATE_WRITE) == 0;
    if populated {
        return;
    }

    // Manual prefault: one volatile zero-write per huge-page slot faults each
    // in before the timed hot path runs, and works where `MADV_POPULATE_WRITE`
    // is unavailable or a no-op (pre-5.14, virtualised, containerised).
    let mut offset = 0usize;
    while offset < size {
        // SAFETY: `[ptr, ptr + size)` is a valid writable mmap'd
        // region we own. `write_volatile` of zero doesn't change
        // observable contents (mmap returns zero pages already);
        // its sole purpose is forcing the page in.
        std::ptr::write_volatile((ptr as *mut u8).add(offset), 0u8);
        offset += HUGE_THRESHOLD;
    }
}
