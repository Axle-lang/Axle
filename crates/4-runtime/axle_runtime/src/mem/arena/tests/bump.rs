//! Bump allocation: alignment, disjointness, exact fills, chunk crossings and
//! the legacy per-chunk allocator.
//!
//! Arithmetic convention: `ALIGN` is 16 and `CHUNK_SIZE` 65 536; a request
//! starts at `align_up(cursor)` and the cursor becomes `start + size`.

use core::ptr;

use super::chunk::{ALIGN, CHUNK_SIZE};
use super::tests_support::{
    on_fresh_thread, pool_counts, InlineArena, PoolCounts, SENTINEL_BASE, SENTINEL_COUNT,
    SENTINEL_CURSOR, SENTINEL_END,
};
use super::{axle_arena_alloc_slow, axle_arena_allocate, axle_arena_free_all};

/// A request that is neither a multiple of `ALIGN` nor tiny.
const FIRST_SIZE: usize = 24;
/// Sizes that straddle the alignment boundary on both sides.
const ODD_SIZES: [usize; 8] = [1, 3, 7, 16, 17, 31, 100, 1];
/// Request sizes whose first-fit offsets the overlap test derives by hand.
const MIXED_SIZES: [usize; 6] = [5, 16, 33, 64, 1, 200];
/// How many equal blocks the pattern test writes.
const PATTERN_BLOCKS: usize = 8;
/// Block size for the pattern test; a multiple of `ALIGN`, so blocks are
/// packed with no gap.
const PATTERN_BLOCK_SIZE: usize = 48;
/// Fast-path allocations in the sum test.
const SUM_COUNT: usize = 100;
/// Marker written over a whole chunk.
const FILL_BYTE: u8 = 0xA5;

/// The first slow-path request lands on the chunk base: 24 bytes from cursor 0
/// start at offset 0 and leave the cursor at 24, with the cap at `CHUNK_SIZE`.
#[test]
fn test_bump_first_allocation_returns_chunk_base_and_sets_cursor() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let p = arena.alloc(FIRST_SIZE);
        assert_eq!(p, arena.base);
        assert_eq!(arena.cursor, FIRST_SIZE as i64);
        assert_eq!(arena.end, CHUNK_SIZE as i64);
        assert_eq!((arena.chunks_len, arena.bigs_len), (1, 0));
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 1,
                freelist: 0,
                bigs: 0
            }
        );
        axle_arena_free_all();
    });
}

/// Eight requests of 1..100 bytes: total padded footprint is 16+16+16+16+32+32+112+16
/// = 256 bytes, far under one chunk, and every start is a multiple of 16.
#[test]
fn test_bump_every_returned_pointer_is_aligned() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        for size in ODD_SIZES {
            let p = arena.alloc(size);
            assert_eq!(p as usize % ALIGN, 0, "size {size} misaligned");
        }
        assert_eq!(arena.chunks_len, 1);
        axle_arena_free_all();
    });
}

/// 16, 32, 48 bytes are all multiples of 16, so starts are 0, 16, 48 and the
/// cursor ends at 48 + 48 = 96.
#[test]
fn test_bump_aligned_sizes_pack_back_to_back() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        assert_eq!(arena.alloc_offset(16), 0);
        assert_eq!(arena.alloc_offset(32), 16);
        assert_eq!(arena.alloc_offset(48), 48);
        assert_eq!(arena.cursor, 96);
        axle_arena_free_all();
    });
}

/// Odd sizes leave a gap up to the next 16: 1 -> cursor 1; next start 16,
/// cursor 17; next start 32 (17 rounds up), 17 bytes -> cursor 49; next start 64.
#[test]
fn test_bump_odd_sizes_round_the_next_start_up() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        assert_eq!(arena.alloc_offset(1), 0);
        assert_eq!(arena.cursor, 1);
        assert_eq!(arena.alloc_offset(1), 16);
        assert_eq!(arena.cursor, 17);
        assert_eq!(arena.alloc_offset(17), 32);
        assert_eq!(arena.cursor, 49);
        assert_eq!(arena.alloc_offset(1), 64);
        assert_eq!(arena.cursor, 65);
        axle_arena_free_all();
    });
}

/// Sizes 5,16,33,64,1,200: starts 0, 16 (5->16), 32 (16+16), 80 (32+33=65->80),
/// 144 (80+64), 160 (145->160); ends are 5, 32, 65, 144, 145, 360. Every range
/// ends at or before the next one starts.
#[test]
fn test_bump_allocations_never_overlap() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for size in MIXED_SIZES {
            let start = arena.alloc_offset(size);
            ranges.push((start, start + size));
        }
        let starts: Vec<usize> = ranges.iter().map(|r| r.0).collect();
        assert_eq!(starts, vec![0, 16, 32, 80, 144, 160]);
        for pair in ranges.windows(2) {
            assert!(pair[0].1 <= pair[1].0, "{pair:?} overlap");
        }
        axle_arena_free_all();
    });
}

