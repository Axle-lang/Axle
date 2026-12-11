//! Labels of the allocation family: stack, heap and arena allocation, the
//! arena's inlined mark / reset / bump fast path, array byte-size overflow
//! guards, and the bounds, narrowing and hoisted-precheck guards.
//!
//! Names are `<site>.<role>` (`arena.fast`, `arr.size.ovf.abort`); the
//! `.panic` / `.ok` / `.abort` suffixes name the blocks of one guard so the
//! guards of a function never collide.

use axle_codegen_llvm_kernel::bounds::{GuardLabels, SplitLabels};

// ── Allocation ──────────────────────────────────────────────────────────────
pub const LL_STACK_ALLOC: &str = "stack.alloc";
/// The `axle_arena_push_finalizer` call handing one arena object's destructor
/// to the allocator. Void, so the name is on the call site rather than a value.
pub const LL_ARENA_PUSH_FINALIZER: &str = "arena.push.finalizer";
/// The captured registration count an arena scope rewinds its finalizers to.
pub const LL_ARENA_FINALIZER_MARK: &str = "arena.final.mark";
/// The `axle_arena_run_finalizers_to` call on an arena scope's exit edge.
pub const LL_ARENA_RUN_FINALIZERS: &str = "arena.run.finalizers";
pub const LL_SHARED_ALLOC: &str = "shared.alloc";
/// The `@axle_arena_cursor` load feeding the inlined mark's pack; distinct
/// from [`LL_ARENA_CUR_LOAD`], the bump prologue's own load.
pub const LL_ARENA_MARK_CUR_LOAD: &str = "arena.mark.cur";
/// The entry `alloca` holding the bump cursor (mem2reg-promoted); the fast
/// path bumps it instead of the `@axle_arena_cursor` thread-local.
pub const LL_ARENA_CURSOR_SLOT: &str = "arena.cursor.slot";
/// Entry-block slot holding the active chunk's base pointer — the hoisted
/// counterpart of the `@axle_arena_chunk_base` thread-local load.
pub const LL_ARENA_BASE_SLOT: &str = "arena.base.slot";
/// Entry-block slot holding the active chunk's offset cap — paired with
/// [`LL_ARENA_BASE_SLOT`], never refilled apart from it.
pub const LL_ARENA_END_SLOT: &str = "arena.end.slot";
/// Cold scratch alloca for `axle_arena_alloc_slow`'s cursor out-param, copied
/// into the slot with a plain store so the slot's address never escapes.
pub const LL_ARENA_SLOW_CUR: &str = "arena.slow.cur";
/// The inlined mark pack `(chunks<<48)|(bigs<<32)|(cursor&0xFFFFFFFF)` result.
pub const LL_ARENA_MARK_PACK: &str = "arena.mark.pack";
pub const LL_ARENA_RESET_TO_MARK_CALL: &str = "arena.reset.to.mark";
/// The inlined reset fast-path predicate: current chunk/big counts still equal
/// the marked ones, so the reset is a bare cursor store (no chunk/big to free).
pub const LL_ARENA_RESET_UNCHANGED: &str = "arena.reset.unchanged";
pub const LL_ARENA_RESET_FAST_BB: &str = "arena.reset.fast";
pub const LL_ARENA_RESET_SLOW_BB: &str = "arena.reset.slow";
pub const LL_ARENA_RESET_DONE_BB: &str = "arena.reset.done";
// Blocks and values of the inlined arena fast path
// (`alloc::arena_inline::emit_arena_alloc`).
pub const LL_ARENA_FAST_BB: &str = "arena.fast";
pub const LL_ARENA_SLOW_BB: &str = "arena.slow";
pub const LL_ARENA_DONE_BB: &str = "arena.done";
pub const LL_ARENA_CUR_LOAD: &str = "arena.cur";
pub const LL_ARENA_CUR_BUMPED: &str = "arena.cur.bumped";
pub const LL_ARENA_ALIGNED: &str = "arena.aligned";
pub const LL_ARENA_NEW_CUR: &str = "arena.new.cur";
pub const LL_ARENA_END_LOAD: &str = "arena.end";
/// The bytes left in the active chunk past the aligned cursor, which a request
/// of runtime size is compared against.
pub const LL_ARENA_ROOM: &str = "arena.room";
pub const LL_ARENA_FITS: &str = "arena.fits";
pub const LL_ARENA_BASE_LOAD: &str = "arena.base";
pub const LL_ARENA_BASE_NONNULL: &str = "arena.base.nonnull";
pub const LL_ARENA_FAST_PTR: &str = "arena.fast.ptr";
pub const LL_ARENA_SLOW_PTR: &str = "arena.slow.ptr";
// The slow path's refusal check (`alloc::arena_alloc::ARENA_REFUSAL`): the
// null compare, the aborting block, the continuation, the abort call.
pub const LL_ARENA_SLOW_NULL: &str = "arena.slow.null";
pub const LL_ARENA_SLOW_NULL_PANIC: &str = "arena.slow.null.panic";
pub const LL_ARENA_SLOW_NULL_OK: &str = "arena.slow.null.ok";
pub const LL_ARENA_SLOW_NULL_ABORT: &str = "arena.slow.null.abort";
pub const LL_ARENA_PHI: &str = "arena.alloc";
/// The program's four arena operations (`alloc/arena_ops.rs`). Each `SAVE_*` /
/// `LOAD_*` names the word it moves, spelled apart so a dump tells a `save`
/// from a `load` of the same word; each `*_SLOT` names the blob field's GEP.
pub const LL_ARENA_OPS_SAVE_CURSOR: &str = "arena.ops.save.cursor";
pub const LL_ARENA_OPS_SAVE_CHUNK_BASE: &str = "arena.ops.save.chunk.base";
pub const LL_ARENA_OPS_SAVE_CHUNK_END: &str = "arena.ops.save.chunk.end";
pub const LL_ARENA_OPS_SAVE_CHUNKS_LEN: &str = "arena.ops.save.chunks.len";
pub const LL_ARENA_OPS_SAVE_BIGS_LEN: &str = "arena.ops.save.bigs.len";
pub const LL_ARENA_OPS_LOAD_CURSOR: &str = "arena.ops.load.cursor";
pub const LL_ARENA_OPS_LOAD_CHUNK_BASE: &str = "arena.ops.load.chunk.base";
pub const LL_ARENA_OPS_LOAD_CHUNK_END: &str = "arena.ops.load.chunk.end";
pub const LL_ARENA_OPS_LOAD_CHUNKS_LEN: &str = "arena.ops.load.chunks.len";
pub const LL_ARENA_OPS_LOAD_BIGS_LEN: &str = "arena.ops.load.bigs.len";
pub const LL_ARENA_OPS_SAVE_CURSOR_SLOT: &str = "arena.ops.save.cursor.slot";
pub const LL_ARENA_OPS_SAVE_CHUNK_BASE_SLOT: &str = "arena.ops.save.chunk.base.slot";
pub const LL_ARENA_OPS_SAVE_CHUNK_END_SLOT: &str = "arena.ops.save.chunk.end.slot";
pub const LL_ARENA_OPS_SAVE_CHUNKS_LEN_SLOT: &str = "arena.ops.save.chunks.len.slot";
pub const LL_ARENA_OPS_SAVE_BIGS_LEN_SLOT: &str = "arena.ops.save.bigs.len.slot";
pub const LL_ARENA_OPS_LOAD_CURSOR_SLOT: &str = "arena.ops.load.cursor.slot";
pub const LL_ARENA_OPS_LOAD_CHUNK_BASE_SLOT: &str = "arena.ops.load.chunk.base.slot";
pub const LL_ARENA_OPS_LOAD_CHUNK_END_SLOT: &str = "arena.ops.load.chunk.end.slot";
pub const LL_ARENA_OPS_LOAD_CHUNKS_LEN_SLOT: &str = "arena.ops.load.chunks.len.slot";
pub const LL_ARENA_OPS_LOAD_BIGS_LEN_SLOT: &str = "arena.ops.load.bigs.len.slot";
/// The words the inlined arena mark packs from and the reset unpacks into
/// (`alloc/arena_inline.rs`): each load, shift and mask of the packed layout.
pub const LL_ARENA_MARK_CHUNKS_LOAD: &str = "arena.mark.chunks";
pub const LL_ARENA_MARK_BIGS_LOAD: &str = "arena.mark.bigs";
pub const LL_ARENA_MARK_CHUNKS_HI: &str = "arena.mark.chunks.hi";
pub const LL_ARENA_MARK_BIGS_MID: &str = "arena.mark.bigs.mid";
pub const LL_ARENA_MARK_CURSOR_LO: &str = "arena.mark.cursor.lo";
pub const LL_ARENA_MARK_HI: &str = "arena.mark.hi";
pub const LL_ARENA_RESET_MARKED_CHUNKS: &str = "arena.reset.marked.chunks";
pub const LL_ARENA_RESET_BIGS_SHIFTED: &str = "arena.reset.bigs.shifted";
pub const LL_ARENA_RESET_MARKED_BIGS: &str = "arena.reset.marked.bigs";
pub const LL_ARENA_RESET_MARKED_CURSOR: &str = "arena.reset.marked.cursor";
pub const LL_ARENA_RESET_CUR_CHUNKS: &str = "arena.reset.cur.chunks";
pub const LL_ARENA_RESET_CUR_BIGS: &str = "arena.reset.cur.bigs";
pub const LL_ARENA_RESET_CHUNKS_EQ: &str = "arena.reset.chunks.eq";
pub const LL_ARENA_RESET_BIGS_EQ: &str = "arena.reset.bigs.eq";
/// The runtime allocation reserving one blob, the free handing it back, and
/// the prologue call registering the four operations with the runtime.
pub const LL_ARENA_OPS_BLOB_ALLOC: &str = "arena.ops.blob.alloc";
pub const LL_ARENA_OPS_BLOB_FREE: &str = "arena.ops.blob.free";
pub const LL_ARENA_OPS_REGISTER_CALL: &str = "arena.ops.register";
/// The pointer an array allocation answers with, whichever allocator produced it:
/// the value is named for the language construct, not for a libc symbol, so a
/// `calloc` result does not read as a `malloc`.
pub const LL_NEW_ARRAY: &str = "new.array";
/// Empty label for void-returning runtime hint calls (THP advice, allocator
/// metadata, …): LLVM allocates no SSA name for it.
pub const LL_NOOP: &str = "";
pub const LL_ARR_SIZE_CMP: &str = "arr.size.cmp";
pub const LL_ARR_SIZE_PANIC: &str = "arr.size.panic";
pub const LL_ARR_SIZE_OK: &str = "arr.size.ok";
pub const LL_ARR_SIZE_ABORT: &str = "arr.size.abort";
// Dynamic-array byte-size overflow guard: `count * sizeof(T) + header`
// computed with the checked-arithmetic intrinsics so a wrapping product
// aborts instead of under-allocating (heap corruption on the next write).
pub const LL_UMUL_OVF_I64: &str = "llvm.umul.with.overflow.i64";
pub const LL_UADD_OVF_I64: &str = "llvm.uadd.with.overflow.i64";
pub const LL_ARR_SIZE_MUL: &str = "arr.size.mul";
pub const LL_ARR_SIZE_MUL_VAL: &str = "arr.size.mul.val";
pub const LL_ARR_SIZE_MUL_OVF: &str = "arr.size.mul.ovf";
pub const LL_ARR_SIZE_ADD: &str = "arr.size.add";
pub const LL_ARR_SIZE_ADD_VAL: &str = "arr.size.add.val";
pub const LL_ARR_SIZE_ADD_OVF: &str = "arr.size.add.ovf";
pub const LL_ARR_SIZE_OVF_OR: &str = "arr.size.ovf.or";
pub const LL_ARR_ALLOC_NULL: &str = "arr.alloc.null";
pub const LL_ARR_ALLOC_NULL_PANIC: &str = "arr.alloc.null.panic";
pub const LL_ARR_ALLOC_NULL_OK: &str = "arr.alloc.null.ok";
pub const LL_ARR_ALLOC_NULL_ABORT: &str = "arr.alloc.null.abort";
pub const LL_ARR_SIZE_OVF_PANIC: &str = "arr.size.ovf.panic";
pub const LL_ARR_SIZE_OVF_OK: &str = "arr.size.ovf.ok";
pub const LL_ARR_SIZE_OVF_ABORT: &str = "arr.size.ovf.abort";
pub const LL_IDX_BOUNDS_CMP: &str = "idx.bounds.cmp";
/// The four names of an array-bounds guard, as one value: every guard that
/// aborts through `axle_panic_oob` reads the same compare, blocks and call.
pub const IDX_BOUNDS_GUARD: GuardLabels<'static> = GuardLabels {
    compare: LL_IDX_BOUNDS_CMP,
    split: SplitLabels {
        abort_block: "idx.bounds.panic",
        ok_block: "idx.bounds.ok",
    },
    abort_call: "idx.bounds.oob",
};
/// The blocks a hoisted precheck wraps its guards in: `idx.nonvacuous` runs
/// them, `idx.nonvacuous.join` is where a loop that never runs skips them.
pub const LL_IDX_NONVACUOUS_BB: &str = "idx.nonvacuous";
pub const LL_IDX_NONVACUOUS_JOIN_BB: &str = "idx.nonvacuous.join";
/// The values a hoisted precheck forms over the nest it covers: each level's
/// last iteration number, and the lowest and highest index the group reaches.
pub const LL_IDX_SPAN_LAST: &str = "idx.span.last";
pub const LL_IDX_SPAN_MIN: &str = "idx.span.min";
pub const LL_IDX_SPAN_MAX: &str = "idx.span.max";
/// A checked bulk copy's report: the shorter of its two lengths, and the
/// index the loop it replaced would have stopped at.
pub const LL_BULK_SHORTER: &str = "bulk.shorter";
pub const LL_BULK_REPORTED: &str = "bulk.reported";
/// A word access into a byte buffer: the buffer's base, the span guard's
/// operands, and the load or store itself.
pub const LL_WORD_BASE: &str = "word.base";
pub const LL_WORD_SPAN: &str = "word.span";
pub const LL_WORD: &str = "word";
/// The checked-narrowing guard a `narrowChecked<T>(x)` emits: one compare
/// per bound the source can miss, each with its own abort block.
pub const LL_NARROW_LO_CMP: &str = "narrow.lo.cmp";
pub const LL_NARROW_HI_CMP: &str = "narrow.hi.cmp";
pub const LL_NARROW_PANIC: &str = "narrow.panic";
pub const LL_NARROW_OK: &str = "narrow.ok";
pub const LL_NARROW_CALL: &str = "narrow.trap";
// Dynamic-array bounds guard: GEP to the `[ capacity | length ]`
// header's length slot (`ptr - 8`) and the load of it.
pub const LL_IDX_LEN_GEP: &str = "idx.len.gep";
pub const LL_IDX_LEN_LOAD: &str = "idx.len";
