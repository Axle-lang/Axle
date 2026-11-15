//! Chunks: the unit's own contract, chaining, the capped freelist, reuse order
//! after a rewind, and the whole-pool entry points.
//!
//! Rewind order, which the reuse tests rely on: `reset_to_mark` pops the
//! newest chunk first and pushes it onto the freelist while the freelist holds
//! fewer than `MAX_FREELIST_CHUNKS`; the slow path pops the freelist from the
//! back. So the **newest** chunks are retained, and they come back oldest-of-
//! the-retained first.

use std::ptr;

use super::chunk::{align_up, ArenaChunk, ALIGN, CHUNK_SIZE, MAX_FREELIST_CHUNKS};
use super::tests_support::{on_fresh_thread, pool_counts, InlineArena, PoolCounts};
use super::{
    axle_arena_allocate, axle_arena_free_all, axle_arena_reset, axle_arena_reset_to_mark,
};

/// More chunks than the freelist may keep.
const OVER_CAP_CHUNKS: usize = MAX_FREELIST_CHUNKS + 2;
/// A small legacy request.
const SMALL: usize = 64;
/// A mark that predates every allocation: no chunks, no bigs, cursor 0.
const EMPTY_MARK: u64 = 0;

/// Fill `count` whole chunks and answer each one's base address, oldest first.
fn chain_chunks(arena: &mut InlineArena, count: usize) -> Vec<usize> {
    (0..count)
        .map(|_| arena.alloc_whole_chunk() as usize)
        .collect()
}

/// Round-up table: 0->0, 1->16, 16->16, 17->32, 65 535->65 536.
#[test]
fn test_chunks_align_up_rounds_to_the_next_boundary() {
    assert_eq!(align_up(0, ALIGN), 0);
    assert_eq!(align_up(1, ALIGN), ALIGN);
    assert_eq!(align_up(ALIGN, ALIGN), ALIGN);
    assert_eq!(align_up(ALIGN + 1, ALIGN), 2 * ALIGN);
    assert_eq!(align_up(CHUNK_SIZE - 1, ALIGN), CHUNK_SIZE);
}

/// A fresh chunk is 16-aligned and its legacy cursor starts at zero.
#[test]
fn test_chunks_new_chunk_is_aligned_with_a_zero_legacy_cursor() {
    let chunk = ArenaChunk::new().expect("the system allocator serves one chunk");
    assert_eq!(chunk.ptr as usize % ALIGN, 0);
    assert_eq!(chunk.legacy_cursor, 0);
}

/// The legacy cursor fills to exactly `CHUNK_SIZE`, then refuses even 1 byte;
/// resetting it makes the whole chunk available again.
#[test]
fn test_chunks_legacy_try_alloc_fills_exactly_then_refuses_until_reset() {
    let mut chunk = ArenaChunk::new().expect("one chunk");
    assert_eq!(chunk.legacy_try_alloc(CHUNK_SIZE), Some(chunk.ptr));
    assert_eq!(chunk.legacy_cursor, CHUNK_SIZE);
    assert_eq!(chunk.legacy_try_alloc(1), None);
    chunk.reset_legacy_cursor();
    assert_eq!(chunk.legacy_try_alloc(1), Some(chunk.ptr));
}

/// A request that would overflow `usize` is refused by the checked add, with
/// the cursor untouched at 1.
#[test]
fn test_chunks_legacy_try_alloc_refuses_a_wrapping_size() {
    let mut chunk = ArenaChunk::new().expect("one chunk");
    assert!(chunk.legacy_try_alloc(1).is_some());
    assert_eq!(chunk.legacy_try_alloc(usize::MAX), None);
    assert_eq!(chunk.legacy_cursor, 1);
}

/// Three chunks, rewind to the empty mark: all three are parked, and the
/// outputs describe the empty arena (cursor 0, null base, end 0, counts 0).
#[test]
fn test_chunks_rewind_to_start_parks_every_popped_chunk_on_the_freelist() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        chain_chunks(&mut arena, 3);
        arena.rewind(EMPTY_MARK);
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 0,
                freelist: 3,
                bigs: 0
            }
        );
        assert_eq!((arena.chunks_len, arena.bigs_len), (0, 0));
        assert_eq!(arena.cursor, 0);
        assert!(arena.base.is_null());
        assert_eq!(arena.end, 0);
        axle_arena_free_all();
    });
}

/// Exactly `MAX_FREELIST_CHUNKS` chunks all fit: freelist 8, none released.
#[test]
fn test_chunks_rewind_of_exactly_the_cap_retains_every_chunk() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        chain_chunks(&mut arena, MAX_FREELIST_CHUNKS);
        arena.rewind(EMPTY_MARK);
        assert_eq!(pool_counts().freelist, MAX_FREELIST_CHUNKS);
        assert_eq!(pool_counts().chunks, 0);
        axle_arena_free_all();
    });
}

/// 10 chunks, cap 8: the freelist stops at 8 and the other two are released
/// (they are neither in use nor parked).
#[test]
fn test_chunks_rewind_beyond_the_cap_releases_the_surplus() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        chain_chunks(&mut arena, OVER_CAP_CHUNKS);
        arena.rewind(EMPTY_MARK);
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 0,
                freelist: MAX_FREELIST_CHUNKS,
                bigs: 0
            }
        );
        axle_arena_free_all();
    });
}

