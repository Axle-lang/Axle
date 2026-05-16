//! Thread-local bump allocator for arena-scoped objects.
//!
//! # Design
//!
//! Each thread owns a pool of fixed-size chunks (64 KiB each).  Allocation
//! bumps a pointer within the active chunk; when a chunk fills up the next
//! one is taken from the freelist (or freshly mapped).  `axle_arena_reset`
//! returns all in-use chunks to the freelist **without unmapping them**, so
//! the backing memory is reused across request/frame boundaries.
//!
//! Objects larger than `CHUNK_SIZE` are handled by a plain `alloc`; they are
//! tracked in a side-vec so `arena_reset` can free them too.
//!
//! # Safety
//!
//! All unsafe blocks operate on memory that was allocated through
//! `std::alloc::{alloc, dealloc}` with the corresponding `Layout`.  Pointer
//! arithmetic stays within the bounds of each chunk's allocation.

use std::alloc::{alloc, dealloc, Layout};
use std::cell::RefCell;
use std::ptr;

/// Size of a single arena chunk in bytes (64 KiB).
const CHUNK_SIZE: usize = 64 * 1024;
/// Alignment used for every arena allocation.
const ALIGN: usize = 16;

// ── Chunk ────────────────────────────────────────────────────────────────────

struct ArenaChunk {
    /// Pointer to the start of the backing allocation.
    ptr: *mut u8,
    /// Allocation layout so we can free correctly.
    layout: Layout,
    /// Bump cursor — byte offset into the allocation of the next free slot.
    cursor: usize,
}

impl ArenaChunk {
    fn new() -> Self {
        let layout = Layout::from_size_align(CHUNK_SIZE, ALIGN).expect("chunk layout is valid");
        // SAFETY: layout is non-zero and well-aligned.
        let ptr = unsafe { alloc(layout) };
        assert!(!ptr.is_null(), "arena: out of memory allocating chunk");
        Self {
            ptr,
            layout,
            cursor: 0,
        }
    }

    fn try_alloc(&mut self, size: usize) -> Option<*mut u8> {
        let aligned = align_up(self.cursor, ALIGN);
        if aligned + size > CHUNK_SIZE {
            return None;
        }
        // SAFETY: `aligned` is within the chunk bounds.
        let slot = unsafe { self.ptr.add(aligned) };
        self.cursor = aligned + size;
        Some(slot)
    }

    fn reset(&mut self) {
        self.cursor = 0;
    }
}

impl Drop for ArenaChunk {
    fn drop(&mut self) {
        // SAFETY: `ptr` + `layout` are the exact pair from `alloc` in `new()`.
        unsafe { dealloc(self.ptr, self.layout) }
    }
}

// ── State ─────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct ArenaState {
    /// Chunks currently in use (active chunk last).
    chunks: Vec<ArenaChunk>,
    /// Chunks that were reset and are ready for reuse.
    freelist: Vec<ArenaChunk>,
    /// "Big" allocations (size > CHUNK_SIZE) tracked for arena_reset.
    big_allocs: Vec<(*mut u8, Layout)>,
}

thread_local! {
    static ARENA: RefCell<ArenaState> = RefCell::new(ArenaState::default());
}

// ── Public FFI ────────────────────────────────────────────────────────────────

/// Allocate `size` bytes from the thread-local arena.
///
/// Returns a 16-byte-aligned pointer.  Returns null if `size == 0`.
/// Objects larger than `CHUNK_SIZE` fall back to a direct `alloc` and are
/// tracked for deallocation on the next `axle_arena_reset`.
#[no_mangle]
pub extern "C" fn axle_arena_allocate(size: usize) -> *mut u8 {
    if size == 0 {
        return ptr::null_mut();
    }
    if size > CHUNK_SIZE {
        return big_alloc(size);
    }

    ARENA.with(|cell| {
        let mut state = cell.borrow_mut();

        // Ensure there is at least one chunk.
        if state.chunks.is_empty() {
            let chunk = state.freelist.pop().unwrap_or_else(ArenaChunk::new);
            state.chunks.push(chunk);
        }

        // Try the active (last) chunk.
        let last = state.chunks.len() - 1;
        if let Some(p) = state.chunks[last].try_alloc(size) {
            return p;
        }

        // Active chunk full — get the next one.
        let chunk = state.freelist.pop().unwrap_or_else(ArenaChunk::new);
        state.chunks.push(chunk);
        let last = state.chunks.len() - 1;
        state.chunks[last]
            .try_alloc(size)
            .expect("fresh chunk must accommodate one allocation")
    })
}

