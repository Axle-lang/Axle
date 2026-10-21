//! Aligned heap allocator for large arrays — bypasses libc malloc
//! when the requested size is at least 2 MiB so the resulting region
//! can actually be backed by Transparent Huge Pages.
//!
//! ## Why a custom allocator
//!
//! The first attempt at hinting THP was a `madvise(MADV_HUGEPAGE)`
//! call right after `malloc(N)`. It silently failed in practice
//! because:
//!
//!   * `malloc` returns 16-byte aligned pointers; the kernel only
//!     promotes regions whose start is a 2 MiB-aligned page
//!     boundary, so `madvise` accepted the call but produced no
//!     effective promotion.
//!   * `khugepaged` (the daemon that coalesces 4 KiB pages into
//!     2 MiB hugepages post-hoc) scans on a timer measured in seconds, so
//!     a short-lived program exits long before any scan happens.
//!
//! Calling `mmap(MAP_ANONYMOUS)` directly avoids both problems:
//! the returned region is page-aligned by construction, and the
//! `MADV_HUGEPAGE` hint applied immediately after lets the kernel
//! map huge pages on first touch (the *eager* path, not the
//! khugepaged *lazy* path).
//!
//! ## Trade-offs
//!
//! * The release path is paired and asks [`crate::mmap_registry`] what the
//!   block is, rather than trusting the caller's tier: whether *this* pointer
//!   came from `mmap` depends on the platform and on whether the alloc fell
//!   back under pressure, neither knowable when the tier is stamped.
//! * The same record answers the grow path — [`__axle_runtime_buffer_realloc`]
//!   reaches for `libc::realloc` only when the block is libc's.
//! * Below 2 MiB the call falls through to `libc::malloc` /
//!   `libc::calloc`. mmap has page-rounded overhead, so a 1 KiB
//!   request via mmap would inflate to a 4 KiB resident footprint —
//!   pure waste for small allocations.
//! * Non-Linux targets fall through to libc unconditionally —
//!   Windows has `VirtualAlloc(MEM_LARGE_PAGES)` but it requires the
//!   `SeLockMemoryPrivilege` token and a separate hugepage reserve
//!   pool, which is a heavier opt-in. macOS has Mach VM hints we
//!   don't expose. Until those targets need it, libc fallback is
//!   the safer baseline.

use std::os::raw::c_void;
use std::ptr;

use crate::huge_pages::HUGE_THRESHOLD;
#[cfg(target_os = "linux")]
use crate::huge_pages::{apply_huge_hints, round_up_to_huge};
#[cfg(target_os = "linux")]
use crate::mapping_move;
#[cfg(target_os = "linux")]
use crate::mmap_registry;

/// Drop-in `malloc(size)` replacement for a heap allocation sema routed to the
/// huge tier. Returns a pointer the caller treats as opaque.
///
/// The size test here is **not** a second opinion on sema's routing: sema
/// stamps the tier from a constant total, and codegen calls this only on that
/// stamp. It is the platform axis — the `mmap` path exists on Linux only — and
/// the fallback when a huge-sized request cannot be mapped. Both produce a libc
/// pointer under a huge size, which is exactly why the release side reads the
/// pointer rather than the size.
///
/// # Safety
///
/// Codegen must call this with `size > 0`. The returned pointer is
/// page-aligned on Linux for `size >= HUGE_THRESHOLD`; smaller
/// allocations come from libc malloc with its usual 16-byte
/// alignment. The result is released through [`__axle_runtime_huge_free`]
/// with the same size — the scope-exit `DropArray` sema stamps, or a
/// hand-written `free()`, both of which carry it.
#[no_mangle]
pub unsafe extern "C" fn __axle_runtime_huge_alloc(size: usize) -> *mut c_void {
    // `libc::malloc(0)` is implementation-defined (it may return null or a
    // unique non-null pointer that must still be freed) — neither is a
    // sensible array backing. A zero-size request returns null directly so
    // the contract is uniform across platforms and callers.
    if size == 0 {
        return ptr::null_mut();
    }
    #[cfg(target_os = "linux")]
    {
        if size >= HUGE_THRESHOLD {
            return mmap_aligned(size, false);
        }
    }
    let _ = HUGE_THRESHOLD;
    libc::malloc(size) as *mut c_void
}

