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
//!     2 MiB hugepages post-hoc) scans every ~10 s by default; a
//!     240 ms benchmark exits long before any scan happens.
//!
//! Calling `mmap(MAP_ANONYMOUS)` directly avoids both problems:
//! the returned region is page-aligned by construction, and the
//! `MADV_HUGEPAGE` hint applied immediately after lets the kernel
//! map huge pages on first touch (the *eager* path, not the
//! khugepaged *lazy* path).
//!
//! ## Trade-offs
//!
//! * `mmap` allocations are reclaimed by the kernel at process exit
//!   so the bench-style "allocate once, never free" pattern is
//!   sound. A future GC / explicit-free path needs a paired
//!   `munmap` — codegen would track the allocator origin per
//!   binding to know which deallocator to call. Not needed yet.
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

/// Allocator threshold matching `axle_common::abi::symbol::HINT_HUGE_PAGES_MIN_BYTES`.
/// Kept as a private constant here so the runtime stays standalone
/// (no `axle_common` dep — the runtime is the bottom of the stack).
const HUGE_THRESHOLD: usize = 2 * 1024 * 1024;

/// Drop-in `malloc(size)` replacement for codegen-emitted heap
/// allocations whose size is statically known at codegen time.
/// Returns a pointer the caller treats as opaque.
///
/// # Safety
///
/// Codegen must call this with `size > 0`. The returned pointer is
/// page-aligned on Linux for `size >= HUGE_THRESHOLD`; smaller
/// allocations come from libc malloc with its usual 16-byte
/// alignment. The caller never frees the result today — when a free
/// path lands, it must route through [`__axle_runtime_huge_free`]
/// with the original size so the deallocator picks the right
/// release primitive.
#[no_mangle]
pub unsafe extern "C" fn __axle_runtime_huge_alloc(size: usize) -> *mut c_void {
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

/// Linux-only: `mmap(MAP_ANONYMOUS)` rounded up to 2 MiB plus a
/// `MADV_HUGEPAGE` + `MADV_POPULATE_WRITE` pair so the resulting
/// region is **eagerly** backed by Transparent Huge Pages — not just
/// hinted lazily. `_zeroed` is a no-op flag (mmap always returns
/// zero pages) kept on the signature so the calling convention
/// parallels `malloc` vs `calloc`.
///
/// ## Why both madvise calls
///
/// `MADV_HUGEPAGE` alone marks the VMA as huge-page-eligible but
/// the actual promotion is deferred to `khugepaged`'s ~10 s scan
/// cadence — too slow for short-running benches whose hot loop
/// finishes before `khugepaged` even sees the new VMA. The lazy
/// path produces the partial-promotion we measured on
/// `intensive.axle` (1984 page faults vs cpp's 540).
///
/// `MADV_POPULATE_WRITE` (Linux 5.14+) forces the kernel to fault
/// in *every* page of the range right now, honouring whichever
/// hugepage hint was previously applied to the VMA. The two
/// together turn a single allocation into:
///
///   1. Reserve VMA (mmap, no physical backing yet).
///   2. Mark it as huge-page-eligible (madvise HUGEPAGE).
///   3. Populate the entire range with 2 MiB pages (madvise
///      POPULATE_WRITE) — whatever the system can muster given
///      current memory fragmentation.
///
/// On pre-5.14 kernels `MADV_POPULATE_WRITE` returns `EINVAL`; we
/// silently fall through to the lazy path. The mapping remains
/// valid either way.
#[cfg(target_os = "linux")]
unsafe fn mmap_aligned(size: usize, _zeroed: bool) -> *mut c_void {
    // Round up to a multiple of 2 MiB so the entire region falls
    // inside huge-page boundaries. Slightly inflates the resident
    // footprint (worst case: +2 MiB per allocation) but lets the
    // kernel back the *whole* region with huge pages instead of a
    // mix of huge + 4 KiB at the tail.
    let aligned = (size + HUGE_THRESHOLD - 1) & !(HUGE_THRESHOLD - 1);
    let ptr = libc::mmap(
        std::ptr::null_mut(),
        aligned,
        libc::PROT_READ | libc::PROT_WRITE,
        libc::MAP_ANONYMOUS | libc::MAP_PRIVATE,
        -1,
        0,
    );
    if ptr == libc::MAP_FAILED {
        // Fall through to libc malloc on mmap failure (very rare —
        // typically only on address-space exhaustion).
        return libc::malloc(size) as *mut c_void;
    }
    // Step 1: mark the VMA as eligible for huge pages. Required
    // when `/sys/kernel/mm/transparent_hugepage/enabled=madvise` —
    // without it the kernel won't even consider promotion.
    let _ = libc::madvise(ptr, aligned, libc::MADV_HUGEPAGE);
    // Step 2: force eager population NOW. Combined with step 1 the
    // kernel materialises 2 MiB pages immediately, taking the
    // page-fault cost off the program's hot path. Pre-5.14 kernels
    // return EINVAL and we keep the lazy mapping — no harm.
    let _ = libc::madvise(ptr, aligned, libc::MADV_POPULATE_WRITE);
    ptr
}

/// Pair of [`__axle_runtime_huge_alloc`] for an explicit free path.
/// Codegen doesn't emit calls to this today (Axle's bench-style
/// programs leak heap arrays at exit), but the symbol is exposed so
/// a future drop-elaboration pass can wire it up without a runtime
/// API break. `size` must match the original allocation size — the
/// dispatch on huge-vs-libc depends on it.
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
        if size >= HUGE_THRESHOLD {
            let aligned = (size + HUGE_THRESHOLD - 1) & !(HUGE_THRESHOLD - 1);
            libc::munmap(ptr, aligned);
            return;
        }
    }
    let _ = size;
    libc::free(ptr);
}