/// Eight 48-byte blocks pack at 0, 48, 96, ... (48 is a multiple of 16). Each is
/// filled with its own index; a later block clobbering an earlier one would
/// show when everything is read back.
#[test]
fn test_bump_blocks_keep_their_own_contents() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let blocks: Vec<*mut u8> = (0..PATTERN_BLOCKS)
            .map(|index| {
                let p = arena.alloc(PATTERN_BLOCK_SIZE);
                // SAFETY: `p` addresses a live PATTERN_BLOCK_SIZE-byte allocation.
                unsafe { p.write_bytes(index as u8, PATTERN_BLOCK_SIZE) };
                p
            })
            .collect();
        for (index, &p) in blocks.iter().enumerate() {
            for byte in 0..PATTERN_BLOCK_SIZE {
                // SAFETY: same live allocation, byte within its size.
                assert_eq!(unsafe { *p.add(byte) }, index as u8);
            }
        }
        axle_arena_free_all();
    });
}

/// A hundred 16-byte requests: block `i` starts at `16 * i`, the cursor ends at
/// 1 600, and one chunk suffices.
#[test]
fn test_bump_sizes_add_up_across_many_fast_path_allocations() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        for index in 0..SUM_COUNT {
            assert_eq!(arena.alloc_offset(ALIGN), index * ALIGN);
        }
        assert_eq!(arena.cursor, (SUM_COUNT * ALIGN) as i64);
        assert_eq!(arena.chunks_len, 1);
        axle_arena_free_all();
    });
}

/// A zero request through the slow path answers null and touches none of the
/// five outputs and none of the tables.
#[test]
fn test_bump_zero_size_slow_path_returns_null_and_writes_nothing() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::with_sentinels();
        let p = arena.alloc_slow(0);
        assert!(p.is_null());
        assert_eq!(arena.cursor, SENTINEL_CURSOR);
        assert_eq!(arena.base as usize, SENTINEL_BASE);
        assert_eq!(arena.end, SENTINEL_END);
        assert_eq!(
            (arena.chunks_len, arena.bigs_len),
            (SENTINEL_COUNT, SENTINEL_COUNT)
        );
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

/// With a chunk live, the inlined path answers a zero request with the aligned
/// cursor: after 5 bytes (cursor 5) the zero request starts at 16 and moves the
/// cursor to 16; a following 1-byte request starts at the same address.
#[test]
fn test_bump_zero_size_fast_path_returns_aligned_cursor_without_advancing_past_it() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        assert_eq!(arena.alloc_offset(5), 0);
        let zero = arena.alloc(0);
        assert_eq!(zero as usize - arena.base as usize, ALIGN);
        assert_eq!(arena.cursor, ALIGN as i64);
        let next = arena.alloc(1);
        assert_eq!(next, zero);
        assert_eq!(arena.cursor, ALIGN as i64 + 1);
        axle_arena_free_all();
    });
}

/// One request of exactly `CHUNK_SIZE` is chunk-backed (the big threshold is
/// strictly greater): cursor 65 536, one chunk, no big allocation.
#[test]
fn test_bump_chunk_sized_request_fills_one_chunk_exactly() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let p = arena.alloc_whole_chunk();
        assert_eq!(p, arena.base);
        assert_eq!(arena.cursor, CHUNK_SIZE as i64);
        assert_eq!((arena.chunks_len, arena.bigs_len), (1, 0));
        axle_arena_free_all();
    });
}

/// 4 096 requests of 16 bytes fill 65 536 exactly (the last one ends at the
/// cap, and `new_cursor <= end` admits it). The next byte needs chunk two,
/// starting at offset 0 with cursor 1.
#[test]
fn test_bump_filling_by_aligned_pieces_stays_in_one_chunk_until_the_next_byte() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        for _ in 0..(CHUNK_SIZE / ALIGN) {
            arena.alloc(ALIGN);
        }
        assert_eq!(arena.cursor, CHUNK_SIZE as i64);
        assert_eq!(arena.chunks_len, 1);
        assert_eq!(arena.alloc_offset(1), 0);
        assert_eq!(arena.chunks_len, 2);
        assert_eq!(arena.cursor, 1);
        axle_arena_free_all();
    });
}

/// After 65 520 bytes (cursor 65 520) a request of 17 would end at 65 537 > cap,
/// so it opens a second chunk: offset 0, cursor 17, a different base.
#[test]
fn test_bump_one_byte_over_the_remaining_space_forces_a_new_chunk() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(CHUNK_SIZE - ALIGN);
        let first_base = arena.base;
        assert_eq!(arena.cursor, (CHUNK_SIZE - ALIGN) as i64);
        let p = arena.alloc(ALIGN + 1);
        assert_eq!(arena.chunks_len, 2);
        assert_ne!(arena.base, first_base);
        assert_eq!(p, arena.base);
        assert_eq!(arena.cursor, ALIGN as i64 + 1);
        axle_arena_free_all();
    });
}

