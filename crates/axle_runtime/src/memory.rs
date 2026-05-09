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
/// `madvise(MADV_HUGEPAGE)` hint. `_zeroed` is a no-op flag — mmap
/// always returns zero pages — but kept on the signature so the
/// calling convention parallels `malloc` vs `calloc`.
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
    // Eager THP hint — applied immediately so first-touch faults
    // produce 2 MiB pages instead of 4 KiB. Failure (kernel without
    // THP, EINVAL on misaligned input) is non-fatal: we keep the
    // base mmap region with 4 KiB pages.
    let _ = libc::madvise(ptr, aligned, libc::MADV_HUGEPAGE);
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
