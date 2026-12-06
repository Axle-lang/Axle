//! Marks and rewinds: the packed word's layout, LIFO nesting, chunk-boundary
//! marks, the codegen mark/rewind idioms, and the refusals of a corrupt mark.
//!
//! The packed word is pinned here as literals (chunks in bits 48.., bigs in bits
//! 32..48, cursor in bits 0..32) so a change of layout in `axle_common::limits`
//! turns these red instead of silently agreeing with itself.

use core::ptr;

use super::chunk::CHUNK_SIZE;
use super::tests_support::{on_fresh_thread, pool_counts, InlineArena, PoolCounts};
use super::{axle_arena_free_all, axle_arena_mark, axle_arena_reset_to_mark};

/// Bit position of the chunk count in a mark.
const MARK_CHUNKS_SHIFT: u32 = 48;
/// Bit position of the big-allocation count in a mark.
const MARK_BIGS_SHIFT: u32 = 32;
/// The cursor field of a mark.
const MARK_CURSOR_MASK: u64 = 0xFFFF_FFFF;
/// A mark that predates every allocation.
const EMPTY_MARK: u64 = 0;
/// A mid-sized request.
const SMALL: usize = 64;
/// The hand-computed mark after two whole chunks and one big allocation:
/// chunks 2 << 48, bigs 1 << 32, cursor 65 536 (0x10000).
const TWO_CHUNKS_ONE_BIG_MARK: u64 = 0x0002_0001_0001_0000;
/// A cursor field no chunk can hold.
const OVER_CAPACITY_CURSOR: u64 = CHUNK_SIZE as u64 + 1;
/// An iteration count for the loop idioms.
const ITERATIONS: usize = 3;

/// Two whole chunks (cursor 65 536, chunks 2) plus one big: the runtime mark of
/// that cursor, and the inlined mark, both equal 0x0002_0001_0001_0000.
#[test]
fn test_marks_pack_counts_and_cursor_into_their_fields() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc_whole_chunk();
        arena.alloc_whole_chunk();
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!(arena.cursor, CHUNK_SIZE as i64);
        assert_eq!(axle_arena_mark(arena.cursor), TWO_CHUNKS_ONE_BIG_MARK);
        assert_eq!(arena.mark(), TWO_CHUNKS_ONE_BIG_MARK);
        axle_arena_free_all();
    });
}

/// The cursor is masked to 32 bits so a wide value cannot bleed into the bigs
/// field: -1 -> 0xFFFF_FFFF and 1 << 32 -> 0.
#[test]
fn test_marks_runtime_mark_masks_the_cursor_to_its_field() {
    on_fresh_thread(|| {
        assert_eq!(axle_arena_mark(-1), MARK_CURSOR_MASK);
        assert_eq!(axle_arena_mark(1i64 << MARK_BIGS_SHIFT), 0);
    });
}

/// With no table populated the mark is the bare cursor.
#[test]
fn test_marks_of_an_empty_arena_carry_only_the_cursor() {
    on_fresh_thread(|| {
        assert_eq!(axle_arena_mark(48), 48);
        assert_eq!(axle_arena_mark(0), EMPTY_MARK);
    });
}

/// Offsets: a at 0, m1 at cursor 64, b at 64, m2 at 128, c at 128. Rewind m2
/// -> next is c's slot (128); rewind m1 -> next is b's slot (64).
#[test]
fn test_marks_nested_marks_rewind_in_lifo_order() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        assert_eq!(arena.alloc_offset(SMALL), 0);
        let m1 = arena.mark();
        assert_eq!(arena.alloc_offset(SMALL), SMALL);
        let m2 = arena.mark();
        assert_eq!(arena.alloc_offset(SMALL), 2 * SMALL);
        arena.rewind(m2);
        assert_eq!(arena.alloc_offset(SMALL), 2 * SMALL);
        arena.rewind(m1);
        assert_eq!(arena.alloc_offset(SMALL), SMALL);
        axle_arena_free_all();
    });
}

/// A mark after one allocation: three newer allocations (64..256) all vanish at
/// once, and the next request lands on the first of them.
#[test]
fn test_marks_rewind_to_an_older_mark_discards_every_newer_allocation() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        let older = arena.mark();
        let first_newer = arena.alloc(SMALL);
        arena.alloc(SMALL);
        arena.alloc(SMALL);
        assert_eq!(arena.cursor, 4 * SMALL as i64);
        arena.rewind(older);
        assert_eq!(arena.cursor, SMALL as i64);
        assert_eq!(arena.alloc(SMALL), first_newer);
        axle_arena_free_all();
    });
}

/// Rewinding to a mark taken just now changes nothing — on the inlined fast
/// path and on the runtime path alike: cursor 64, one chunk, same base, end
/// `CHUNK_SIZE`; the next 16 bytes start at 64.
#[test]
fn test_marks_rewind_to_the_current_mark_is_a_no_op() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        let base = arena.base;
        let mark = arena.mark();
        arena.rewind(mark);
        assert_eq!(arena.cursor, SMALL as i64);
        arena.rewind_in_runtime(mark);
        assert_eq!(arena.cursor, SMALL as i64);
        assert_eq!(arena.base, base);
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
        assert_eq!(arena.alloc_offset(16), SMALL);
        axle_arena_free_all();
    });
}

