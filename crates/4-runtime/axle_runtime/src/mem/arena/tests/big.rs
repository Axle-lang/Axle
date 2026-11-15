//! Over-chunk ("big") allocations: where they live, what they leave alone, how
//! a rewind treats them and what the mark capacity refuses.
//!
//! A request strictly larger than `CHUNK_SIZE` (65 536) bypasses the chunk
//! pool: the system allocator serves it, `big_allocs` records it, and the five
//! fast-path globals except `bigs_len` are left untouched.

use std::alloc::{alloc, Layout};
use std::ptr;

use super::chunk::{ALIGN, CHUNK_SIZE};
use super::state::with_state;
use super::tests_support::{
    on_fresh_thread, pool_counts, InlineArena, PoolCounts, SENTINEL_BASE, SENTINEL_COUNT,
    SENTINEL_CURSOR, SENTINEL_END,
};
use super::{axle_arena_allocate, axle_arena_free_all, axle_arena_reset};
use crate::exception::{axle_has_exception, axle_take_exception};

/// Fill byte for the survival test.
const BIG_FILL: u8 = 0x5B;
/// Size of the stand-in entries the capacity tests park in `big_allocs`.
const STAND_IN_SIZE: usize = 16;
/// The most entries a mark can name (`ARENA_MARK_COUNT_MASK`).
const MARK_COUNT_CAP: usize = 0xFFFF;
/// A small request.
const SMALL: usize = 64;

/// Park `count` real small allocations in `big_allocs`, so the table length
/// reaches a boundary without allocating that many megabytes. Each pair is a
/// genuine `(alloc, layout)`, so teardown frees them correctly.
fn park_stand_ins(count: usize) {
    let layout =
        Layout::from_size_align(STAND_IN_SIZE, ALIGN).expect("a 16-byte 16-aligned layout");
    // SAFETY: a test body; the closure only allocates and pushes.
    unsafe {
        with_state(|state| {
            for _ in 0..count {
                // SAFETY: the layout has a non-zero size.
                let block = alloc(layout);
                assert!(!block.is_null());
                state.big_allocs.push((block, layout));
            }
        })
    };
}

/// One byte over the chunk: a 16-aligned block outside any chunk. Only
/// `bigs_len` is written back (0 chunks, 1 big); cursor, base and end keep
/// their sentinels; the pool reads (0, 0, 1).
#[test]
fn test_big_request_is_served_outside_the_pool_and_writes_only_the_big_count() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::with_sentinels();
        let p = arena.alloc_slow(CHUNK_SIZE + 1);
        assert!(!p.is_null());
        assert_eq!(p as usize % ALIGN, 0);
        assert_eq!(arena.cursor, SENTINEL_CURSOR);
        assert_eq!(arena.base as usize, SENTINEL_BASE);
        assert_eq!(arena.end, SENTINEL_END);
        assert_eq!(arena.chunks_len, 0, "the count global is refreshed");
        assert_eq!(arena.bigs_len, 1);
        assert_ne!(arena.bigs_len, SENTINEL_COUNT);
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 0,
                freelist: 0,
                bigs: 1
            }
        );
        axle_arena_free_all();
    });
}

/// Every byte of a double-chunk request is writable and readable at both ends.
#[test]
fn test_big_memory_is_fully_writable() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let size = 2 * CHUNK_SIZE;
        let p = arena.alloc(size);
        // SAFETY: `p` addresses a live `size`-byte block.
        unsafe {
            p.write_bytes(BIG_FILL, size);
            assert_eq!(*p, BIG_FILL);
            assert_eq!(*p.add(size - 1), BIG_FILL);
        }
        axle_arena_free_all();
    });
}

