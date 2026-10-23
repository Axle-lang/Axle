//! Inlined arena fast-path — the mark / reset / cursor lifecycle.
//!
//! The entry-block `mark` and the scope-exit `reset` lower to arithmetic emitted
//! into the caller's IR; per-site `ArenaAlloc` bumping lives in the sibling
//! `arena_alloc` module, which reads the globals and cursor slot owned here. The
//! runtime is called only on cold edges: a full chunk (allocation), or a chunk
//! or big allocation pushed since the mark (reset). The common paths never cross
//! the FFI boundary, which pays off at `-O0`, before any inliner runs.
//!
//! ## State (five thread-local module globals, lazily created)
//!
//! ```text
//! @axle_arena_cursor     : i64   byte offset used in the active chunk
//! @axle_arena_chunk_base : ptr   start of the active chunk
//! @axle_arena_chunk_end  : i64   CHUNK_SIZE (offset cap, not an address)
//! @axle_arena_chunks_len : i64   live chunk count     (== state.chunks.len())
//! @axle_arena_bigs_len   : i64   live big-alloc count (== state.big_allocs.len())
//! ```
//!
//! The runtime cannot name these globals (internal linkage), so every
//! slow-path FFI call is handed their addresses and writes them back —
//! that is how the counts stay in lock-step with the Rust chunk table.
//!
//! - **Allocation** (`emit_arena_alloc`): bump `@axle_arena_cursor`; on
//!   `!fits` call `axle_arena_alloc_slow(size, &cursor, &base, &end,
//!   &chunks_len, &bigs_len)`, which swaps a chunk and writes all five back.
//! - **Mark** (`emit_arena_mark`): pure arithmetic, no call — pack
//!   `(chunks << 48) | (bigs << 32) | (cursor & 0xFFFFFFFF)`, the exact
//!   layout the runtime's `axle_arena_mark` produces / `reset_to_mark`
//!   unpacks.
//! - **Reset** (`emit_arena_reset_to_mark`): unpack the marked counts; when
//!   they equal the live count globals the rewind is a bare `store` to
//!   `@axle_arena_cursor`. Only a count mismatch drops to the runtime
//!   `axle_arena_reset_to_mark`, which pops + frees the excess.

use axle_common::abi::symbol;
use axle_common::limits::{
    ARENA_MARK_BIGS_SHIFT, ARENA_MARK_CHUNKS_SHIFT, ARENA_MARK_COUNT_MASK, ARENA_MARK_CURSOR_MASK,
};
use axle_common::IntBits;

use axle_codegen_kernel::compare::{IntCmp, Signedness};
use axle_codegen_kernel::ir::{Addr, Int};
use axle_codegen_kernel::module;
use axle_codegen_kernel::regions::{CondBranch, CondBranchLabels};
use axle_codegen_kernel::widths::SignFill;

use crate::error::CodegenError;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::{ArenaGlobals, ProgramCodegen};
use crate::labels;

/// The two entry-block slots holding the active chunk's start address and its
/// offset cap — the pair [`chunk_slots`] creates and [`refill_chunk_slots`]
/// keeps current. `EmitState` holds one per function; the type lives here,
/// with the mechanism that gives it meaning.
///
/// Named rather than a pair: reading the cap where the base belongs computes
/// `chunk_end + offset` as an address — an allocation handed out past the end
/// of the chunk, with no trap. Each slot is an [`Addr`], so the two hold
/// different types and the swap stops compiling rather than needing the name
/// to be read carefully.
#[derive(Clone, Copy)]
pub(crate) struct ChunkSlots<'ctx> {
    /// Slot holding the chunk's base pointer — the GEP base of the fast path.
    pub(crate) base: Addr<'ctx>,
    /// Slot holding the chunk's offset cap, which the bump check compares the
    /// new cursor against. An *offset*, not an address.
    pub(crate) end: Addr<'ctx>,
}

// ─────────────────────────────────────────────────────────────────
// Module-level lazy state
// ─────────────────────────────────────────────────────────────────