/// After a rewind the next same-sized allocation returns the rewound address.
#[test]
fn test_marks_the_next_allocation_reuses_the_rewound_address() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        let mark = arena.mark();
        let freed = arena.alloc(100);
        arena.rewind(mark);
        assert_eq!(arena.alloc(100), freed);
        axle_arena_free_all();
    });
}

/// Mark with chunk 1 full (chunks 1, cursor 65 536); the next request opens
/// chunk 2. The rewind goes through the runtime (2 != 1), parks chunk 2 and
/// restores base b1 / cursor 65 536; the next request reopens chunk 2.
#[test]
fn test_marks_a_mark_on_a_chunk_boundary_rewinds_into_the_full_chunk() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let first = arena.alloc_whole_chunk();
        let mark = arena.mark();
        let second = arena.alloc(100);
        assert_ne!(second, first);
        assert_eq!(arena.chunks_len, 2);
        arena.rewind(mark);
        assert_eq!(arena.chunks_len, 1);
        assert_eq!(arena.base, first);
        assert_eq!(arena.cursor, CHUNK_SIZE as i64);
        assert_eq!(pool_counts().freelist, 1);
        assert_eq!(arena.alloc(ALIGN_STEP), second);
        axle_arena_free_all();
    });
}

/// A small request used where only "something that no longer fits" matters.
const ALIGN_STEP: usize = 16;

/// A mark inside chunk 2 (chunks 2, cursor 64) survives a third chunk: the
/// rewind parks chunk 3 only, lands on b2 at cursor 64, and the next 64 bytes
/// start at b2 + 64.
#[test]
fn test_marks_a_mark_in_the_second_chunk_survives_a_third() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc_whole_chunk();
        assert_eq!(arena.alloc_offset(SMALL), 0);
        let second_base = arena.base;
        let mark = arena.mark();
        arena.alloc_whole_chunk();
        assert_eq!(arena.chunks_len, 3);
        arena.rewind(mark);
        assert_eq!(arena.chunks_len, 2);
        assert_eq!(arena.base, second_base);
        assert_eq!(arena.cursor, SMALL as i64);
        assert_eq!(arena.alloc(SMALL) as usize, second_base as usize + SMALL);
        assert_eq!(pool_counts().freelist, 1);
        axle_arena_free_all();
    });
}

/// A mark before any allocation rewinds to the empty arena (null base, end 0,
/// cursor 0), and the next request gets the recycled chunk at the same address.
#[test]
fn test_marks_a_mark_before_any_allocation_rewinds_to_the_empty_arena() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let mark = arena.mark();
        assert_eq!(mark, EMPTY_MARK);
        let first = arena.alloc(SMALL);
        arena.rewind(mark);
        assert!(arena.base.is_null());
        assert_eq!((arena.cursor, arena.end), (0, 0));
        assert_eq!(arena.alloc(SMALL), first);
        axle_arena_free_all();
    });
}

/// Codegen's shape: a function mark F, a loop whose body marks and rewinds each
/// pass. Pre-allocation 64 bytes; each pass takes 48 at offset 64 and 16 at
/// offset 112 (112 is aligned) and rewinds to 64, so all passes see the same
/// offsets. A body allocation after the loop starts at 64 and F's rewind frees it.
#[test]
fn test_marks_interleaved_function_and_iteration_marks_reuse_the_slot_each_pass() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        let function_mark = arena.mark();
        for _ in 0..ITERATIONS {
            let iteration_mark = arena.mark();
            assert_eq!(arena.alloc_offset(48), SMALL);
            assert_eq!(arena.alloc_offset(16), 112);
            arena.rewind(iteration_mark);
            assert_eq!(arena.cursor, SMALL as i64);
        }
        let kept = arena.alloc_offset(32);
        assert_eq!(kept, SMALL);
        arena.rewind(function_mark);
        assert_eq!(arena.alloc_offset(8), SMALL);
        axle_arena_free_all();
    });
}

/// An iteration that overflows into a new chunk each pass: the runtime rewind
/// parks it, the next pass pops that same chunk (same base), and the pool reads
/// (1 in use, 1 parked) after each rewind.
#[test]
fn test_marks_an_iteration_that_crosses_a_chunk_reuses_that_chunk_each_pass() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        let iteration_mark = arena.mark();
        let mut extra_bases = Vec::new();
        for _ in 0..ITERATIONS {
            extra_bases.push(arena.alloc_whole_chunk() as usize);
            assert_eq!(arena.chunks_len, 2);
            arena.rewind(iteration_mark);
            assert_eq!(arena.cursor, SMALL as i64);
            assert_eq!(
                pool_counts(),
                PoolCounts {
                    chunks: 1,
                    freelist: 1,
                    bigs: 0
                }
            );
        }
        assert!(extra_bases.windows(2).all(|pair| pair[0] == pair[1]));
        axle_arena_free_all();
    });
}

