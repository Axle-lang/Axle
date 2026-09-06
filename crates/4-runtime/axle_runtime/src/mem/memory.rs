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
//! * The release path exists and is paired: [`__axle_runtime_huge_free`]
//!   takes the size back and `munmap`s. It does **not** work by trusting the
//!   caller's tier — it discriminates on the pointer's own alignment, because
//!   only an `mmap` base is 2 MiB-aligned. That is the one thing sema cannot
//!   decide: whether *this* pointer came from `mmap` depends on the platform
//!   and on whether the alloc fell back under memory pressure, neither of which
//!   is knowable when the tier is stamped.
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

/// Allocator threshold, derived from the shared SSOT so the codegen
/// routing decision (`limits::HUGE_PAGE_MIN_BYTES`) and the runtime
/// allocator can never disagree on which sizes take the huge-page path.
const HUGE_THRESHOLD: usize = axle_common::limits::HUGE_PAGE_MIN_BYTES as usize;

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
        return std::ptr::null_mut();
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
        None => return std::ptr::null_mut(),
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

/// Round `size` up to a multiple of `HUGE_THRESHOLD` (2 MiB). Saturating
/// so a `size` near `usize::MAX` can't wrap to a tiny value — allocation
/// would under-map and the paired free would `munmap` a mismatched length.
/// Alloc and free share this so their rounding can never diverge.
#[cfg(target_os = "linux")]
#[inline]
fn round_up_to_huge(size: usize) -> usize {
    size.saturating_add(HUGE_THRESHOLD - 1) & !(HUGE_THRESHOLD - 1)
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
    aligned_ptr
}

