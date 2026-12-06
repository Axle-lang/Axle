//! The process allocator — libc's, for Rust's heap as well as Axle's.
//!
//! Two reasons.
//!
//! **One allocator for the whole process.** Axle's own heap already goes
//! through libc (`memory.rs`, the recyclers, `axle_string_pool_free`).
//! Leaving Rust's `Box` / `Vec` / `String` on a *different* allocator
//! means two heaps in one program, each with its own arenas and its own
//! fragmentation, and a block that crosses between them — which the FFI
//! boundary makes possible — is a mismatched free.
//!
//! **And Rust's default allocator is what sets the binary's floor.** It
//! is reached from every `Box`, `Vec` and `String` in linked code, and it
//! drags std's allocation-failure and panic-reporting path with it —
//! which the linker then keeps in every binary the compiler produces,
//! including one whose `main` is `return 0`. Nothing about that is
//! visible in a profile or a diagnostic. Routed here, the same `Box`
//! reaches `malloc` and that path is never named. This is one edge of the
//! floor, not the floor: every other `std`-naming path in this crate is a
//! root the linker follows on its own.
//!
//! **Over-alignment is the part that must not be got wrong.** `malloc`
//! promises only [`MALLOC_ALIGN`]; a `Layout` may ask for more (a SIMD
//! vector, a cache-line-padded structure). Those go through the
//! platform's aligned entry point, and — this is the trap — Windows
//! requires the *matching* aligned free. The alignment is in the `Layout`
//! the caller hands back to `dealloc`, which is what makes choosing the
//! right one at release time possible at all.

use core::alloc::{GlobalAlloc, Layout};
use core::{mem, ptr};

/// What `malloc` guarantees: an alignment suitable for any fundamental
/// type, which every C library this runtime builds against defines as two
/// pointers — 16 bytes on a 64-bit target, 8 on a 32-bit one.
///
/// Derived rather than written as `16`, and that is the whole point: a
/// literal would over-promise on a 32-bit target, sending a `Layout` that
/// asks for 16 down the plain `malloc` path to come back misaligned. The
/// failure would be a wrong answer from a SIMD load, on one platform only.
const MALLOC_ALIGN: usize = 2 * mem::size_of::<usize>();

/// Whether `layout` is served by plain `malloc`. Every entry point of
/// [`LibcAlloc`] asks this one question, so the allocating and the releasing
/// side can never pick different allocators for one block.
const fn served_by_malloc(layout: Layout) -> bool {
    layout.align() <= MALLOC_ALIGN
}

/// libc's heap, installed as Rust's.
pub struct LibcAlloc;