/// The same setup with a request of 16 ends at exactly 65 536 and stays: start
/// offset 65 520, one chunk.
#[test]
fn test_bump_request_that_exactly_fits_the_remainder_stays_in_the_chunk() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(CHUNK_SIZE - ALIGN);
        assert_eq!(arena.alloc_offset(ALIGN), CHUNK_SIZE - ALIGN);
        assert_eq!(arena.cursor, CHUNK_SIZE as i64);
        assert_eq!(arena.chunks_len, 1);
        axle_arena_free_all();
    });
}

/// Padding counts: cursor 65 521 rounds up to 65 536, so even a 1-byte request
/// ends at 65 537 and must take a second chunk.
#[test]
fn test_bump_alignment_padding_can_push_a_small_request_into_a_new_chunk() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(CHUNK_SIZE - ALIGN + 1);
        assert_eq!(arena.cursor, (CHUNK_SIZE - ALIGN + 1) as i64);
        arena.alloc(1);
        assert_eq!(arena.chunks_len, 2);
        assert_eq!(arena.cursor, 1);
        axle_arena_free_all();
    });
}

/// Three whole-chunk requests chain three distinct chunks; the count global
/// follows 1, 2, 3 and each result is the new chunk's base.
#[test]
fn test_bump_chunk_sized_requests_chain_distinct_chunks() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let mut bases = Vec::new();
        for expected in 1..=3i64 {
            let p = arena.alloc_whole_chunk();
            assert_eq!(arena.chunks_len, expected);
            assert_eq!(p, arena.base);
            assert_eq!(arena.cursor, CHUNK_SIZE as i64);
            bases.push(p as usize);
        }
        bases.sort_unstable();
        bases.dedup();
        assert_eq!(bases.len(), 3, "chunks must be distinct blocks");
        assert_eq!(pool_counts().chunks, 3);
        axle_arena_free_all();
    });
}

/// A new chunk restarts from offset 0: 40 bytes -> cursor 40, then 8 bytes start
/// at 48 (40 rounds up) and end at 56.
#[test]
fn test_bump_new_chunk_resumes_from_offset_zero() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc_whole_chunk();
        assert_eq!(arena.alloc_offset(40), 0);
        assert_eq!(arena.alloc_offset(8), 48);
        assert_eq!(arena.cursor, 56);
        axle_arena_free_all();
    });
}

/// Every byte of a chunk is usable: a whole-chunk request can be written and
/// read back at both ends.
#[test]
fn test_bump_chunk_memory_is_fully_writable() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let p = arena.alloc_whole_chunk();
        // SAFETY: the request is exactly CHUNK_SIZE bytes of live chunk.
        unsafe {
            p.write_bytes(FILL_BYTE, CHUNK_SIZE);
            assert_eq!(*p, FILL_BYTE);
            assert_eq!(*p.add(CHUNK_SIZE - 1), FILL_BYTE);
        }
        axle_arena_free_all();
    });
}

/// Count out-pointers may be null (Rust-side callers): the chunk is still
/// pushed and served.
#[test]
fn test_bump_slow_path_with_null_count_pointers_still_serves() {
    on_fresh_thread(|| {
        let mut cursor: i64 = 0;
        let mut base: *mut u8 = ptr::null_mut();
        let mut end: i64 = 0;
        // SAFETY: the three outputs are distinct live locals; counts are null.
        let p = unsafe {
            axle_arena_alloc_slow(
                FIRST_SIZE as u64,
                &mut cursor,
                &mut base,
                &mut end,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        assert_eq!(p, base);
        assert_eq!(cursor, FIRST_SIZE as i64);
        assert_eq!(pool_counts().chunks, 1);
        axle_arena_free_all();
    });
}

/// The legacy allocator bumps its own per-chunk cursor: sizes 1, 17, 1 start at
/// 0, 16 (1 -> 16), 48 (16+17=33 -> 48) relative to the first pointer.
#[test]
fn test_legacy_allocate_returns_disjoint_aligned_pointers() {
    on_fresh_thread(|| {
        let first = axle_arena_allocate(1);
        let second = axle_arena_allocate(17);
        let third = axle_arena_allocate(1);
        assert_eq!(first as usize % ALIGN, 0);
        assert_eq!(second as usize - first as usize, ALIGN);
        assert_eq!(third as usize - first as usize, 48);
        assert_eq!(pool_counts().chunks, 1);
        axle_arena_free_all();
    });
}

/// A legacy request that does not fit the active chunk chains a second one: a
/// full-chunk request then 16 bytes -> two chunks and disjoint pointers.
#[test]
fn test_legacy_allocate_overflowing_the_active_chunk_chains_another() {
    on_fresh_thread(|| {
        let whole = axle_arena_allocate(CHUNK_SIZE);
        assert_eq!(pool_counts().chunks, 1);
        let next = axle_arena_allocate(ALIGN);
        assert_eq!(pool_counts().chunks, 2);
        let whole_range = whole as usize..whole as usize + CHUNK_SIZE;
        assert!(!whole_range.contains(&(next as usize)));
        axle_arena_free_all();
    });
}
