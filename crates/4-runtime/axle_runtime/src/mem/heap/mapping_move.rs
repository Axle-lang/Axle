//! Relocation of a huge-tier mapping to a larger one by moving its pages.
//!
//! Entry: `old` is a live mapping of this tier, already taken out of the
//! registry by the caller, `mapped` bytes long, on a 2 MiB boundary. Exit: on
//! success the answer is a mapping of `target` bytes on a 2 MiB boundary, with
//! the old contents in place, recorded in the registry, and `old` gone from the
//! address space; on failure the answer is null and `old` is untouched and
//! still unrecorded, so the caller's copy path starts from the state it would
//! have had without this module.

use std::os::raw::c_void;
use std::ptr;

use crate::huge_pages::{apply_huge_hints, round_up_to_huge, HUGE_THRESHOLD};
use crate::mmap_registry;

/// Move the mapping `old` of `mapped` bytes into a fresh, 2 MiB-aligned mapping
/// of `target` bytes (`target > mapped`, a multiple of the huge-page size),
/// without copying a byte: the kernel re-homes the page tables, and because
/// source and destination are both 2 MiB-aligned the huge PMDs stay huge.
///
/// The destination is reserved first and handed to `mremap` with
/// `MREMAP_FIXED`; growing in place (no `MAYMOVE`) is not tried because new
/// mappings are placed just below earlier ones, so the range above a mapping is
/// normally occupied. `MREMAP_FIXED` unmaps the destination range before it
/// moves anything, so a failing call leaves `old` intact and only the
/// reservation needs releasing.
///
/// Returns null when the reservation or the move fails.
///
/// # Safety
///
/// `old` must be a live mapping of exactly `mapped` bytes that nothing else
/// references, and `target` must satisfy the bounds above.
pub(crate) unsafe fn relocate(old: *mut c_void, mapped: usize, target: usize) -> *mut c_void {
    debug_assert!(target > mapped && target == round_up_to_huge(target));
    let Some(destination) = reserve_aligned_span(target) else {
        return ptr::null_mut();
    };
    let moved = libc::mremap(
        old,
        mapped,
        target,
        libc::MREMAP_MAYMOVE | libc::MREMAP_FIXED,
        destination,
    );
    if moved == libc::MAP_FAILED {
        let _ = libc::munmap(destination, target);
        return ptr::null_mut();
    }
    // The moved head kept its hints with its pages; only the new tail is
    // unadvised and unpopulated.
    // SAFETY: `[moved, moved + target)` is the mapping `mremap` just produced.
    apply_huge_hints(
        (moved as *mut u8).add(mapped) as *mut c_void,
        target - mapped,
    );
    mmap_registry::record(moved, target);
    moved
}

/// Reserve `size` bytes (a multiple of the huge-page size) of anonymous
/// read-write address space starting on a 2 MiB boundary, trimming the slack
/// the over-sized request carries on both sides. `None` when the kernel refuses
/// or the over-sized length does not fit `usize`.
unsafe fn reserve_aligned_span(size: usize) -> Option<*mut c_void> {
    let oversize = size.checked_add(HUGE_THRESHOLD)?;
    let raw = libc::mmap(
        ptr::null_mut(),
        oversize,
        libc::PROT_READ | libc::PROT_WRITE,
        libc::MAP_ANONYMOUS | libc::MAP_PRIVATE,
        -1,
        0,
    );
    if raw == libc::MAP_FAILED {
        return None;
    }
    let raw_addr = raw as usize;
    let aligned_addr = (raw_addr + HUGE_THRESHOLD - 1) & !(HUGE_THRESHOLD - 1);
    let front_pad = aligned_addr - raw_addr;
    let back_pad = oversize - front_pad - size;
    if front_pad > 0 {
        let _ = libc::munmap(raw, front_pad);
    }
    if back_pad > 0 {
        let _ = libc::munmap((aligned_addr + size) as *mut c_void, back_pad);
    }
    Some(aligned_addr as *mut c_void)
}