/// Reset the arena, returning all chunks to the freelist.
///
/// All previously-returned pointers become dangling after this call.
/// The caller (Axle runtime) is responsible for ensuring no live
/// references exist before invoking this function.
#[no_mangle]
pub extern "C" fn axle_arena_reset() {
    ARENA.with(|cell| {
        let mut state = cell.borrow_mut();
        while let Some(mut chunk) = state.chunks.pop() {
            chunk.reset();
            state.freelist.push(chunk);
        }
        // Free big allocations.
        for (ptr, layout) in state.big_allocs.drain(..) {
            // SAFETY: ptr + layout were produced by `alloc` in `big_alloc`.
            unsafe { dealloc(ptr, layout) }
        }
    });
}

/// Tear down the thread-local arena entirely: deallocate every
/// in-use chunk, every freelist chunk, and every outstanding big
/// allocation. Intended for end-of-thread / end-of-program teardown
/// when chunk reuse is no longer valuable. After this call the next
/// `axle_arena_allocate` will start fresh.
///
/// Drop is also wired on `ArenaState` for implicit
/// thread-termination cleanup; this entry point is exposed for
/// callers that want a deterministic release before that point
/// (test harnesses, long-lived workers that go idle).
#[no_mangle]
pub extern "C" fn axle_arena_free_all() {
    ARENA.with(|cell| {
        let mut state = cell.borrow_mut();
        // Big allocations first — they own their own backing memory
        // and don't depend on the chunk pool.
        for (ptr, layout) in state.big_allocs.drain(..) {
            // SAFETY: pair produced by `alloc` in `big_alloc`.
            unsafe { dealloc(ptr, layout) }
        }
        // Dropping the chunks runs `ArenaChunk::drop`, which calls
        // `dealloc(ptr, layout)` for each one — releasing the OS
        // pages, not just recycling them.
        state.chunks.clear();
        state.freelist.clear();
    });
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn big_alloc(size: usize) -> *mut u8 {
    let layout = Layout::from_size_align(size, ALIGN).expect("big_alloc layout");
    // SAFETY: layout is non-zero.
    let ptr = unsafe { alloc(layout) };
    assert!(
        !ptr.is_null(),
        "arena: out of memory (big alloc {size} bytes)"
    );
    ARENA.with(|cell| cell.borrow_mut().big_allocs.push((ptr, layout)));
    ptr
}

#[inline]
fn align_up(offset: usize, align: usize) -> usize {
    (offset + align - 1) & !(align - 1)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocate_and_reset_basic() {
        let p1 = axle_arena_allocate(64);
        assert!(!p1.is_null());
        // SAFETY: we just allocated 64 bytes.
        unsafe { p1.write_bytes(0xAB, 64) };

        let p2 = axle_arena_allocate(128);
        assert!(!p2.is_null());
        assert_ne!(p1, p2);

        axle_arena_reset();

        // After reset the allocator must still work.
        let p3 = axle_arena_allocate(64);
        assert!(!p3.is_null());
        axle_arena_reset();
    }

    #[test]
    fn zero_size_returns_null() {
        assert!(axle_arena_allocate(0).is_null());
    }

    #[test]
    fn big_alloc_works() {
        let size = CHUNK_SIZE + 1;
        let p = axle_arena_allocate(size);
        assert!(!p.is_null());
        axle_arena_reset(); // must free without leaking
    }

    #[test]
    fn alignment_is_respected() {
        for _ in 0..16 {
            let p = axle_arena_allocate(1);
            assert_eq!(
                p as usize % ALIGN,
                0,
                "allocation must be {ALIGN}-byte aligned"
            );
        }
        axle_arena_reset();
    }

    #[test]
    fn fills_multiple_chunks() {
        // Allocate enough to spill across chunk boundaries.
        let allocs_per_chunk = CHUNK_SIZE / ALIGN;
        for _ in 0..allocs_per_chunk * 3 {
            let p = axle_arena_allocate(ALIGN);
            assert!(!p.is_null());
        }
        axle_arena_reset();
    }

    #[test]
    fn free_all_releases_chunks_and_big_allocs() {
        // Run on its own thread so the thread-local pool is empty
        // at entry and nothing from previous tests carries over.
        std::thread::spawn(|| {
            let small = axle_arena_allocate(64);
            assert!(!small.is_null());
            let big = axle_arena_allocate(CHUNK_SIZE + 1);
            assert!(!big.is_null());

            axle_arena_reset(); // chunks → freelist, big freed
            axle_arena_free_all(); // freelist released, no leak

            // After free_all, the pool is empty but still functional:
            // the next allocate must succeed by allocating a fresh
            // chunk, not by reusing the (now-released) freelist.
            let after = axle_arena_allocate(64);
            assert!(!after.is_null());
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }
}
