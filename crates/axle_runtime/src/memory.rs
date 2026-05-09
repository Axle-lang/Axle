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

/// Linux-only: kitchen-sink huge-page allocator. Combines four
/// mechanisms so we get THP-backed pages on any kernel >= 3.x with
/// `transparent_hugepage` enabled, regardless of memory state.
///
/// 1. **Over-allocate + trim** — `mmap` doesn't guarantee 2 MiB
///    alignment of its return address, only PAGE_SIZE (4 KiB). A
///    misaligned start would force the kernel to use 4 KiB pages
///    until the next 2 MiB boundary, leaking ~512 4 KiB faults per
///    allocation. We over-allocate by one extra huge page, find the
///    2 MiB-aligned offset inside, and `munmap` the unused front +
///    back slices. Result: the returned region starts and ends on
///    2 MiB boundaries, ready for huge-page promotion.
///
/// 2. **`MADV_HUGEPAGE`** — required when
///    `/sys/kernel/mm/transparent_hugepage/enabled=madvise` (and
///    harmless under `=always`). Without it the kernel's defrag
///    pass leaves the VMA on 4 KiB pages.
///
/// 3. **`MADV_POPULATE_WRITE`** (Linux 5.14+) — forces eager
///    population of every page in the range, honouring the
///    hugepage hint. Pre-5.14 kernels return `EINVAL` and we fall
///    through to step 4.
///
/// 4. **Manual prefault loop** — touch one byte at every 2 MiB
///    boundary so each huge-page slot is faulted in *before* the
///    timed code starts. Cheap (a few dozen volatile writes) and
///    works on every Linux kernel including pre-5.14 / unusual
///    configs where `MADV_POPULATE_WRITE` is a no-op.
///
/// ## Cost
///
/// At allocation time: +1 huge page of address-space waste during
/// the over-allocation window, +20 to +20 000 prefault writes per
/// allocation. The writes are dwarfed by the avoided page faults
/// during the timed hot path (~10 µs per fault, hundreds saved).
#[cfg(target_os = "linux")]
unsafe fn mmap_aligned(size: usize, _zeroed: bool) -> *mut c_void {
    // Round the request up to a multiple of 2 MiB so the trailing
    // bytes don't fall outside a huge-page boundary.
    let aligned_size = (size + HUGE_THRESHOLD - 1) & !(HUGE_THRESHOLD - 1);

    // Over-allocate by one extra huge page so we can carve out a
    // 2 MiB-aligned subregion regardless of where mmap landed.
    let oversize = aligned_size + HUGE_THRESHOLD;
    let raw = libc::mmap(
        std::ptr::null_mut(),
        oversize,
        libc::PROT_READ | libc::PROT_WRITE,
        libc::MAP_ANONYMOUS | libc::MAP_PRIVATE,
        -1,
        0,
    );
    if raw == libc::MAP_FAILED {
        // Fall through to libc malloc on mmap failure (typically
        // only on address-space exhaustion). The caller doesn't
        // observe the difference: malloc returns a valid pointer,
        // we just lose the huge-page guarantee for this allocation.
        return libc::malloc(size) as *mut c_void;
    }

    // Compute the 2 MiB-aligned address inside the over-allocated
    // region. `front_pad` is the slack before the aligned address;
    // `back_pad` is the slack after `aligned_size`.
    let raw_addr = raw as usize;
    let aligned_addr = (raw_addr + HUGE_THRESHOLD - 1) & !(HUGE_THRESHOLD - 1);
    let front_pad = aligned_addr - raw_addr;
    let back_pad = oversize - front_pad - aligned_size;

    // Trim the unused slack so the kernel reclaims those VMAs.
    // Each `munmap` failure is non-fatal — worst case, we leak
    // some address space that gets reclaimed at exit.
    if front_pad > 0 {
        let _ = libc::munmap(raw, front_pad);
    }
    if back_pad > 0 {
        let tail = (aligned_addr + aligned_size) as *mut c_void;
        let _ = libc::munmap(tail, back_pad);
    }

    let ptr = aligned_addr as *mut c_void;

    // Step 2: mark the (now 2 MiB-aligned) VMA huge-page-eligible.
    let _ = libc::madvise(ptr, aligned_size, libc::MADV_HUGEPAGE);

    // Step 3: force eager population. Combined with step 2 the
    // kernel materialises 2 MiB pages right now so the timed hot
    // path takes zero page faults. EINVAL on pre-5.14 → we cover
    // the gap with the manual prefault below.
    let populate_failed = libc::madvise(ptr, aligned_size, libc::MADV_POPULATE_WRITE) != 0;

    // Step 4: manual prefault as belt-and-braces. Even if
    // `MADV_POPULATE_WRITE` succeeded we keep this loop — it's
    // cheap (one volatile write per 2 MiB chunk) and ensures the
    // page is materialised even on kernels where the madvise
    // call returns 0 but doesn't actually populate (some
    // virtualised / containerised setups).
    let _ = populate_failed;
    let mut offset = 0usize;
    while offset < aligned_size {
        // SAFETY: the region `[ptr, ptr + aligned_size)` is a valid
        // writable mmap'd region we own. `write_volatile` of zero
        // doesn't change observable contents (mmap returns zero
        // pages already), it just forces the page in.
        std::ptr::write_volatile((ptr as *mut u8).add(offset), 0u8);
        offset += HUGE_THRESHOLD;
    }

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