/// After a rewind that dropped a chunk and a big, the written-back counts make
/// a new mark identical to the old one (chunks 1, bigs 1, cursor 64), both
/// inlined and through the runtime.
#[test]
fn test_marks_rewind_writes_back_counts_so_a_new_mark_equals_the_old() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        arena.alloc(CHUNK_SIZE + 1);
        let mark = arena.mark();
        arena.alloc_whole_chunk();
        arena.alloc(CHUNK_SIZE + 1);
        assert_eq!((arena.chunks_len, arena.bigs_len), (2, 2));
        arena.rewind(mark);
        assert_eq!((arena.chunks_len, arena.bigs_len), (1, 1));
        assert_eq!(arena.mark(), mark);
        assert_eq!(axle_arena_mark(arena.cursor), mark);
        axle_arena_free_all();
    });
}

/// A second rewind to the same mark finds equal counts and takes the bare
/// cursor store: nothing else changes.
#[test]
fn test_marks_rewinding_twice_to_one_mark_is_idempotent() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        let mark = arena.mark();
        arena.alloc_whole_chunk();
        arena.rewind(mark);
        let pool_after_first = pool_counts();
        arena.alloc(16);
        arena.rewind(mark);
        assert_eq!(arena.cursor, SMALL as i64);
        assert_eq!(pool_counts(), pool_after_first);
        axle_arena_free_all();
    });
}

/// Five sequential "calls", each marking, allocating 200 bytes and rewinding,
/// all start at the same offset and never grow the pool.
#[test]
fn test_marks_sequential_scopes_start_from_the_same_cursor() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        for _ in 0..5 {
            let mark = arena.mark();
            assert_eq!(arena.alloc_offset(200), SMALL);
            arena.rewind(mark);
        }
        assert_eq!(pool_counts().chunks, 1);
        axle_arena_free_all();
    });
}

/// A mark naming 5 chunks over a table of 1 is clamped to 1: nothing is popped
/// and the cursor field (32) is still written out.
#[test]
fn test_marks_a_chunk_count_beyond_the_table_is_clamped() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let base = arena.alloc(SMALL);
        let forged = (5u64 << MARK_CHUNKS_SHIFT) | 32;
        arena.rewind_in_runtime(forged);
        assert_eq!(arena.cursor, 32);
        assert_eq!(arena.base, base);
        assert_eq!(arena.chunks_len, 1);
        assert_eq!(pool_counts().chunks, 1);
        axle_arena_free_all();
    });
}

/// A mark naming 9 bigs over a table of 1 frees nothing.
#[test]
fn test_marks_a_big_count_beyond_the_table_is_clamped() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        arena.alloc(CHUNK_SIZE + 1);
        let forged = (1u64 << MARK_CHUNKS_SHIFT) | (9u64 << MARK_BIGS_SHIFT) | 16;
        arena.rewind_in_runtime(forged);
        assert_eq!((arena.chunks_len, arena.bigs_len), (1, 1));
        assert_eq!(arena.cursor, 16);
        assert_eq!(pool_counts().bigs, 1);
        axle_arena_free_all();
    });
}

/// The cursor bound is inclusive: a mark at exactly `CHUNK_SIZE` is accepted.
#[test]
fn test_marks_a_cursor_equal_to_the_chunk_size_is_accepted() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc(SMALL);
        let mark = (1u64 << MARK_CHUNKS_SHIFT) | CHUNK_SIZE as u64;
        arena.rewind_in_runtime(mark);
        assert_eq!(arena.cursor, CHUNK_SIZE as i64);
        axle_arena_free_all();
    });
}

/// A cursor field of `CHUNK_SIZE + 1` rejects the whole rewind: even a chunk
/// count of 0 pops nothing, and none of the five outputs is written.
#[test]
fn test_marks_an_over_capacity_cursor_rejects_the_whole_rewind() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc_whole_chunk();
        arena.alloc_whole_chunk();
        let (cursor, base, end) = (arena.cursor, arena.base, arena.end);
        arena.rewind_in_runtime(OVER_CAPACITY_CURSOR);
        assert_eq!((arena.cursor, arena.base, arena.end), (cursor, base, end));
        assert_eq!(arena.chunks_len, 2);
        assert_eq!(pool_counts().chunks, 2);
        axle_arena_free_all();
    });
}

/// With every output null the tables are still rewound: two chunks -> (0, 2, 0).
#[test]
fn test_marks_rewind_with_null_outputs_still_rewinds_the_tables() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        arena.alloc_whole_chunk();
        arena.alloc_whole_chunk();
        // SAFETY: null out-pointers are accepted.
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
        assert_eq!(
            pool_counts(),
            PoolCounts {
                chunks: 0,
                freelist: 2,
                bigs: 0
            }
        );
        axle_arena_free_all();
    });
}