/// The threshold is strict: `CHUNK_SIZE` is chunk-backed (1 chunk, 0 bigs),
/// `CHUNK_SIZE + 1` is a big (still 1 chunk, now 1 big).
#[test]
fn test_big_threshold_is_strictly_greater_than_the_chunk_size() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(CHUNK_SIZE);
        assert_eq!((arena.chunks_len, arena.bigs_len), (1, 0));
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!((arena.chunks_len, arena.bigs_len), (1, 1));
        axle_arena_free_all();
    });
}

/// A big block is not carved out of the active chunk: its address is outside
/// `[base, base + CHUNK_SIZE)`.
#[test]
fn test_big_block_does_not_lie_inside_the_active_chunk() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        let chunk = arena.base as usize..arena.base as usize + CHUNK_SIZE;
        let big = arena.alloc(CHUNK_SIZE + 1) as usize;
        let big_end = big + CHUNK_SIZE + 1;
        assert!(
            big_end <= chunk.start || big >= chunk.end,
            "the big block overlaps the chunk"
        );
        axle_arena_free_all();
    });
}

/// A big between two small requests leaves the cursor alone: 16 -> cursor 16,
/// big, 16 more start at 16 and end at 32.
#[test]
fn test_big_allocation_leaves_the_bump_cursor_alone() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        assert_eq!(arena.alloc_offset(ALIGN), 0);
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!(arena.cursor, ALIGN as i64);
        assert_eq!(arena.alloc_offset(ALIGN), ALIGN);
        assert_eq!(arena.cursor, 2 * ALIGN as i64);
        assert_eq!(arena.chunks_len, 1);
        axle_arena_free_all();
    });
}

/// Three bigs are three distinct, non-overlapping blocks.
#[test]
fn test_big_allocations_are_distinct_non_overlapping_blocks() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let mut starts: Vec<usize> = (0..3)
            .map(|_| arena.alloc(CHUNK_SIZE + 1) as usize)
            .collect();
        starts.sort_unstable();
        for pair in starts.windows(2) {
            assert!(pair[0] + CHUNK_SIZE + 1 <= pair[1], "{pair:?} overlap");
        }
        assert_eq!(arena.bigs_len, 3);
        axle_arena_free_all();
    });
}

/// The mark's bigs field (bits 32..48) counts the bigs: two bigs -> 2.
#[test]
fn test_big_mark_carries_the_big_count() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(CHUNK_SIZE + 1);
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!((arena.mark() >> 32) & 0xFFFF, 2);
        assert_eq!(arena.mark() >> 48, 0, "no chunk was pushed");
        axle_arena_free_all();
    });
}

/// big1 below the mark, big2 and big3 above it: the rewind frees two, keeps one
/// (table length 1, written back), and big1's contents are intact.
#[test]
fn test_big_rewind_frees_the_bigs_above_the_mark_and_keeps_those_below() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let kept = arena.alloc(CHUNK_SIZE + 1);
        // SAFETY: `kept` addresses a live CHUNK_SIZE + 1 byte block.
        unsafe { kept.write_bytes(BIG_FILL, CHUNK_SIZE + 1) };
        let mark = arena.mark();
        arena.alloc(CHUNK_SIZE + 1);
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!(arena.bigs_len, 3);
        arena.rewind(mark);
        assert_eq!(arena.bigs_len, 1);
        assert_eq!(pool_counts().bigs, 1);
        // SAFETY: the block is below the mark, so the rewind left it live.
        unsafe {
            assert_eq!(*kept, BIG_FILL);
            assert_eq!(*kept.add(CHUNK_SIZE), BIG_FILL);
        }
        axle_arena_free_all();
    });
}

/// A mark before any big frees all of them; no chunk ever existed, so the pool
/// ends at (0, 0, 0) and the outputs are the empty arena.
#[test]
fn test_big_rewind_to_a_mark_before_every_big_frees_them_all() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let mark = arena.mark();
        arena.alloc(CHUNK_SIZE + 1);
        arena.alloc(CHUNK_SIZE + 1);
        arena.rewind(mark);
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 0,
                freelist: 0,
                bigs: 0
            }
        );
        assert_eq!((arena.bigs_len, arena.chunks_len), (0, 0));
        assert!(arena.base.is_null());
        axle_arena_free_all();
    });
}