/// Drop-in `calloc(nmemb, size)` replacement. `mmap(MAP_ANONYMOUS)`
/// already zeroes the returned pages on Linux (the kernel maps
/// shared zero pages until first write), so the calloc semantics
/// fall out for free without an explicit memset.
///
/// # Safety
///
/// `nmemb * size` must not overflow `usize`. Codegen guarantees
/// this via the same checked-mul guard used for the libc-calloc
/// fast path.
#[no_mangle]
pub unsafe extern "C" fn __axle_runtime_huge_calloc(nmemb: usize, size: usize) -> *mut c_void {
    // Codegen is supposed to have proved nmemb*size cannot overflow at the
    // call site (same checked_mul guard the libc-calloc fast path uses).
    // Surface a missing guard in dev/test; release stays defensive with a
    // null return rather than UB on a wrapped allocation.
    debug_assert!(
        nmemb.checked_mul(size).is_some(),
        "huge_calloc: nmemb * size overflowed usize ({} * {})",
        nmemb,
        size,
    );
    let total = match nmemb.checked_mul(size) {
        Some(v) => v,
        None => return ptr::null_mut(),
    };
    #[cfg(target_os = "linux")]
    {
        if total >= HUGE_THRESHOLD {
            return mmap_aligned(total, true);
        }
    }
    let _ = total;
    libc::calloc(nmemb, size) as *mut c_void
}

/// Linux-only: huge-page allocator. Two-step strategy that gets
/// THP-backed pages on any kernel >= 3.x with
/// `transparent_hugepage` enabled, with zero address-space waste in
/// the common case where the kernel naturally aligns the mapping.
///
/// ## Fast path (no waste)
///
/// `mmap(MAP_ANONYMOUS, size)` is requested at the exact aligned
/// size. Linux 5.x routinely returns 2 MiB-aligned addresses for
/// large anonymous mappings (the kernel picks from a high-alignment
/// region for sizes >= ~128 KiB). When that's the case we keep the
/// mapping as-is and apply hints + prefault — no over-allocation,
/// no trimming, no extra resident bytes.
///
/// ## Slow path (rare misalignment)
///
/// If the kernel happens to land on a non-2 MiB-aligned address,
/// we `munmap` the region and re-issue with `aligned_size +
/// 2 MiB`, then carve out a 2 MiB-aligned subregion and `munmap`
/// the unused front + back slices. Costs +2 MiB transient address
/// space; the kernel reclaims the trimmed VMAs immediately.
///
/// ## Hints applied to whichever region we keep
///
/// 1. `MADV_HUGEPAGE` — required when
///    `/sys/kernel/mm/transparent_hugepage/enabled=madvise`.
/// 2. `MADV_POPULATE_WRITE` (Linux 5.14+) — eager population
///    honouring the hugepage hint.
/// 3. Manual prefault loop — belt-and-braces single-byte volatile
///    write per 2 MiB chunk. Covers pre-5.14 kernels and exotic
///    configs where `MADV_POPULATE_WRITE` no-ops.
///
/// Last-resort fallback when every `mmap` attempt in `mmap_aligned`
/// fails. `libc::malloc` doesn't zero its result, so a caller that
/// reached us through `__axle_runtime_huge_calloc` would otherwise
/// silently get garbage memory. Honour the calloc semantics with an
/// explicit `write_bytes` on the way out.
#[cfg(target_os = "linux")]
unsafe fn malloc_fallback(size: usize, zeroed: bool) -> *mut c_void {
    let p = libc::malloc(size);
    if zeroed && !p.is_null() {
        std::ptr::write_bytes(p as *mut u8, 0, size);
    }
    p as *mut c_void
}