/// The arena fast-path globals, created on first use and shared by every
/// allocation site.
///
/// **INVARIANT — one arena state per binary, not per module.** These five
/// globals are the cursor and the chunk-table mirror that every allocation and
/// every rewind read and write; the Rust chunk pool behind them is one per
/// thread, process-wide. Two modules each holding an `internal` copy would bump
/// two cursors over one pool and hand out overlapping memory, with valid IR and
/// no diagnostic. So the linkage follows the unit's
/// [`GlobalScope`](axle_codegen_kernel::module::GlobalScope): private when one module
/// is the whole binary, and one owner plus N importers when it is not.
pub(super) fn arena_globals<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<ArenaGlobals<'ctx>, CodegenError> {
    if let Some(g) = cg.mcg.arena_globals {
        return Ok(g);
    }
    let scope = cg.opts.unit.shared_state;
    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();
    let module = &cg.mcg.module;

    let cursor = module::get_or_define_tls_global(module, symbol::ARENA_CURSOR, i64_ty, scope)?;
    let chunk_base =
        module::get_or_define_tls_global(module, symbol::ARENA_CHUNK_BASE, ptr_ty, scope)?;
    let chunk_end =
        module::get_or_define_tls_global(module, symbol::ARENA_CHUNK_END, i64_ty, scope)?;
    // The counts mirror the runtime's tables, so mark and reset need no FFI call;
    // they start at 0 like the empty arena.
    let chunks_len =
        module::get_or_define_tls_global(module, symbol::ARENA_CHUNKS_LEN, i64_ty, scope)?;
    let bigs_len = module::get_or_define_tls_global(module, symbol::ARENA_BIGS_LEN, i64_ty, scope)?;

    // An importing unit leaves all five as declarations: an initializer there
    // would be a second definition of the same symbol, and the link would take
    // whichever it saw first.
    if scope.defines_storage() {
        let zero = cg.types().int(IntBits::B64).const_zero();
        cursor.set_initializer(zero);
        chunk_base.set_initializer(cg.pointer_type().const_null());
        chunk_end.set_initializer(zero);
        chunks_len.set_initializer(zero);
        bigs_len.set_initializer(zero);
    }

    // The slot type is named once here and travels with the address.
    let g = ArenaGlobals {
        cursor: Addr::assume(cursor.address(), i64_ty),
        chunk_base: Addr::assume(chunk_base.address(), ptr_ty),
        chunk_end: Addr::assume(chunk_end.address(), i64_ty),
        chunks_len: Addr::assume(chunks_len.address(), i64_ty),
        bigs_len: Addr::assume(bigs_len.address(), i64_ty),
    };
    cg.mcg.arena_globals = Some(g);
    Ok(g)
}

/// Materialise the arena state in the unit that owns it, whether or not this
/// unit allocates.
///
/// The owner is fixed before the partition is known, so it may well emit no
/// `ArenaAlloc` at all — and the importers' declarations have to resolve
/// against something. Creating the definitions unconditionally is what makes
/// the owner's role independent of which bodies it drew.
pub(in crate::hir_codegen) fn define_shared_state(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    arena_globals(cg).map(|_| ())
}

// ─────────────────────────────────────────────────────────────────
// Mark / reset / cursor lifecycle
// ─────────────────────────────────────────────────────────────────

/// The arena mark of a scope: `(chunks << 48) | (bigs << 32) | (cursor &
/// 0xFFFFFFFF)`, packed from the globals with no FFI call. Paired with
/// [`emit_arena_reset_to_mark`] at every exit edge of a function body
/// (`HirFunction::uses_arena`) or a per-iteration arena loop body
/// (`HirLoopMeta::arena_per_iteration`).
///
/// The layout is the contract the runtime's `axle_arena_mark` produces and
/// `axle_arena_reset_to_mark` unpacks. The globals are created here rather than
/// probed for: a mark before the module's first `ArenaAlloc` would otherwise
/// bake constant `0`s into the mark and rewind the enclosing scope.
pub(in crate::hir_codegen) fn emit_arena_mark<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let g = arena_globals(cg)?;
    let cursor = cg
        .ir()
        .load_int_at(g.cursor, labels::LL_ARENA_MARK_CUR_LOAD)?;
    let chunks = cg
        .ir()
        .load_int_at(g.chunks_len, labels::LL_ARENA_MARK_CHUNKS_LOAD)?;
    let bigs = cg
        .ir()
        .load_int_at(g.bigs_len, labels::LL_ARENA_MARK_BIGS_LOAD)?;
    let sh48 = i64_ty.const_bits(ARENA_MARK_CHUNKS_SHIFT as u64, SignFill::Zeroed);
    let sh32 = i64_ty.const_bits(ARENA_MARK_BIGS_SHIFT as u64, SignFill::Zeroed);
    let lo_mask = i64_ty.const_bits(ARENA_MARK_CURSOR_MASK, SignFill::Zeroed);
    let chunks_hi = cg
        .ir()
        .left_shift(chunks, sh48, labels::LL_ARENA_MARK_CHUNKS_HI)?;
    let bigs_mid = cg
        .ir()
        .left_shift(bigs, sh32, labels::LL_ARENA_MARK_BIGS_MID)?;
    let cursor_lo = cg
        .ir()
        .and(cursor, lo_mask, labels::LL_ARENA_MARK_CURSOR_LO)?;
    let hi = cg.ir().or(chunks_hi, bigs_mid, labels::LL_ARENA_MARK_HI)?;
    let mark = cg.ir().or(hi, cursor_lo, labels::LL_ARENA_MARK_PACK)?;
    // The fast path bumps this promotable slot instead of `@axle_arena_cursor`,
    // so a call-free loop carries no thread-local store; the global is synced
    // only at barriers (`sync_arena_cursor`).
    let slot = cg
        .ir()
        .slot_in_entry(i64_ty, labels::LL_ARENA_CURSOR_SLOT)?;
    cg.ir().store_at(slot, cursor)?;
    cg.state.bindings.arena_cursor_slot = Some(slot);
    // Same for the chunk's base and cap, whose loads would repeat per iteration.
    chunk_slots(cg)?;
    Ok(mark)
}

