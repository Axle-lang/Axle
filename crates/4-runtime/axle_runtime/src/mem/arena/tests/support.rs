//! Fixtures shared by the arena test suites: a Rust transcription of the
//! inlined fast path, a pool-counts probe and a fresh-thread runner.
//!
//! The arena's bookkeeping is thread-local, so every test body runs on its own
//! thread (the pattern `mod.rs` uses) and leaves with `axle_arena_free_all`.
//! The transcription mirrors what codegen inlines, so the tests exercise the
//! cursor the compiler actually advances and not the per-chunk legacy one.

use core::ptr;
use std::thread;

use axle_common::limits::{ARENA_MARK_BIGS_SHIFT, ARENA_MARK_CHUNKS_SHIFT, ARENA_MARK_CURSOR_MASK};

use super::chunk::{align_up, ALIGN};
use super::state::with_state;
use super::{axle_arena_alloc_slow, axle_arena_reset_to_mark};

/// Cursor value a sentinel-initialised [`InlineArena`] starts with, so a test
/// can tell "written" from "left alone".
pub(super) const SENTINEL_CURSOR: i64 = 777;
/// End value a sentinel-initialised [`InlineArena`] starts with.
pub(super) const SENTINEL_END: i64 = 4242;
/// Count value a sentinel-initialised [`InlineArena`] starts with — negative,
/// so no real count equals it.
pub(super) const SENTINEL_COUNT: i64 = -1;
/// Base address a sentinel-initialised [`InlineArena`] starts with; never
/// dereferenced.
pub(super) const SENTINEL_BASE: usize = 0xDEAD_0000;

/// Run `body` on a fresh thread, so it sees an empty thread-local arena, and
/// propagate its assertion failures.
pub(super) fn on_fresh_thread(body: impl FnOnce() + Send + 'static) {
    thread::spawn(body)
        .join()
        .expect("the arena test thread ran to completion");
}

/// How many entries each table of the live arena holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PoolCounts {
    /// Chunks in use.
    pub(super) chunks: usize,
    /// Chunks parked for reuse.
    pub(super) freelist: usize,
    /// Over-chunk allocations.
    pub(super) bigs: usize,
}

/// Snapshot the live arena's three tables.
pub(super) fn pool_counts() -> PoolCounts {
    // SAFETY: a test body, no other borrow of the state is live.
    unsafe {
        with_state(|state| PoolCounts {
            chunks: state.chunks.len(),
            freelist: state.freelist.len(),
            bigs: state.big_allocs.len(),
        })
    }
}

/// The five thread-local globals codegen emits, as plain locals.
pub(super) struct InlineArena {
    /// `@axle_arena_cursor`.
    pub(super) cursor: i64,
    /// `@axle_arena_chunk_base`.
    pub(super) base: *mut u8,
    /// `@axle_arena_chunk_end`.
    pub(super) end: i64,
    /// `@axle_arena_chunks_len`.
    pub(super) chunks_len: i64,
    /// `@axle_arena_bigs_len`.
    pub(super) bigs_len: i64,
}

impl InlineArena {
    /// The empty arena codegen's globals start from.
    pub(super) fn new() -> Self {
        Self {
            cursor: 0,
            base: ptr::null_mut(),
            end: 0,
            chunks_len: 0,
            bigs_len: 0,
        }
    }

    /// Globals holding values no runtime call would produce, to prove which
    /// ones a call wrote.
    pub(super) fn with_sentinels() -> Self {
        Self {
            cursor: SENTINEL_CURSOR,
            base: SENTINEL_BASE as *mut u8,
            end: SENTINEL_END,
            chunks_len: SENTINEL_COUNT,
            bigs_len: SENTINEL_COUNT,
        }
    }

    /// The inlined bump: align, compare, store — or the slow path.
    pub(super) fn alloc(&mut self, size: usize) -> *mut u8 {
        let aligned = align_up(self.cursor as usize, ALIGN) as i64;
        let new_cursor = aligned + size as i64;
        if new_cursor <= self.end {
            self.cursor = new_cursor;
            // SAFETY: `new_cursor <= end` keeps `base + aligned` inside the chunk.
            return unsafe { self.base.add(aligned as usize) };
        }
        self.alloc_slow(size)
    }

    /// Enter the runtime slow path unconditionally.
    pub(super) fn alloc_slow(&mut self, size: usize) -> *mut u8 {
        // SAFETY: the five out-pointers address distinct live locals.
        unsafe {
            axle_arena_alloc_slow(
                size as u64,
                &mut self.cursor,
                &mut self.base,
                &mut self.end,
                &mut self.chunks_len,
                &mut self.bigs_len,
            )
        }
    }

    /// Allocate and answer the offset of the result inside the active chunk.
    /// Only meaningful for a request that is chunk-backed.
    pub(super) fn alloc_offset(&mut self, size: usize) -> usize {
        let p = self.alloc(size);
        p as usize - self.base as usize
    }

    /// Fill the active chunk to its last byte with one chunk-sized request.
    pub(super) fn alloc_whole_chunk(&mut self) -> *mut u8 {
        self.alloc(super::chunk::CHUNK_SIZE)
    }

    /// The inlined mark: counts and cursor packed with the layout the runtime
    /// unpacks.
    pub(super) fn mark(&self) -> u64 {
        ((self.chunks_len as u64) << ARENA_MARK_CHUNKS_SHIFT)
            | ((self.bigs_len as u64) << ARENA_MARK_BIGS_SHIFT)
            | ((self.cursor as u64) & ARENA_MARK_CURSOR_MASK)
    }

    /// The inlined rewind: a bare cursor store when no table grew since the
    /// mark, the runtime cold path otherwise.
    pub(super) fn rewind(&mut self, mark: u64) {
        let marked_chunks = (mark >> ARENA_MARK_CHUNKS_SHIFT) as i64;
        let marked_bigs = ((mark >> ARENA_MARK_BIGS_SHIFT) & 0xFFFF) as i64;
        if self.chunks_len == marked_chunks && self.bigs_len == marked_bigs {
            self.cursor = (mark & ARENA_MARK_CURSOR_MASK) as i64;
            return;
        }
        self.rewind_in_runtime(mark);
    }

    /// Enter the runtime rewind unconditionally, as codegen does on a count
    /// mismatch.
    pub(super) fn rewind_in_runtime(&mut self, mark: u64) {
        // SAFETY: the five out-pointers address distinct live locals.
        unsafe {
            axle_arena_reset_to_mark(
                mark,
                &mut self.cursor,
                &mut self.base,
                &mut self.end,
                &mut self.chunks_len,
                &mut self.bigs_len,
            )
        };
    }
}