#[cfg(target_os = "linux")]
unsafe fn mmap_aligned(size: usize, zeroed: bool) -> *mut c_void {
    let aligned_size = round_up_to_huge(size);

    // Fast path: ask for the exact aligned size and check whether
    // the kernel happened to return a 2 MiB-aligned address. Saves
    // +2 MiB of resident memory per allocation in the common case.
    let ptr = libc::mmap(
        std::ptr::null_mut(),
        aligned_size,
        libc::PROT_READ | libc::PROT_WRITE,
        libc::MAP_ANONYMOUS | libc::MAP_PRIVATE,
        -1,
        0,
    );
    if ptr == libc::MAP_FAILED {
        return malloc_fallback(size, zeroed);
    }
    if (ptr as usize) & (HUGE_THRESHOLD - 1) == 0 {
        apply_huge_hints(ptr, aligned_size);
        mmap_registry::record(ptr, aligned_size);
        return ptr;
    }

    // Slow path: kernel landed on a misaligned address. Free this
    // mapping and try again with one extra huge page of headroom
    // so we can carve out a 2 MiB-aligned subregion.
    let _ = libc::munmap(ptr, aligned_size);

    let oversize = aligned_size.saturating_add(HUGE_THRESHOLD);
    let raw = libc::mmap(
        std::ptr::null_mut(),
        oversize,
        libc::PROT_READ | libc::PROT_WRITE,
        libc::MAP_ANONYMOUS | libc::MAP_PRIVATE,
        -1,
        0,
    );
    if raw == libc::MAP_FAILED {
        // Both mmaps failed — fall through to libc malloc as a
        // last-resort. The caller still gets a valid pointer; we
        // just lose the huge-page guarantee for this allocation.
        return malloc_fallback(size, zeroed);
    }

    let raw_addr = raw as usize;
    let aligned_addr = (raw_addr + HUGE_THRESHOLD - 1) & !(HUGE_THRESHOLD - 1);
    let front_pad = aligned_addr - raw_addr;
    let back_pad = oversize - front_pad - aligned_size;

    if front_pad > 0 {
        let _ = libc::munmap(raw, front_pad);
    }
    if back_pad > 0 {
        let tail = (aligned_addr + aligned_size) as *mut c_void;
        let _ = libc::munmap(tail, back_pad);
    }

    let aligned_ptr = aligned_addr as *mut c_void;
    apply_huge_hints(aligned_ptr, aligned_size);
    mmap_registry::record(aligned_ptr, aligned_size);
    aligned_ptr
}

/// Pair of [`__axle_runtime_huge_alloc`] for an explicit free path. The
/// dynamic-array teardown (`FreeArray` in codegen) routes every array-buffer
/// release here, so one entry point frees both tiers: a recorded mapping is
/// `munmap`ped with its own length, anything else is `libc::free`d.
///
/// `size` is read by the `--alloc-stats` shim alone, which reports it as the
/// bytes a release gave back — this entry point is the only deallocator handed
/// a length the caller already knew. The release itself ignores it: the record
/// above is what answers which family the block belongs to. A build that does
/// not redirect onto that shim passes zero, so no caller may rely on the value.
///
/// # Safety
///
/// `ptr` must come from [`__axle_runtime_huge_alloc`],
/// [`__axle_runtime_huge_calloc`] or libc's allocator.
#[no_mangle]
pub unsafe extern "C" fn __axle_runtime_huge_free(ptr: *mut c_void, size: usize) {
    if ptr.is_null() {
        return;
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(mapped) = mmap_registry::take(ptr) {
            libc::munmap(ptr, mapped);
            return;
        }
    }
    let _ = size;
    libc::free(ptr);
}