/// Apply the THP hint chain to a 2 MiB-aligned region: madvise
/// HUGEPAGE → madvise POPULATE_WRITE → manual prefault. Each step
/// is best-effort; failures degrade to the next.
#[cfg(target_os = "linux")]
unsafe fn apply_huge_hints(ptr: *mut c_void, size: usize) {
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

    // Step 3: manual prefault. One volatile zero-write per 2 MiB
    // chunk forces each huge-page slot to be faulted in before
    // the program's timed hot path runs. Cheap (~20 writes for
    // a 40 MiB allocation) and works on every Linux kernel
    // including pre-5.14 / virtualised / containerised setups
    // where `MADV_POPULATE_WRITE` is unavailable or no-ops.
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

/// Pair of [`__axle_runtime_huge_alloc`] for an explicit free path.
/// The dynamic-array teardown (`FreeArray` in codegen) routes every
/// array-buffer release here, passing the byte size recovered from the
/// `[capacity|length]` header, so one entry point frees both tiers. `size`
/// discriminates: a huge (`>= HUGE_THRESHOLD`) allocation `munmap`s, a
/// smaller one `libc::free`s.
///
/// # Safety
///
/// `ptr` must come from a paired call to [`__axle_runtime_huge_alloc`]
/// or [`__axle_runtime_huge_calloc`] with the same `size`. Mixing
/// allocators (libc-malloc'd pointer freed via this function, or
/// vice-versa) is undefined behaviour.
#[no_mangle]
pub unsafe extern "C" fn __axle_runtime_huge_free(ptr: *mut c_void, size: usize) {
    if ptr.is_null() {
        return;
    }
    #[cfg(target_os = "linux")]
    {
        if is_mmap_block(ptr as usize, size) {
            let aligned = round_up_to_huge(size);
            libc::munmap(ptr, aligned);
            return;
        }
    }
    let _ = size;
    libc::free(ptr);
}

/// Whether the block at `addr`, released at `size` bytes, came from the `mmap`
/// path and must therefore be `munmap`ped rather than `libc::free`d.
///
/// Alignment is the discriminator, not size alone. A real huge buffer's base is
/// the raw `mmap` region, 2 MiB-aligned by construction in [`mmap_aligned`].
/// Any libc allocation's base is the pointer `malloc` returned, which sits past
/// the allocator's chunk header and so lands a few bytes past a page boundary —
/// never on a 2 MiB boundary. A huge-*sized* value that was nonetheless served
/// by libc malloc — a variable-count `T[]` under a size the tier stamp never
/// saw, or an mmap-pressure fallback — is therefore correctly `libc::free`d.
///
/// Which way it errs: the size test alone would `munmap` such a libc block,
/// handing the kernel a length it never mapped and corrupting the allocator's
/// view of a region it still owns. Requiring the alignment as well makes the
/// mistake fall the other way — an `mmap` base that somehow arrived under the
/// threshold would be `libc::free`d — and that direction cannot occur, because
/// the alloc path only takes the `mmap` branch at or above the same threshold
/// this reads.
///
/// Pure arithmetic on the two values the release side holds, so it is defined
/// (and tested) on every platform even though only Linux has a branch to take.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[inline]
fn is_mmap_block(addr: usize, size: usize) -> bool {
    size >= HUGE_THRESHOLD && addr & (HUGE_THRESHOLD - 1) == 0
}

#[cfg(test)]
mod tests {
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
            std::ptr::write_bytes(p, 0xAB, 64);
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
        // A size near `usize::MAX` must saturate-then-mask, never wrap
        // around `usize` back down to a *small* value — a genuine wrap
        // (`+` overflowing to near-zero) would silently `mmap` a tiny
        // region while the caller believes it received near-`usize::MAX`
        // bytes, an under-allocation invisible until the first
        // out-of-bounds write. `saturating_add` bounds the pre-mask value
        // at `usize::MAX`, so the masked result stays within one
        // `HUGE_THRESHOLD` of the input — nowhere near zero.
        let huge = usize::MAX - 10;
        let rounded = round_up_to_huge(huge);
        assert!(
            rounded > usize::MAX - HUGE_THRESHOLD,
            "must stay within one threshold of usize::MAX, not wrap to a small value: {rounded}"
        );
    }

    #[test]
    fn test_huge_alloc_large_request_crosses_threshold_and_is_freeable() {
        // A request at/above the 2 MiB threshold takes the huge-page path
        // on Linux (mmap) and the plain libc path elsewhere; either way the
        // returned block must be fully writable across its whole span and
        // free cleanly through the paired deallocator — the property that
        // matters for every caller regardless of platform.
        let size = axle_common::limits::HUGE_PAGE_MIN_BYTES as usize;
        // SAFETY: `size` is non-zero; the block is written within its own
        // bounds (first and last byte) then freed exactly once with the
        // same size that was requested.
        unsafe {
            let p = __axle_runtime_huge_alloc(size) as *mut u8;
            assert!(!p.is_null());
            std::ptr::write_volatile(p, 0x11);
            std::ptr::write_volatile(p.add(size - 1), 0x22);
            assert_eq!(std::ptr::read_volatile(p), 0x11);
            assert_eq!(std::ptr::read_volatile(p.add(size - 1)), 0x22);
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
        let size = axle_common::limits::HUGE_PAGE_MIN_BYTES as usize;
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
                    std::ptr::read_volatile(p.add(offset)),
                    0,
                    "byte at offset {offset} was not zeroed"
                );
                offset += 4096;
            }
            __axle_runtime_huge_free(p as *mut c_void, total);
        }
    }

    /// The deallocator-mismatch guard, stated on the predicate rather than on a
    /// round trip that would only crash when it is wrong.
    ///
    /// A huge *size* is not evidence of an `mmap` block: a variable-count `T[]`
    /// whose tier the stamp never saw, and every mmap-pressure fallback, reach
    /// the release path at a huge size holding a libc pointer. `munmap`ping one
    /// hands the kernel a length it never mapped.
    #[test]
    fn test_is_mmap_block_refuses_a_huge_size_at_a_libc_alignment() {
        // What `malloc` actually returns: 16-byte aligned, past a chunk header.
        assert!(!is_mmap_block(HUGE_THRESHOLD + 0x10, HUGE_THRESHOLD));
        assert!(!is_mmap_block(0x7f00_0000_0010, HUGE_THRESHOLD * 4));
        // Page-aligned but not huge-page-aligned is still not an `mmap` base
        // from this allocator, which only ever keeps a 2 MiB-aligned region.
        assert!(!is_mmap_block(HUGE_THRESHOLD + 4096, HUGE_THRESHOLD));
    }

    /// The other half: a genuine `mmap` base at a huge size must be recognised,
    /// or every huge buffer leaks its whole mapping through `libc::free`.
    #[test]
    fn test_is_mmap_block_accepts_an_aligned_base_at_or_above_the_threshold() {
        assert!(is_mmap_block(HUGE_THRESHOLD, HUGE_THRESHOLD));
        assert!(is_mmap_block(HUGE_THRESHOLD * 9, HUGE_THRESHOLD * 3));
    }

    /// The threshold is the same one the alloc path branches on, so the two
    /// cannot disagree about which sizes were mapped. One byte below it, the
    /// allocation went to libc — and the release must follow, whatever the
    /// pointer happens to be aligned to.
    #[test]
    fn test_is_mmap_block_below_the_threshold_is_never_a_mapping() {
        assert!(!is_mmap_block(HUGE_THRESHOLD, HUGE_THRESHOLD - 1));
        assert!(!is_mmap_block(HUGE_THRESHOLD * 4, 0));
    }

    /// A libc block released through the huge-tier entry point at a huge size —
    /// the exact arrangement the alignment discriminator exists for. This is
    /// what a dynamic-count `T[]` produces: `alloc_routing` cannot stamp a tier
    /// for a runtime count, so the buffer comes from libc while the teardown
    /// recomputes a size that may well clear the threshold.
    #[test]
    fn test_huge_free_releases_a_libc_block_handed_to_it_at_a_huge_size() {
        let size = axle_common::limits::HUGE_PAGE_MIN_BYTES as usize;
        // SAFETY: the block is `libc::malloc`'d at `size`, written within its
        // own bounds, and released exactly once through the paired entry point
        // — which must route it back to `libc::free`, not to `munmap`.
        unsafe {
            let p = libc::malloc(size) as *mut u8;
            assert!(!p.is_null());
            std::ptr::write_volatile(p, 0x5A);
            std::ptr::write_volatile(p.add(size - 1), 0xA5);
            assert!(
                !is_mmap_block(p as usize, size),
                "a libc block must not be classified as a mapping: {p:p}"
            );
            __axle_runtime_huge_free(p as *mut c_void, size);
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
            __axle_runtime_huge_free(std::ptr::null_mut(), 0);
            __axle_runtime_huge_free(std::ptr::null_mut(), HUGE_THRESHOLD * 4);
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
                std::ptr::write_volatile(p, 0x3C);
                std::ptr::write_volatile(p.add(size - 1), 0xC3);
                assert_eq!(std::ptr::read_volatile(p), 0x3C);
                assert_eq!(std::ptr::read_volatile(p.add(size - 1)), 0xC3);
                __axle_runtime_huge_free(p as *mut c_void, size);
            }
        }
    }

    #[test]
    fn test_huge_alloc_repeated_calls_return_distinct_non_overlapping_blocks() {
        // Two live large allocations must never alias — writing a marker
        // through one and reading it back through the other would mean the
        // allocator handed out overlapping memory.
        let size = axle_common::limits::HUGE_PAGE_MIN_BYTES as usize;
        // SAFETY: two independent blocks of `size` bytes, each written and
        // read within its own bounds, each freed exactly once.
        unsafe {
            let a = __axle_runtime_huge_alloc(size) as *mut u8;
            let b = __axle_runtime_huge_alloc(size) as *mut u8;
            assert!(!a.is_null() && !b.is_null());
            assert_ne!(a, b, "two live huge allocations must not alias");
            std::ptr::write_volatile(a, 0xAA);
            std::ptr::write_volatile(b, 0xBB);
            assert_eq!(std::ptr::read_volatile(a), 0xAA);
            assert_eq!(std::ptr::read_volatile(b), 0xBB);
            __axle_runtime_huge_free(a as *mut c_void, size);
            __axle_runtime_huge_free(b as *mut c_void, size);
        }
    }
}