/// Three chunks b1..b3 rewound to start: pops give c3, c2, c1 onto the
/// freelist, the slow path pops c1 first — so re-chaining yields b1, b2, b3.
#[test]
fn test_chunks_reuse_after_rewind_hands_back_the_same_chunks_in_order() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let first_round = chain_chunks(&mut arena, 3);
        arena.rewind(EMPTY_MARK);
        let second_round = chain_chunks(&mut arena, 3);
        assert_eq!(second_round, first_round);
        assert_eq!(pool_counts().freelist, 0, "the freelist was drained");
        axle_arena_free_all();
    });
}

/// 10 chunks b1..b10: the freelist keeps c10..c3 (the newest eight), so
/// re-chaining yields b3..b10, then a fresh ninth chunk once it is empty.
#[test]
fn test_chunks_capped_reuse_returns_the_newest_retained_chunks() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let first_round = chain_chunks(&mut arena, OVER_CAP_CHUNKS);
        arena.rewind(EMPTY_MARK);
        let second_round = chain_chunks(&mut arena, MAX_FREELIST_CHUNKS);
        assert_eq!(second_round, first_round[2..].to_vec());
        assert_eq!(pool_counts().freelist, 0);
        arena.alloc_whole_chunk();
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: MAX_FREELIST_CHUNKS + 1,
                freelist: 0,
                bigs: 0
            }
        );
        axle_arena_free_all();
    });
}

/// A mark over two chunks keeps both on rewind: the two later chunks go to the
/// freelist; the outputs name chunk two (counts 2, base b2, end CHUNK_SIZE,
/// cursor 65 536).
#[test]
fn test_chunks_rewind_to_a_mark_keeps_the_chunks_below_it() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let bases = chain_chunks(&mut arena, 2);
        let mark = arena.mark();
        chain_chunks(&mut arena, 2);
        arena.rewind(mark);
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 2,
                freelist: 2,
                bigs: 0
            }
        );
        assert_eq!(arena.chunks_len, 2);
        assert_eq!(arena.base as usize, bases[1]);
        assert_eq!(arena.end, CHUNK_SIZE as i64);
        assert_eq!(arena.cursor, CHUNK_SIZE as i64);
        axle_arena_free_all();
    });
}

/// A recycled chunk serves from offset zero again: the slow path resets the
/// cursor, so 40 bytes land at offset 0 of the very same block.
#[test]
fn test_chunks_recycled_chunk_serves_from_offset_zero_again() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let first = arena.alloc_whole_chunk();
        arena.rewind(EMPTY_MARK);
        let again = arena.alloc(40);
        assert_eq!(again, first);
        assert_eq!(arena.cursor, 40);
        axle_arena_free_all();
    });
}

/// `reset_to_mark` clears the legacy cursor of every chunk it parks: after a
/// 64-byte legacy allocation (legacy cursor 64) and a rewind to start, the next
/// legacy allocation is at offset 0 of the same chunk.
#[test]
fn test_chunks_rewind_resets_the_legacy_cursor_of_parked_chunks() {
    on_fresh_thread(|| {
        let first = axle_arena_allocate(SMALL);
        let second = axle_arena_allocate(SMALL);
        assert_eq!(second as usize - first as usize, SMALL);
        // SAFETY: all out-pointers are null, which the entry point accepts.
        unsafe {
            axle_arena_reset_to_mark(
                EMPTY_MARK,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        assert_eq!(pool_counts().freelist, 1);
        assert_eq!(axle_arena_allocate(SMALL), first);
        axle_arena_free_all();
    });
}

/// The whole-pool reset parks chunks under the same cap and zeroes the three
/// globals it is handed.
#[test]
fn test_chunks_whole_pool_reset_caps_the_freelist_and_zeroes_the_globals() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        chain_chunks(&mut arena, OVER_CAP_CHUNKS);
        // SAFETY: three distinct live locals.
        unsafe { axle_arena_reset(&mut arena.cursor, &mut arena.base, &mut arena.end) };
        assert_eq!(arena.cursor, 0);
        assert!(arena.base.is_null());
        assert_eq!(arena.end, 0);
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 0,
                freelist: MAX_FREELIST_CHUNKS,
                bigs: 0
            }
        );
        axle_arena_free_all();
    });
}

/// The whole-pool reset frees both bigs but keeps the chunk pooled: (0, 1, 0).
#[test]
fn test_chunks_whole_pool_reset_releases_bigs_and_pools_the_chunk() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        arena.alloc(CHUNK_SIZE + 1);
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!(pool_counts().bigs, 2);
        // SAFETY: null outputs are accepted.
        unsafe { axle_arena_reset(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 0,
                freelist: 1,
                bigs: 0
            }
        );
        axle_arena_free_all();
    });
}

/// One chunk in use, one parked, one big: `free_all` empties every table.
#[test]
fn test_chunks_free_all_empties_every_table() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        chain_chunks(&mut arena, 1);
        let mark = arena.mark();
        chain_chunks(&mut arena, 1);
        arena.rewind(mark);
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 1,
                freelist: 1,
                bigs: 1
            }
        );
        axle_arena_free_all();
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 0,
                freelist: 0,
                bigs: 0
            }
        );
    });
}

/// After `free_all` the arena is a fresh pool: a legacy allocation builds one
/// chunk and nothing is parked; a second `free_all` is harmless.
#[test]
fn test_chunks_allocation_after_free_all_builds_a_fresh_pool() {
    on_fresh_thread(|| {
        axle_arena_free_all();
        assert!(!axle_arena_allocate(SMALL).is_null());
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 1,
                freelist: 0,
                bigs: 0
            }
        );
        axle_arena_free_all();
        axle_arena_free_all();
        assert_eq!(pool_counts().chunks, 0);
    });
}