/// small(1)@0, big, small(1)@16, big, small(1)@32: smalls stay contiguous in
/// the chunk regardless of the bigs between them.
#[test]
fn test_big_interleaved_with_small_keeps_chunk_offsets_contiguous() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        assert_eq!(arena.alloc_offset(1), 0);
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!(arena.alloc_offset(1), ALIGN);
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!(arena.alloc_offset(1), 2 * ALIGN);
        assert_eq!((arena.chunks_len, arena.bigs_len), (1, 2));
        axle_arena_free_all();
    });
}

/// A mark between interleaved allocations: after small a (cursor 1) the mark
/// is (1 chunk, 0 bigs, 1). big, small b (at 16), big; rewind frees both bigs
/// and the next 1-byte request lands on b's slot.
#[test]
fn test_big_rewind_between_interleaved_allocations_frees_bigs_and_reuses_the_slot() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(1);
        let mark = arena.mark();
        arena.alloc(CHUNK_SIZE + 1);
        let b = arena.alloc(1);
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!(arena.bigs_len, 2);
        arena.rewind(mark);
        assert_eq!(arena.bigs_len, 0);
        assert_eq!(arena.cursor, 1);
        assert_eq!(arena.alloc(1), b);
        axle_arena_free_all();
    });
}

/// The legacy allocator routes an over-chunk request to a big too; the
/// whole-pool reset releases it.
#[test]
fn test_big_legacy_allocate_is_a_big_and_reset_frees_it() {
    on_fresh_thread(|| {
        let p = axle_arena_allocate(CHUNK_SIZE + 1);
        assert!(!p.is_null());
        assert_eq!(p as usize % ALIGN, 0);
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 0,
                freelist: 0,
                bigs: 1
            }
        );
        // SAFETY: null outputs are accepted.
        unsafe { axle_arena_reset(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
        assert_eq!(pool_counts().bigs, 0);
        axle_arena_free_all();
    });
}

/// `free_all` releases every big: three parked, none left.
#[test]
fn test_big_free_all_releases_every_big() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        for _ in 0..3 {
            arena.alloc(CHUNK_SIZE + 1);
        }
        assert_eq!(pool_counts().bigs, 3);
        axle_arena_free_all();
        assert_eq!(pool_counts().bigs, 0);
    });
}

/// With 65 534 entries one more is still served: the table ends at 65 535, the
/// most a mark can name.
#[test]
fn test_big_one_below_the_mark_capacity_is_still_served() {
    on_fresh_thread(|| {
        park_stand_ins(MARK_COUNT_CAP - 1);
        let mut arena = InlineArena::new();
        let p = arena.alloc(CHUNK_SIZE + 1);
        assert!(!p.is_null());
        assert_eq!(pool_counts().bigs, MARK_COUNT_CAP);
        assert_eq!(arena.bigs_len, MARK_COUNT_CAP as i64);
        axle_arena_free_all();
    });
}

/// At 65 535 entries the arena refuses a further big: null, the exception
/// slot armed, the table not grown, and the count still written back.
#[test]
fn test_big_at_the_mark_capacity_is_refused_with_an_exception() {
    on_fresh_thread(|| {
        park_stand_ins(MARK_COUNT_CAP);
        let mut arena = InlineArena::new();
        let p = arena.alloc(CHUNK_SIZE + 1);
        assert!(p.is_null());
        // SAFETY: reads and clears this thread's own exception slot.
        unsafe {
            assert!(axle_has_exception());
            axle_take_exception();
        }
        assert_eq!(pool_counts().bigs, MARK_COUNT_CAP);
        assert_eq!(arena.bigs_len, MARK_COUNT_CAP as i64);
        axle_arena_free_all();
    });
}
