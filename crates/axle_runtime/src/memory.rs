//! Heap-allocation hints for the codegen-emitted `malloc` / `calloc`
//! call sites.
//!
//! The intensive-bench profile on Linux i9 showed ~3.7× more minor
//! page faults than an equivalent C++ build — the bench wall-clock
//! gap was almost entirely accounted for by the missing Transparent
//! Huge Pages (THP) promotion that glibc malloc auto-applies for
//! large arenas but axle's plain `libc::malloc` call does not.
//!
//! Codegen emits a call to [`__axle_runtime_hint_huge`] right after
//! every `malloc(N)` / `calloc(n, s)` whose product is ≥ 2 MiB
//! (`HINT_HUGE_PAGES_MIN_BYTES`). On Linux the hint promotes the
//! region to 2 MiB huge pages, cutting the page-fault count from
//! ~`N/4096` to ~`N/(2*1024*1024)`. On other kernels and on
//! non-Unix targets the function is a no-op so codegen can emit it
//! unconditionally.
//!
//! ## Why a runtime function instead of an inline `madvise` call
//!
//! `madvise` doesn't exist on Windows; the symbol would fail to
//! resolve at link time. Routing through the Rust runtime lets us
//! `cfg`-gate the syscall per target and keep the LLVM IR portable.
//! The single-call overhead is dwarfed by the page-fault savings —
//! one extra `call` instruction per array allocation, vs. ~10 µs
//! per avoided page fault on a 40 MiB array (~5 000 faults saved →
//! ~50 ms wall-clock).

use std::os::raw::c_void;

/// Hint the kernel that the region `[ptr, ptr + size)` benefits from
/// being backed by Transparent Huge Pages.
///
/// # Safety
///
/// Codegen guarantees `ptr` was returned by an immediately-preceding
/// `malloc` / `calloc` call (so the region is a valid contiguous
/// heap allocation of `size` bytes) and that no other thread has
/// observed `ptr` yet. The function performs at most one
/// `madvise(2)` syscall and never accesses the region's contents.
#[no_mangle]
pub unsafe extern "C" fn __axle_runtime_hint_huge(ptr: *mut c_void, size: usize) {
    // Skip below the 2 MiB threshold: the kernel won't promote
    // anything smaller and the syscall would be pure overhead.
    // Keep the constant in sync with
    // `axle_common::abi::symbol::HINT_HUGE_PAGES_MIN_BYTES` —
    // codegen already filters on its side, but the runtime guard
    // keeps callers from misusing the export.
    if ptr.is_null() || size < 2 * 1024 * 1024 {
        return;
    }

    #[cfg(target_os = "linux")]
    {
        // SAFETY: `ptr` is a non-null heap pointer from
        // malloc/calloc with at least `size` bytes addressable;
        // `MADV_HUGEPAGE` only modifies kernel hint metadata, the
        // region's contents stay intact even on EINVAL.
        // Return value ignored — failure (unsupported kernel,
        // misaligned region, …) just means we keep 4 KiB pages,
        // which is a perf miss but never a correctness issue.
        let _ = libc::madvise(ptr, size, libc::MADV_HUGEPAGE);
    }

    // Other targets (Windows, macOS, FreeBSD, …) — no equivalent
    // hint mechanism is exposed through libc today. macOS has
    // VM_MEMORY_REALLOC + Mach hints but they require Mach VM
    // syscalls outside libc. Leave as a no-op; the original page
    // faults will still happen but the IR stays portable.
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (ptr, size);
    }
}