/// Grow the array block at `ptr` to `new_size` bytes, carrying its contents
/// across, and answer the new base — `realloc` where the block is libc's, a
/// page move (or, failing that, allocate-copy-release) where it is one of the
/// huge tier's mappings.
///
/// `libc::realloc` is the wrong door for a mapping whatever the size: that base
/// is not a block libc handed out, so it aborts or corrupts the allocator's own
/// bookkeeping. The site that folds `malloc` + copy + `free` into a grow cannot
/// decide this — the family is a runtime property — so the decision lives one
/// call wide, here.
///
/// # Safety
///
/// `ptr` must be null or a live block from the huge tier or libc, and
/// `new_size` must not overflow `usize`.
#[no_mangle]
pub unsafe extern "C" fn __axle_runtime_buffer_realloc(
    ptr: *mut c_void,
    new_size: usize,
) -> *mut c_void {
    if ptr.is_null() {
        return libc::malloc(new_size) as *mut c_void;
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(mapped) = mmap_registry::take(ptr) {
            if new_size >= HUGE_THRESHOLD {
                let target = round_up_to_huge(new_size);
                if target <= mapped {
                    // The mapping already spans the request.
                    mmap_registry::record(ptr, mapped);
                    return ptr;
                }
                let moved = mapping_move::relocate(ptr, mapped, target);
                if !moved.is_null() {
                    return moved;
                }
            }
            // The mapping's own length, not the caller's size: it is what was
            // actually mapped, so the copy reads only pages we own.
            let new = if new_size >= HUGE_THRESHOLD {
                __axle_runtime_huge_alloc(new_size)
            } else {
                libc::malloc(new_size) as *mut c_void
            };
            if new.is_null() {
                // `realloc` semantics: a failed grow leaves the old block live.
                mmap_registry::record(ptr, mapped);
                return new;
            }
            ptr::copy_nonoverlapping(ptr as *const u8, new as *mut u8, mapped.min(new_size));
            libc::munmap(ptr, mapped);
            return new;
        }
    }
    libc::realloc(ptr, new_size) as *mut c_void
}

#[cfg(test)]
mod tests {
    use axle_common::limits;

    use super::*;

    #[test]
    fn test_huge_alloc_zero_size_returns_null() {
        // `malloc(0)` is implementation-defined; the wrapper must give a
        // deterministic null so no freeable garbage pointer escapes.
        // SAFETY: a zero-size request never dereferences anything.
        let p = unsafe { __axle_runtime_huge_alloc(0) };
        assert!(p.is_null());
    }