/// The entry slots caching the active chunk's base and offset cap, seeded from
/// the globals at the current position.
///
/// Created together and refilled together by [`refill_chunk_slots`]: a base
/// cached against a cap that is not its own would allocate past the end of a
/// chunk.
pub(super) fn chunk_slots<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<ChunkSlots<'ctx>, CodegenError> {
    if let Some(slots) = cg.state.bindings.arena_chunk_slots {
        return Ok(slots);
    }
    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();
    let base = cg.ir().slot_in_entry(ptr_ty, labels::LL_ARENA_BASE_SLOT)?;
    let end = cg.ir().slot_in_entry(i64_ty, labels::LL_ARENA_END_SLOT)?;
    let slots = ChunkSlots { base, end };
    cg.state.bindings.arena_chunk_slots = Some(slots);
    refill_chunk_slots(cg)?;
    Ok(slots)
}

/// Reloads the chunk base / cap slots from their globals.
///
/// They are cached because the globals' addresses are handed to
/// `axle_arena_alloc_slow` and the loop stores through arena pointers, so alias
/// analysis must assume a store rewrote them and LLVM cannot hoist the loads out
/// of an allocation loop. In slots whose address never escapes, `mem2reg`
/// promotes them to φs.
///
/// Called wherever the **runtime** can have swapped the active chunk: the inlined
/// slow path, the cold reset branch and after any call. The fast path never
/// writes them, so nothing else invalidates them.
///
/// The after-a-call refill is conservative towards correctness: assuming a
/// callee restores the chunk it found would rest on several runtime invariants,
/// while the refill costs two loads per call site and nothing in a call-free
/// loop.
pub(in crate::hir_codegen) fn refill_chunk_slots(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    let Some(slots) = cg.state.bindings.arena_chunk_slots else {
        return Ok(());
    };
    let g = arena_globals(cg)?;
    let base = cg.ir().load_at(g.chunk_base, labels::LL_ARENA_BASE_LOAD)?;
    cg.ir().store_at(slots.base, base)?;
    let end = cg.ir().load_at(g.chunk_end, labels::LL_ARENA_END_LOAD)?;
    cg.ir().store_at(slots.end, end)?;
    Ok(())
}

/// The entry slot holding this scope's bump cursor. [`emit_arena_mark`] creates
/// it; the lazy path (an allocation with no mark, which `uses_arena` rules out)
/// seeds it from `@axle_arena_cursor`.
pub(super) fn cursor_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<Addr<'ctx>, CodegenError> {
    if let Some(slot) = cg.state.bindings.arena_cursor_slot {
        return Ok(slot);
    }
    let i64_ty = cg.types().int(IntBits::B64);
    let g = arena_globals(cg)?;
    let slot = cg
        .ir()
        .slot_in_entry(i64_ty, labels::LL_ARENA_CURSOR_SLOT)?;
    let inherited = cg.ir().load_int_at(g.cursor, labels::LL_ARENA_CUR_LOAD)?;
    cg.ir().store_at(slot, inherited)?;
    cg.state.bindings.arena_cursor_slot = Some(slot);
    Ok(slot)
}

/// Writes the bump-cursor slot back to `@axle_arena_cursor` so a callee's mark
/// observes the current position. A no-op when the function took no mark.
///
/// **Load-bearing for memory safety.** The fast path bumps the slot, so between
/// allocations the global is stale; a callee marks the global and rewinds to it,
/// and would otherwise allocate over this frame's live arena objects. Called
/// before every user / runtime call in an arena-using function, and before a
/// park: a park moves the globals onto the context being left, so an unflushed
/// slot parks a cursor this frame has already bumped past. `chunk_base` /
/// `chunk_end` need no sync, since only the runtime writes them.
pub(in crate::hir_codegen) fn sync_arena_cursor(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    let Some(slot) = cg.state.bindings.arena_cursor_slot else {
        return Ok(());
    };
    let g = arena_globals(cg)?;
    let cur = cg.ir().load_int_at(slot, labels::LL_ARENA_CUR_LOAD)?;
    cg.ir().store_at(g.cursor, cur)?;
    Ok(())
}

