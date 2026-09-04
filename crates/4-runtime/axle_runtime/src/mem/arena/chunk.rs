//! One arena chunk: the fixed-size block the bump allocator hands slices of.
//!
//! # Pipeline role
//!
//! The unit everything above this file counts in. [`super`] holds the live
//! stack and the freelist of these, advances a cursor inside the last one, and
//! pops them back on a rewind. How a chunk is obtained and released is
//! entirely this file's business, and nothing outside it needs to know.
//!
//! # Entry / exit invariants
//!
//! Entry: nothing. Exit: [`ArenaChunk::new`] answers a block of exactly
//! [`CHUNK_SIZE`] bytes at [`ALIGN`] alignment, or `None` when the system
//! allocator refuses — the arena's one out-of-memory edge, reported rather
//! than aborted, because the caller can still raise. A chunk releases its
//! block in its own `Drop`, so one dropped anywhere gives its bytes back.

use std::alloc::{alloc, dealloc, Layout};

/// Size of a single arena chunk in bytes (64 KiB).
pub(super) const CHUNK_SIZE: usize = 64 * 1024;
/// Alignment used for every arena allocation. **Must stay in lock-
/// step with `axle_common::abi::symbol::ARENA_ALIGN`** — codegen
/// emits the mask `~(ARENA_ALIGN - 1)` directly in the inlined
/// fast-path, so a divergence would corrupt every allocation.
/// The pairing is checked at unit-test time (see `tests::abi_align_matches`)
/// rather than via a const-assert because `axle_runtime` only has
/// `axle_common` as a build-dependency — we do not want to pull it
/// in as a runtime dependency just to evaluate one constant.
pub(super) const ALIGN: usize = 16;

/// Maximum number of chunks the per-thread freelist retains across
/// `axle_arena_reset` calls. A pathological `arena Foo(); reset(); …`
/// loop would otherwise grow the freelist indefinitely (1000 cycles
/// → 64 MB per thread). Beyond the cap we drop the chunk's backing
/// alloc rather than pool it. 8 × 64 KiB = 512 KiB resident upper
/// bound per thread, plenty for the realistic arena-heavy workloads.
pub(super) const MAX_FREELIST_CHUNKS: usize = 8;

// ── Chunk ────────────────────────────────────────────────────────────────────

pub(super) struct ArenaChunk {
    /// Pointer to the start of the backing allocation.
    pub(super) ptr: *mut u8,
    /// Allocation layout so we can free correctly.
    layout: Layout,
    /// Bump cursor used by the **legacy** [`axle_arena_allocate`]
    /// entry point. The inlined-fast-path callers do not touch
    /// this field — they track their own cursor in the codegen-
    /// emitted `@axle_arena_cursor` LLVM thread-local global.
    /// Storing one per chunk lets the legacy path reuse a chunk
    /// across many small allocations instead of burning one
    /// chunk per call (which would alias every returned pointer
    /// at offset zero).
    pub(super) legacy_cursor: usize,
}

// Validated at compile time: CHUNK_SIZE and ALIGN are both non-zero
// powers of two, so the chunk layout is statically valid — editing
// either to an invalid value fails the build instead of panicking at
// runtime. Both are local constants (the runtime takes only
// `axle_common` as a build-dependency, not a runtime one); ALIGN is
// kept in lock-step with `axle_common::abi::symbol::ARENA_ALIGN` by
// `tests::abi_align_matches`.
const CHUNK_LAYOUT: Layout = match Layout::from_size_align(CHUNK_SIZE, ALIGN) {
    Ok(l) => l,
    Err(_) => panic!("arena chunk layout is statically invalid"),
};

impl ArenaChunk {
    /// Allocate a fresh 64 KiB chunk. Returns `None` on OOM.
    ///
    /// Leaf by construction: it never raises an exception, so it cannot
    /// re-enter the FFI surface while a `&mut ArenaState` borrow is held.
    /// The `IllegalStateException` for OOM is raised by the FFI entry
    /// point *after* the `with_state` closure returns (see
    /// [`axle_arena_alloc_slow`] / [`axle_arena_allocate`]), mirroring the
    /// `big_alloc` structure.
    pub(super) fn new() -> Option<Self> {
        let layout = CHUNK_LAYOUT;
        // SAFETY: layout is non-zero and well-aligned (const-checked above).
        let ptr = unsafe { alloc(layout) };
        if ptr.is_null() {
            return None;
        }
        Some(Self {
            ptr,
            layout,
            legacy_cursor: 0,
        })
    }

    /// Bump-allocate `size` bytes from this chunk using the
    /// legacy per-chunk cursor. Returns `None` if the chunk does
    /// not have room.
    pub(super) fn legacy_try_alloc(&mut self, size: usize) -> Option<*mut u8> {
        let aligned = align_up(self.legacy_cursor, ALIGN);
        // Use checked arithmetic so a wrap (theoretically possible on
        // 32-bit targets if the caller smuggles a `size` close to
        // `usize::MAX`) cannot silently return a pointer into an
        // overflow-sized slot. `axle_arena_allocate` bypasses the chunk
        // path when `size > CHUNK_SIZE` so the practical guard is
        // belt-and-braces against future regressions.
        let end = aligned.checked_add(size)?;
        if end > CHUNK_SIZE {
            return None;
        }
        // SAFETY: `aligned + size <= CHUNK_SIZE`, so the pointer
        // stays inside the chunk's allocation.
        let slot = unsafe { self.ptr.add(aligned) };
        self.legacy_cursor = end;
        Some(slot)
    }

    /// Reset the legacy cursor so the chunk can be reused.
    pub(super) fn reset_legacy_cursor(&mut self) {
        self.legacy_cursor = 0;
    }
}

impl Drop for ArenaChunk {
    fn drop(&mut self) {
        // SAFETY: `ptr` + `layout` are the exact pair from `alloc` in `new()`.
        unsafe { dealloc(self.ptr, self.layout) }
    }
}

#[inline]
pub(super) fn align_up(offset: usize, align: usize) -> usize {
    // Plain `+`, not `saturating_add`: every call site keeps `offset`
    // bounded by `CHUNK_SIZE` (65536) before it reaches here —
    // `legacy_try_alloc` only stores a post-check `end <= CHUNK_SIZE`
    // into `legacy_cursor`, and `axle_arena_reset_to_mark` rejects any
    // mark whose cursor field exceeds `CHUNK_SIZE` before writing it
    // back into `legacy_cursor`. `offset + (align - 1)` therefore stays
    // orders of magnitude below `usize::MAX` on every target width.
    (offset + (align - 1)) & !(align - 1)
}