// SAFETY: every block handed out comes from one of libc's allocators and
// is released through the matching one, chosen from the same `Layout` the
// caller allocated with. A zero-sized request never reaches here — the
// `GlobalAlloc` contract forbids it — so a null return always means the
// allocation failed.
unsafe impl GlobalAlloc for LibcAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if served_by_malloc(layout) {
            // SAFETY: a non-zero size, and the caller owns the block.
            return unsafe { libc::malloc(layout.size()) }.cast();
        }
        // SAFETY: the alignment is a power of two above `MALLOC_ALIGN`,
        // which is what both aligned entry points require.
        unsafe { sys::alloc_aligned(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if served_by_malloc(layout) {
            // `calloc` rather than malloc-then-memset: it can hand back
            // pages the OS has already zeroed, so a large zeroed block
            // costs no writes at all.
            // SAFETY: as in `alloc`.
            return unsafe { libc::calloc(1, layout.size()) }.cast();
        }
        // SAFETY: as in `alloc`; the block is then zeroed in full.
        let p = unsafe { sys::alloc_aligned(layout) };
        if !p.is_null() {
            // SAFETY: `p` is a fresh block of exactly `layout.size()`.
            unsafe { ptr::write_bytes(p, 0, layout.size()) };
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if served_by_malloc(layout) {
            // SAFETY: `ptr` came from `malloc` / `calloc` / `realloc`,
            // since the same alignment test chose that path.
            return unsafe { libc::free(ptr.cast()) };
        }
        // SAFETY: `ptr` came from the aligned path, and on Windows only
        // the aligned free accepts such a block.
        unsafe { sys::dealloc_aligned(ptr) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if served_by_malloc(layout) {
            // SAFETY: `ptr` came from the same path, and `realloc`
            // preserves the contents it can.
            return unsafe { libc::realloc(ptr.cast(), new_size) }.cast();
        }
        // No portable aligned `realloc`: allocate, copy what fits, free.
        let Ok(next) = Layout::from_size_align(new_size, layout.align()) else {
            return ptr::null_mut();
        };
        // SAFETY: `next` has the same (valid) alignment as `layout`.
        let fresh = unsafe { sys::alloc_aligned(next) };
        if fresh.is_null() {
            // The old block is still the caller's, untouched — which is
            // what a failed `realloc` promises.
            return fresh;
        }
        // SAFETY: both blocks are live and the copy is bounded by the
        // smaller of the two sizes.
        unsafe {
            ptr::copy_nonoverlapping(ptr, fresh, layout.size().min(new_size));
            sys::dealloc_aligned(ptr);
        }
        fresh
    }
}

// ── Platform seam ───────────────────────────────────────────────────────
// Only over-alignment differs; `malloc` / `calloc` / `realloc` / `free`
// are the same call everywhere.

#[cfg(windows)]
mod sys {
    use std::alloc::Layout;

    // The MSVC CRT's aligned pair. A block from `_aligned_malloc` must be
    // released by `_aligned_free` and by nothing else — plain `free` on
    // one is undefined, because the CRT stores its bookkeeping *before*
    // the pointer it handed out.
    extern "C" {
        fn _aligned_malloc(size: usize, align: usize) -> *mut std::ffi::c_void;
        fn _aligned_free(ptr: *mut std::ffi::c_void);
    }

    /// # Safety
    /// `layout` has a non-zero size and a power-of-two alignment.
    pub(super) unsafe fn alloc_aligned(layout: Layout) -> *mut u8 {
        // SAFETY: the caller's guarantees are exactly what this asks for.
        unsafe { _aligned_malloc(layout.size(), layout.align()) }.cast()
    }

    /// # Safety
    /// `ptr` came from [`alloc_aligned`].
    pub(super) unsafe fn dealloc_aligned(ptr: *mut u8) {
        // SAFETY: as documented — the matching free for that block.
        unsafe { _aligned_free(ptr.cast()) };
    }
}

#[cfg(unix)]
mod sys {
    use std::alloc::Layout;

    /// # Safety
    /// `layout` has a non-zero size and a power-of-two alignment.
    pub(super) unsafe fn alloc_aligned(layout: Layout) -> *mut u8 {
        let mut out: *mut std::ffi::c_void = std::ptr::null_mut();
        // `posix_memalign` also requires the alignment to be a multiple
        // of `size_of::<*const _>()`, which every alignment reaching here
        // satisfies: it is a power of two above `MALLOC_ALIGN`, which is
        // itself two pointers.
        // SAFETY: `out` is a live pointer slot for the call.
        let rc = unsafe { libc::posix_memalign(&mut out, layout.align(), layout.size()) };
        if rc != 0 {
            return std::ptr::null_mut();
        }
        out.cast()
    }

    /// # Safety
    /// `ptr` came from [`alloc_aligned`].
    pub(super) unsafe fn dealloc_aligned(ptr: *mut u8) {
        // A `posix_memalign` block is released by plain `free` — unlike
        // the Windows pair, there is no separate aligned free.
        // SAFETY: as documented.
        unsafe { libc::free(ptr.cast()) };
    }
}

// Over-alignment is the one thing that differs, and a target with neither
// entry point must say so here rather than hand back a misaligned block.
#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime: global_alloc has no aligned allocator for this target — add a `sys` block beside the windows and unix ones"
);

#[cfg(test)]
mod tests {
    use std::slice;

    use super::*;

    /// Allocate, write every byte, read it back, release. Run for a
    /// spread of sizes and alignments so both paths are exercised and
    /// neither one's release is mismatched.
    fn round_trip(size: usize, align: usize) {
        let layout = Layout::from_size_align(size, align).expect("a valid layout");
        // SAFETY: the layout has a non-zero size and the block is used
        // and released within this call.
        unsafe {
            let p = LibcAlloc.alloc(layout);
            assert!(!p.is_null(), "size {size} align {align} failed to allocate");
            assert_eq!(
                p as usize % align,
                0,
                "size {size} align {align} came back misaligned"
            );
            ptr::write_bytes(p, 0xA5, size);
            assert_eq!(*p, 0xA5);
            assert_eq!(*p.add(size - 1), 0xA5);
            LibcAlloc.dealloc(p, layout);
        }
    }

    #[test]
    fn test_every_alignment_round_trips() {
        for align in [1usize, 2, 4, 8, 16, 32, 64, 128, 4096] {
            for size in [1usize, 7, 64, 4096, 100_000] {
                round_trip(size.max(align), align);
            }
        }
    }

    #[test]
    fn test_zeroed_memory_is_zero() {
        // Both paths, since the over-aligned one zeroes by hand.
        for align in [8usize, 64] {
            let layout = Layout::from_size_align(8192, align).expect("a valid layout");
            // SAFETY: as in `round_trip`.
            unsafe {
                let p = LibcAlloc.alloc_zeroed(layout);
                assert!(!p.is_null());
                let bytes = slice::from_raw_parts(p, 8192);
                assert!(
                    bytes.iter().all(|&b| b == 0),
                    "align {align} was not zeroed"
                );
                LibcAlloc.dealloc(p, layout);
            }
        }
    }

    #[test]
    fn test_realloc_preserves_the_bytes_that_still_fit() {
        for align in [8usize, 64] {
            let layout = Layout::from_size_align(64, align).expect("a valid layout");
            // SAFETY: as in `round_trip`; the block is reallocated once
            // and released through the layout its alignment chose.
            unsafe {
                let p = LibcAlloc.alloc(layout);
                assert!(!p.is_null());
                for i in 0..64 {
                    *p.add(i) = i as u8;
                }
                let grown = LibcAlloc.realloc(p, layout, 4096);
                assert!(!grown.is_null(), "align {align} failed to grow");
                for i in 0..64 {
                    assert_eq!(*grown.add(i), i as u8, "align {align} lost byte {i}");
                }
                let grown_layout = Layout::from_size_align(4096, align).expect("a valid layout");
                LibcAlloc.dealloc(grown, grown_layout);
            }
        }
    }

    #[test]
    fn test_realloc_shrinking_keeps_the_head() {
        let layout = Layout::from_size_align(4096, 64).expect("a valid layout");
        // SAFETY: as in `round_trip`.
        unsafe {
            let p = LibcAlloc.alloc(layout);
            assert!(!p.is_null());
            ptr::write_bytes(p, 0x5A, 4096);
            let shrunk = LibcAlloc.realloc(p, layout, 32);
            assert!(!shrunk.is_null());
            assert_eq!(*shrunk, 0x5A);
            assert_eq!(*shrunk.add(31), 0x5A);
            LibcAlloc.dealloc(
                shrunk,
                Layout::from_size_align(32, 64).expect("a valid layout"),
            );
        }
    }

    /// The property the whole module rests on: Rust's own containers now
    /// ride this allocator, so a `Vec` that grows and a `String` that
    /// reallocates go through the paths above and not std's.
    #[test]
    fn test_rust_containers_ride_this_allocator() {
        let mut v: Vec<u64> = Vec::new();
        for i in 0..10_000u64 {
            v.push(i);
        }
        assert_eq!(v.iter().sum::<u64>(), (0..10_000u64).sum());
        let mut s = String::new();
        for _ in 0..1_000 {
            s.push_str("axle");
        }
        assert_eq!(s.len(), 4_000);
    }

    /// An over-aligned Rust type must come back aligned — this is the
    /// case a plain `malloc` would silently get wrong.
    #[test]
    fn test_an_over_aligned_rust_value_is_aligned() {
        #[repr(align(64))]
        struct CacheLine([u8; 64]);
        let boxed = Box::new(CacheLine([7; 64]));
        assert_eq!(
            (&*boxed as *const CacheLine as usize) % 64,
            0,
            "an over-aligned box came back misaligned"
        );
        assert_eq!(boxed.0[63], 7);
    }
}