/// Rewinds the arena to `mark`.
///
/// When the live chunk and big counts equal the marked ones (the scope allocated
/// within the chunk active at the mark), it is a bare store of the marked cursor
/// with no FFI call. Otherwise the cold path calls `axle_arena_reset_to_mark`,
/// which frees the excess and writes all five globals back.
pub(in crate::hir_codegen) fn emit_arena_reset_to_mark<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    mark: Int<'ctx>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let g = arena_globals(cg)?;

    // Inverse of the pack in `emit_arena_mark`.
    let sh48 = i64_ty.const_bits(ARENA_MARK_CHUNKS_SHIFT as u64, SignFill::Zeroed);
    let sh32 = i64_ty.const_bits(ARENA_MARK_BIGS_SHIFT as u64, SignFill::Zeroed);
    let bigs_mask = i64_ty.const_bits(ARENA_MARK_COUNT_MASK, SignFill::Zeroed);
    let lo_mask = i64_ty.const_bits(ARENA_MARK_CURSOR_MASK, SignFill::Zeroed);
    let marked_chunks = cg.ir().right_shift(
        mark,
        sh48,
        Signedness::Unsigned,
        labels::LL_ARENA_RESET_MARKED_CHUNKS,
    )?;
    let bigs_shifted = cg.ir().right_shift(
        mark,
        sh32,
        Signedness::Unsigned,
        labels::LL_ARENA_RESET_BIGS_SHIFTED,
    )?;
    let marked_bigs = cg
        .ir()
        .and(bigs_shifted, bigs_mask, labels::LL_ARENA_RESET_MARKED_BIGS)?;
    let marked_cursor = cg
        .ir()
        .and(mark, lo_mask, labels::LL_ARENA_RESET_MARKED_CURSOR)?;

    let cur_chunks = cg
        .ir()
        .load_int_at(g.chunks_len, labels::LL_ARENA_RESET_CUR_CHUNKS)?;
    let cur_bigs = cg
        .ir()
        .load_int_at(g.bigs_len, labels::LL_ARENA_RESET_CUR_BIGS)?;
    let chunks_eq = cg.ir().int_compare(
        IntCmp::Eq,
        cur_chunks,
        marked_chunks,
        labels::LL_ARENA_RESET_CHUNKS_EQ,
    )?;
    let bigs_eq = cg.ir().int_compare(
        IntCmp::Eq,
        cur_bigs,
        marked_bigs,
        labels::LL_ARENA_RESET_BIGS_EQ,
    )?;
    let unchanged = cg
        .ir()
        .cond_and(chunks_eq, bigs_eq, labels::LL_ARENA_RESET_UNCHANGED)?;

    let paths = CondBranch::open(
        &cg.ir(),
        unchanged,
        CondBranchLabels {
            then: labels::LL_ARENA_RESET_FAST_BB,
            els: labels::LL_ARENA_RESET_SLOW_BB,
            join: labels::LL_ARENA_RESET_DONE_BB,
        },
    )?;
    // `unchanged` true is the hot rewind, so the profile lands inverted, as on
    // the allocation's `fits` branch.
    branch_weights::attach_flipped(cg.md(), paths.branch(), BranchProfile::ArenaChunkExhausted)?;

    let slot = cg.state.bindings.arena_cursor_slot;

    // Rewind the global (for the caller) and the slot (for the next iteration
    // of a per-loop scope).
    cg.ir().store_at(g.cursor, marked_cursor)?;
    if let Some(slot) = slot {
        cg.ir().store_at(slot, marked_cursor)?;
    }
    let paths = paths.otherwise(&cg.ir(), None)?;

    RuntimeCall::new(cg, symbol::ARENA_RESET_TO_MARK)
        .arg(mark)
        .arg(g.cursor.ptr())
        .arg(g.chunk_base.ptr())
        .arg(g.chunk_end.ptr())
        .arg(g.chunks_len.ptr())
        .arg(g.bigs_len.ptr())
        .build(labels::LL_ARENA_RESET_TO_MARK_CALL)?;
    // The runtime rewound the global; reload the slot from it.
    if let Some(slot) = slot {
        let rewound = cg.ir().load_int_at(g.cursor, labels::LL_ARENA_CUR_LOAD)?;
        cg.ir().store_at(slot, rewound)?;
    }
    // Excess chunks were popped, so the cached base / cap may be stale.
    refill_chunk_slots(cg)?;
    paths.close(&cg.ir())?;
    Ok(())
}