    #[test]
    fn test_huge_alloc_small_size_is_usable_and_freeable() {
        // A sub-threshold request falls through to libc malloc; it must
        // return a writable block that frees cleanly through the pair.
        // SAFETY: 64 bytes are allocated, written within bounds, then freed
        // exactly once with the matching size.
        unsafe {
            let p = __axle_runtime_huge_alloc(64) as *mut u8;
            assert!(!p.is_null());
            ptr::write_bytes(p, 0xAB, 64);
            __axle_runtime_huge_free(p as *mut c_void, 64);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_round_up_to_huge_exact_multiple_is_unchanged() {
        // A size that is already an exact multiple of the 2 MiB threshold
        // must round to itself — rounding it up regardless would over-map
        // by a full huge page on every aligned-size request.
        assert_eq!(round_up_to_huge(HUGE_THRESHOLD), HUGE_THRESHOLD);
        assert_eq!(round_up_to_huge(HUGE_THRESHOLD * 3), HUGE_THRESHOLD * 3);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_round_up_to_huge_rounds_up_to_next_multiple() {
        // One byte past a multiple must round up to the *next* multiple,
        // not stay put — `__axle_runtime_huge_free` trusts this rounding
        // to `munmap` the same length `mmap_aligned` actually reserved.
        assert_eq!(round_up_to_huge(HUGE_THRESHOLD + 1), HUGE_THRESHOLD * 2);
        assert_eq!(round_up_to_huge(1), HUGE_THRESHOLD);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_round_up_to_huge_saturates_instead_of_wrapping_near_usize_max() {
        // A size near `usize::MAX` must saturate-then-mask, never wrap back
        // down to a *small* value: a wrap would `mmap` a tiny region while the
        // caller believes it got near-`usize::MAX` bytes.
        let huge = usize::MAX - 10;
        let rounded = round_up_to_huge(huge);
        assert!(
            rounded > usize::MAX - HUGE_THRESHOLD,
            "must stay within one threshold of usize::MAX, not wrap to a small value: {rounded}"
        );
    }

    #[test]
    fn test_huge_alloc_large_request_crosses_threshold_and_is_freeable() {
        // At/above the huge-page threshold the block comes from mmap on Linux
        // and plain libc elsewhere; either way it must be fully writable and
        // free cleanly through the paired deallocator.
        let size = limits::HUGE_PAGE_MIN_BYTES as usize;
        // SAFETY: `size` is non-zero; the block is written within its own
        // bounds (first and last byte) then freed exactly once with the
        // same size that was requested.
        unsafe {
            let p = __axle_runtime_huge_alloc(size) as *mut u8;
            assert!(!p.is_null());
            ptr::write_volatile(p, 0x11);
            ptr::write_volatile(p.add(size - 1), 0x22);
            assert_eq!(ptr::read_volatile(p), 0x11);
            assert_eq!(ptr::read_volatile(p.add(size - 1)), 0x22);
            #[cfg(target_os = "linux")]
            {
                // The huge-page path always returns a page-aligned (4 KiB)
                // base at minimum — mmap's fundamental guarantee — even on
                // the rare misaligned-then-retry slow path.
                assert!(
                    (p as usize).is_multiple_of(4096),
                    "huge allocation must be at least page-aligned: {p:p}"
                );
            }
            __axle_runtime_huge_free(p as *mut c_void, size);
        }
    }

    #[test]
    fn test_huge_calloc_large_request_is_zero_filled() {
        // `calloc` semantics must hold on the huge-page path too: every
        // byte of a large zero-init request reads back as zero, not
        // whatever the kernel/allocator happened to leave mapped.
        let nmemb = 4usize;
        let size = limits::HUGE_PAGE_MIN_BYTES as usize;
        // SAFETY: `nmemb * size` does not overflow (both are small,
        // well-known constants); the block is scanned within its own
        // bounds then freed exactly once with the matching total size.
        unsafe {
            let p = __axle_runtime_huge_calloc(nmemb, size) as *mut u8;
            assert!(!p.is_null());
            let total = nmemb * size;
            // Sampling the whole 8 MiB byte-by-byte is unnecessarily slow
            // for a unit test; a stride still catches a non-zeroed region
            // anywhere in the mapping without the full O(n) scan cost.
            let mut offset = 0usize;
            while offset < total {
                assert_eq!(
                    ptr::read_volatile(p.add(offset)),
                    0,
                    "byte at offset {offset} was not zeroed"
                );
                offset += 4096;
            }
            __axle_runtime_huge_free(p as *mut c_void, total);
        }
    }

    /// A libc block released through the huge-tier entry point at a huge size.
    /// This is what a dynamic-count `T[]` produces: `alloc_routing` cannot
    /// stamp a tier for a runtime count, so the buffer comes from libc while
    /// the teardown recomputes a size that may well clear the threshold. The
    /// registry is what keeps the release honest — at *any* alignment, which is
    /// the case an alignment test could not answer.
    #[test]
    fn test_huge_free_releases_a_libc_block_handed_to_it_at_a_huge_size() {
        let size = limits::HUGE_PAGE_MIN_BYTES as usize;
        // SAFETY: the block is `libc::malloc`'d at `size`, written within its
        // own bounds, and released exactly once through the paired entry point
        // — which must route it back to `libc::free`, not to `munmap`.
        unsafe {
            let p = libc::malloc(size) as *mut u8;
            assert!(!p.is_null());
            ptr::write_volatile(p, 0x5A);
            ptr::write_volatile(p.add(size - 1), 0xA5);
            #[cfg(target_os = "linux")]
            assert!(
                !mmap_registry::contains(p as *mut c_void),
                "a libc block is in no mapping registry: {p:p}"
            );
            __axle_runtime_huge_free(p as *mut c_void, size);
        }
    }

    /// The grow path over a **mapping**: `libc::realloc` must not see that base,
    /// and the contents have to come across — the folded `malloc` + copy +
    /// `free` idiom deleted the copy on the strength of it.
    #[test]
    fn test_buffer_realloc_moves_a_mapping_and_carries_the_contents() {
        // SAFETY: the block is a mapping of this tier, written within its own
        // bounds, grown once through the paired entry point, and released
        // through the huge free — never handed to libc's allocator.
        unsafe {
            let old = __axle_runtime_huge_alloc(HUGE_THRESHOLD) as *mut u8;
            assert!(!old.is_null());
            ptr::write_volatile(old, 0x5A);
            #[cfg(target_os = "linux")]
            assert!(
                mmap_registry::contains(old as *mut c_void),
                "the huge alloc must record what it mapped"
            );
            let grown = __axle_runtime_buffer_realloc(old as *mut c_void, HUGE_THRESHOLD * 2);
            assert!(!grown.is_null());
            assert_eq!(ptr::read_volatile(grown as *mut u8), 0x5A);
            __axle_runtime_huge_free(grown, HUGE_THRESHOLD * 2);
        }
    }

    /// And over a **libc block**, where the same call is `libc::realloc`.
    #[test]
    fn test_buffer_realloc_grows_a_libc_block_in_place() {
        // SAFETY: `malloc`'d at 16, written within those bytes, grown to 32,
        // released once through the same allocator.
        unsafe {
            let old = libc::malloc(16) as *mut u8;
            assert!(!old.is_null());
            ptr::write_volatile(old, 0x11);
            let grown = __axle_runtime_buffer_realloc(old as *mut c_void, 32) as *mut u8;
            assert!(!grown.is_null());
            assert_eq!(ptr::read_volatile(grown), 0x11);
            libc::free(grown as *mut c_void);
        }
    }

    /// Byte `i` of the pattern the growth tests write and check.
    #[cfg(target_os = "linux")]
    fn pattern_byte(i: usize) -> u8 {
        (i % 251) as u8
    }

    /// Several doublings through the page-move path: every byte written before
    /// a grow reads back after it, the registry keeps exactly one entry for the
    /// result, and the huge free releases that entry.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_buffer_realloc_grows_a_mapping_across_doublings_keeping_every_byte() {
        const DOUBLINGS: usize = 4;
        // SAFETY: each pointer is the live block the previous call answered; the
        // slices cover exactly the bytes written (never past the size the block
        // was grown to), and the final block is released once.
        unsafe {
            let mut size = HUGE_THRESHOLD;
            let mut block = __axle_runtime_huge_alloc(size) as *mut u8;
            assert!(!block.is_null());
            for i in 0..size {
                ptr::write(block.add(i), pattern_byte(i));
            }
            for _ in 0..DOUBLINGS {
                let grown_size = size * 2;
                let grown = __axle_runtime_buffer_realloc(block as *mut c_void, grown_size);
                assert!(!grown.is_null());
                let grown = grown as *mut u8;
                let kept = std::slice::from_raw_parts(grown, size);
                assert!(
                    kept.iter().enumerate().all(|(i, b)| *b == pattern_byte(i)),
                    "a byte changed across the grow to {grown_size}"
                );
                assert_eq!(
                    mmap_registry::entries_within(grown as *mut c_void, grown_size),
                    1,
                    "the grown mapping must be recorded exactly once"
                );
                let tail = std::slice::from_raw_parts(grown.add(size), size);
                assert!(tail.iter().all(|b| *b == 0), "the new tail must read zero");
                for i in size..grown_size {
                    ptr::write(grown.add(i), pattern_byte(i));
                }
                block = grown;
                size = grown_size;
            }
            __axle_runtime_huge_free(block as *mut c_void, size);
            assert!(
                !mmap_registry::contains(block as *mut c_void),
                "the huge free must release the record"
            );
        }
    }

    /// A request the mapping already spans answers the same base.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_buffer_realloc_within_the_mapped_length_keeps_the_base() {
        // SAFETY: the block is a live mapping grown once to a size inside its
        // own length, then released once.
        unsafe {
            // One byte past the threshold maps two huge pages, so a request for
            // exactly that span fits the mapping already held.
            let block = __axle_runtime_huge_alloc(HUGE_THRESHOLD + 1) as *mut c_void;
            assert!(!block.is_null());
            let same = __axle_runtime_buffer_realloc(block, HUGE_THRESHOLD * 2);
            assert_eq!(same, block);
            assert!(mmap_registry::contains(block));
            __axle_runtime_huge_free(block, HUGE_THRESHOLD * 2);
        }
    }

    /// A small libc block grown to a huge size stays on `libc::realloc`: the
    /// result is libc's, so the registry never learns of it.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_buffer_realloc_of_a_libc_block_to_a_huge_size_stays_with_libc() {
        // SAFETY: `malloc`'d at 16, grown through the entry point, released
        // once through the same allocator.
        unsafe {
            let old = libc::malloc(16) as *mut c_void;
            assert!(!old.is_null());
            let grown = __axle_runtime_buffer_realloc(old, HUGE_THRESHOLD);
            assert!(!grown.is_null());
            assert!(
                !mmap_registry::contains(grown),
                "a libc block is in no mapping registry: {grown:p}"
            );
            libc::free(grown);
        }
    }

    /// A null buffer reaches the release path for real — a zero-initialised
    /// `T[]` field an instance never allocated is released by the synthesised
    /// destructor like any other. It must be inert, not a `munmap(NULL, n)`.
    #[test]
    fn test_huge_free_of_a_null_pointer_is_inert() {
        // SAFETY: a null pointer is the one input the function must not
        // dereference, and returning early is the whole behaviour under test.
        unsafe {
            __axle_runtime_huge_free(ptr::null_mut(), 0);
            __axle_runtime_huge_free(ptr::null_mut(), HUGE_THRESHOLD * 4);
        }
    }

    /// The two sizes either side of the routing threshold, allocated and
    /// released through the pair. One byte decides which allocator serves the
    /// request, and the release side must reach the matching deallocator on
    /// both — a mismatch on either is a heap corruption with nothing to report
    /// it.
    #[test]
    fn test_huge_alloc_free_round_trips_on_both_sides_of_the_threshold() {
        for size in [HUGE_THRESHOLD - 1, HUGE_THRESHOLD] {
            // SAFETY: each block is allocated at `size`, written at its first
            // and last byte only, and released exactly once with that same
            // size — the pairing the entry points document.
            unsafe {
                let p = __axle_runtime_huge_alloc(size) as *mut u8;
                assert!(!p.is_null(), "allocation of {size} bytes failed");
                ptr::write_volatile(p, 0x3C);
                ptr::write_volatile(p.add(size - 1), 0xC3);
                assert_eq!(ptr::read_volatile(p), 0x3C);
                assert_eq!(ptr::read_volatile(p.add(size - 1)), 0xC3);
                __axle_runtime_huge_free(p as *mut c_void, size);
            }
        }
    }

    #[test]
    fn test_huge_alloc_repeated_calls_return_distinct_non_overlapping_blocks() {
        // Two live large allocations must never alias — writing a marker
        // through one and reading it back through the other would mean the
        // allocator handed out overlapping memory.
        let size = limits::HUGE_PAGE_MIN_BYTES as usize;
        // SAFETY: two independent blocks of `size` bytes, each written and
        // read within its own bounds, each freed exactly once.
        unsafe {
            let a = __axle_runtime_huge_alloc(size) as *mut u8;
            let b = __axle_runtime_huge_alloc(size) as *mut u8;
            assert!(!a.is_null() && !b.is_null());
            assert_ne!(a, b, "two live huge allocations must not alias");
            ptr::write_volatile(a, 0xAA);
            ptr::write_volatile(b, 0xBB);
            assert_eq!(ptr::read_volatile(a), 0xAA);
            assert_eq!(ptr::read_volatile(b), 0xBB);
            __axle_runtime_huge_free(a as *mut c_void, size);
            __axle_runtime_huge_free(b as *mut c_void, size);
        }
    }
}
