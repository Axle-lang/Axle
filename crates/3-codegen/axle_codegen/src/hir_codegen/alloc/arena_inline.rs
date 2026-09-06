//! Inlined arena fast-path — the mark / reset / cursor lifecycle.
//!
//! The entry-block `mark` and the scope-exit `reset` lower to
//! bump-pointer / bit-twiddling instructions emitted directly into the
//! caller's IR; per-site `ArenaAlloc` bumping lives in the sibling
//! `arena_alloc` module, which reads the globals + cursor slot owned
//! here. The Rust runtime is called only on cold edges: the active chunk
//! being full (allocation), or a chunk/big having been pushed since the
//! mark (reset). The common paths never cross the FFI boundary — the win
//! lands at `-O0`, before any inliner runs.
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
//!   they still equal the live count globals the rewind is a bare `store` to
//!   `@axle_arena_cursor`. Only a count mismatch drops to the runtime
//!   `axle_arena_reset_to_mark`, which pops + frees the excess.

use axle_common::abi::symbol;
use axle_common::limits::{
    ARENA_MARK_BIGS_SHIFT, ARENA_MARK_CHUNKS_SHIFT, ARENA_MARK_COUNT_MASK, ARENA_MARK_CURSOR_MASK,
};
use inkwell::types::BasicType;
use inkwell::values::{IntValue, PointerValue};
use inkwell::IntPredicate;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::runtime::call_builder::RuntimeReturn;
use crate::hir_codegen::{ArenaGlobals, ProgramCodegen};
use crate::labels;
use axle_codegen_kernel::{expect_int, get_or_define_tls_global};

/// The two entry-block slots holding the active chunk's start address and its
/// offset cap — the pair [`chunk_slots`] creates and [`refill_chunk_slots`]
/// keeps current. `EmitState` holds one per function; the type lives here,
/// with the mechanism that gives it meaning.
///
/// Named rather than a `(PointerValue, PointerValue)`: both are slot pointers,
/// so only position would tell them apart at a call site, and reading the cap
/// where the base belongs computes `chunk_end + offset` as an address — an
/// allocation handed out past the end of the chunk, with no trap.
#[derive(Clone, Copy)]
pub(crate) struct ChunkSlots<'ctx> {
    /// Slot holding the chunk's base pointer — the GEP base of the fast path.
    pub(crate) base: PointerValue<'ctx>,
    /// Slot holding the chunk's offset cap, which the bump check compares the
    /// new cursor against. An *offset*, not an address.
    pub(crate) end: PointerValue<'ctx>,
}

// ─────────────────────────────────────────────────────────────────
// Module-level lazy state
// ─────────────────────────────────────────────────────────────────

/// Lazily create-or-fetch the arena fast-path globals.
/// Idempotent across allocation sites: every `arena_alloc`
/// emission reuses the same `@axle_arena_cursor` etc.
///
/// **INVARIANT — one arena state per binary, not per module.** These five
/// globals are the cursor and the chunk-table mirror that every allocation and
/// every rewind read and write; the Rust chunk pool behind them is one per
/// thread, process-wide. Two modules each holding an `internal` copy would bump
/// two cursors over one pool and hand out overlapping memory, with valid IR and
/// no diagnostic. So the linkage follows the unit's
/// [`GlobalScope`](axle_codegen_kernel::GlobalScope): private when one module
/// is the whole binary, and one owner plus N importers when it is not.
pub(super) fn arena_globals<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<ArenaGlobals<'ctx>, CodegenError> {
    if let Some(g) = cg.mcg.arena_globals {
        return Ok(g);
    }
    let scope = cg.opts.unit.shared_state;
    let i64_ty = cg.context.i64_type().as_basic_type_enum();
    let ptr_ty = cg.opaque_ptr_type().as_basic_type_enum();
    let module = &cg.mcg.module;

    let cursor = get_or_define_tls_global(module, symbol::ARENA_CURSOR, i64_ty, scope)?;
    let chunk_base = get_or_define_tls_global(module, symbol::ARENA_CHUNK_BASE, ptr_ty, scope)?;
    let chunk_end = get_or_define_tls_global(module, symbol::ARENA_CHUNK_END, i64_ty, scope)?;
    // Chunk / big-alloc counts — the mirror the mark packs and the reset fast
    // path compares, so neither needs an FFI call. Init 0: before the first
    // `ArenaAlloc` the arena holds no chunks / bigs, matching the runtime.
    let chunks_len = get_or_define_tls_global(module, symbol::ARENA_CHUNKS_LEN, i64_ty, scope)?;
    let bigs_len = get_or_define_tls_global(module, symbol::ARENA_BIGS_LEN, i64_ty, scope)?;

    // An importing unit leaves all five as declarations: an initializer there
    // would be a second definition of the same symbol, and the link would take
    // whichever it saw first.
    if scope.defines_storage() {
        cursor.set_initializer(&cg.context.i64_type().const_zero());
        chunk_base.set_initializer(&cg.opaque_ptr_type().const_null());
        chunk_end.set_initializer(&cg.context.i64_type().const_zero());
        chunks_len.set_initializer(&cg.context.i64_type().const_zero());
        bigs_len.set_initializer(&cg.context.i64_type().const_zero());
    }

    let g = ArenaGlobals {
        cursor,
        chunk_base,
        chunk_end,
        chunks_len,
        bigs_len,
    };
    cg.mcg.arena_globals = Some(g);
    Ok(g)
}

/// Materialise the arena state in the unit that owns it, whether or not this
/// unit allocates.
///
/// The owner is fixed before the partition is known, so it may well emit no
/// `ArenaAlloc` at all — and the importers' declarations still have to resolve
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

/// Emit the inlined arena mark: `mark = (chunks << 48) | (bigs << 32) |
/// (cursor & 0xFFFFFFFF)`, packed from the three globals with no FFI call.
/// Paired with [`emit_arena_reset_to_mark`] at every exit edge of the scope
/// being marked — a function body (`HirFunction::uses_arena`) or a
/// per-iteration-arena-scoped loop body (`HirLoopMeta::arena_per_iteration`).
///
/// The packed layout is the exact contract the runtime's `axle_arena_mark`
/// produces and `axle_arena_reset_to_mark` unpacks. Creating the globals
/// here rather than probing for them is load-bearing: a mark that precedes
/// the module's first `ArenaAlloc` would otherwise find no globals and bake
/// constant `0`s into the mark, rewinding the enclosing scope.
pub(in crate::hir_codegen) fn emit_arena_mark<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let g = arena_globals(cg)?;
    let cursor = expect_int(
        cg.ir().load(
            i64_ty,
            g.cursor.as_pointer_value(),
            labels::LL_ARENA_MARK_CUR_LOAD,
        )?,
        "arena cursor global is an i64",
    )?;
    let chunks = expect_int(
        cg.ir()
            .load(i64_ty, g.chunks_len.as_pointer_value(), labels::LL_NOOP)?,
        "arena chunks_len global is an i64",
    )?;
    let bigs = expect_int(
        cg.ir()
            .load(i64_ty, g.bigs_len.as_pointer_value(), labels::LL_NOOP)?,
        "arena bigs_len global is an i64",
    )?;
    // mark = (chunks << 48) | (bigs << 32) | (cursor & 0xFFFFFFFF).
    // The runtime's `axle_arena_reset_to_mark` unpacks the same layout; the
    // packing/unpacking constants are the two halves of one contract.
    let sh48 = i64_ty.const_int(ARENA_MARK_CHUNKS_SHIFT as u64, false);
    let sh32 = i64_ty.const_int(ARENA_MARK_BIGS_SHIFT as u64, false);
    let lo_mask = i64_ty.const_int(ARENA_MARK_CURSOR_MASK, false);
    let chunks_hi = cg.ir().left_shift(chunks, sh48, labels::LL_NOOP)?;
    let bigs_mid = cg.ir().left_shift(bigs, sh32, labels::LL_NOOP)?;
    let cursor_lo = cg.ir().and(cursor, lo_mask, labels::LL_NOOP)?;
    let hi = cg.ir().or(chunks_hi, bigs_mid, labels::LL_NOOP)?;
    let mark = cg.ir().or(hi, cursor_lo, labels::LL_ARENA_MARK_PACK)?;
    // Create the bump-cursor slot, seeded with the inherited cursor. The fast
    // path bumps this entry `alloca` (mem2reg promotes it to registers / φs)
    // instead of `@axle_arena_cursor`, so a call-free loop carries no
    // thread-local store; the global is synced only at barriers.
    let slot = cg
        .ir()
        .alloca_in_entry(i64_ty, labels::LL_ARENA_CURSOR_SLOT)?;
    cg.ir().store(slot, cursor)?;
    cg.state.bindings.arena_cursor_slot = Some(slot);
    // Same discipline for the chunk's base / cap, whose loads the fast path
    // would otherwise repeat every iteration.
    chunk_slots(cg)?;
    Ok(mark)
}

/// Get-or-create the entry `alloca`s holding the active chunk's base pointer
/// and offset cap, seeded from the globals at the current position.
///
/// Mirrors [`cursor_slot`], and mirrors it deliberately: the two answer the
/// same question about the same chunk, and a base cached against a cap that is
/// not its own would allocate past the end of a chunk. Created together, and
/// refilled together by [`refill_chunk_slots`], so the pair cannot skew.
pub(super) fn chunk_slots<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<ChunkSlots<'ctx>, CodegenError> {
    if let Some(slots) = cg.state.bindings.arena_chunk_slots {
        return Ok(slots);
    }
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.opaque_ptr_type();
    let base = cg
        .ir()
        .alloca_in_entry(ptr_ty, labels::LL_ARENA_BASE_SLOT)?;
    let end = cg.ir().alloca_in_entry(i64_ty, labels::LL_ARENA_END_SLOT)?;
    let slots = ChunkSlots { base, end };
    cg.state.bindings.arena_chunk_slots = Some(slots);
    refill_chunk_slots(cg)?;
    Ok(slots)
}

/// Reload the chunk base / cap slots from their globals.
///
/// Why they are cached at all: LLVM cannot hoist these two thread-local loads
/// out of an allocation loop on its own, at any level. The globals' addresses
/// are handed to `axle_arena_alloc_slow`, and the loop stores through arena
/// pointers, so alias analysis must assume a store may have written them — a
/// call-free loop reloaded both every iteration. In slots whose address never
/// escapes, `mem2reg` promotes them to φs and the fast path becomes register
/// arithmetic.
///
/// Called at every point the **runtime** can have swapped the active chunk:
/// the inlined slow path, the cold reset branch, and after any call. The fast
/// path never writes these two, so nothing else can invalidate them.
///
/// The after-a-call refill is the conservative choice, and deliberately so. One
/// could argue a callee always leaves them as it found them — it marks at
/// entry, and a chunk swap bumps `chunks_len`, so its own reset takes the cold
/// branch and restores the pre-call chunk. That argument is sound and rests on
/// four separate invariants, one of which (`axle_arena_reset` zeroing all three
/// globals) the runtime header marks as bypassable by design. Re-loading costs
/// exactly the two loads this frame emits today at every call site, and the win
/// this exists for is the call-free loop, where it costs nothing at all.
pub(in crate::hir_codegen) fn refill_chunk_slots(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    let Some(slots) = cg.state.bindings.arena_chunk_slots else {
        return Ok(());
    };
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.opaque_ptr_type();
    let g = arena_globals(cg)?;
    let base = cg.ir().load(
        ptr_ty,
        g.chunk_base.as_pointer_value(),
        labels::LL_ARENA_BASE_LOAD,
    )?;
    cg.ir().store(slots.base, base)?;
    let end = cg.ir().load(
        i64_ty,
        g.chunk_end.as_pointer_value(),
        labels::LL_ARENA_END_LOAD,
    )?;
    cg.ir().store(slots.end, end)?;
    Ok(())
}

/// Get-or-create the entry `alloca` holding this scope's bump cursor. Normally
/// created by [`emit_arena_mark`]; the lazy path (an alloc with no mark, not
/// expected since `uses_arena` implies a mark) seeds it from
/// `@axle_arena_cursor` at the current position.
pub(super) fn cursor_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    if let Some(slot) = cg.state.bindings.arena_cursor_slot {
        return Ok(slot);
    }
    let i64_ty = cg.context.i64_type();
    let g = arena_globals(cg)?;
    let slot = cg
        .ir()
        .alloca_in_entry(i64_ty, labels::LL_ARENA_CURSOR_SLOT)?;
    let inherited = expect_int(
        cg.ir().load(
            i64_ty,
            g.cursor.as_pointer_value(),
            labels::LL_ARENA_CUR_LOAD,
        )?,
        "arena cursor global is an i64",
    )?;
    cg.ir().store(slot, inherited)?;
    cg.state.bindings.arena_cursor_slot = Some(slot);
    Ok(slot)
}

/// Refresh `@axle_arena_cursor` from the bump-cursor slot so a callee's mark
/// observes the current bump position.
///
/// **Load-bearing for memory safety.** The fast path bumps the slot, not the
/// global, so between allocations the global is stale. A callee marks the
/// global, allocates from there, then rewinds to its mark on exit — so it must
/// mark the *current* cursor, or it would allocate over this frame's live arena
/// objects. Called before every user / runtime call in an arena-using function.
/// `chunk_base` / `chunk_end` need no sync: the runtime (never the inlined fast
/// path) writes them, so the global stays current. A no-op when the function
/// took no mark.
pub(in crate::hir_codegen) fn sync_arena_cursor(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    let Some(slot) = cg.state.bindings.arena_cursor_slot else {
        return Ok(());
    };
    let i64_ty = cg.context.i64_type();
    let g = arena_globals(cg)?;
    let cur = expect_int(
        cg.ir().load(i64_ty, slot, labels::LL_ARENA_CUR_LOAD)?,
        "arena cursor slot is i64",
    )?;
    cg.ir().store(g.cursor.as_pointer_value(), cur)?;
    Ok(())
}

/// Emit the inlined reset-to-mark.
///
/// The common case — the arena scope allocated only within the chunk that was
/// active at the mark — is a bare cursor rewind with no FFI call: unpack the
/// marked `(chunks, bigs, cursor)`, and if the live chunk / big counts still
/// equal the marked ones, `store marked_cursor → @axle_arena_cursor`. Only when
/// a chunk swap or a big allocation happened since the mark (counts differ) does
/// the cold path call `axle_arena_reset_to_mark(mark, cursor, base, end,
/// chunks_len, bigs_len)`, which pops + frees the excess and writes every global
/// (cursor/base/end and the two counts) back to the marked state.
pub(in crate::hir_codegen) fn emit_arena_reset_to_mark<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    mark: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let g = arena_globals(cg)?;

    // Unpack the marked state — the exact inverse of the pack in
    // `emit_arena_mark` / the runtime's slow reset.
    let sh48 = i64_ty.const_int(ARENA_MARK_CHUNKS_SHIFT as u64, false);
    let sh32 = i64_ty.const_int(ARENA_MARK_BIGS_SHIFT as u64, false);
    let bigs_mask = i64_ty.const_int(ARENA_MARK_COUNT_MASK, false);
    let lo_mask = i64_ty.const_int(ARENA_MARK_CURSOR_MASK, false);
    let marked_chunks = cg.ir().right_shift(mark, sh48, false, labels::LL_NOOP)?;
    let bigs_shifted = cg.ir().right_shift(mark, sh32, false, labels::LL_NOOP)?;
    let marked_bigs = cg.ir().and(bigs_shifted, bigs_mask, labels::LL_NOOP)?;
    let marked_cursor = cg.ir().and(mark, lo_mask, labels::LL_NOOP)?;

    let cur_chunks = expect_int(
        cg.ir()
            .load(i64_ty, g.chunks_len.as_pointer_value(), labels::LL_NOOP)?,
        "arena chunks_len global is an i64",
    )?;
    let cur_bigs = expect_int(
        cg.ir()
            .load(i64_ty, g.bigs_len.as_pointer_value(), labels::LL_NOOP)?,
        "arena bigs_len global is an i64",
    )?;
    let chunks_eq =
        cg.ir()
            .int_compare(IntPredicate::EQ, cur_chunks, marked_chunks, labels::LL_NOOP)?;
    let bigs_eq = cg
        .ir()
        .int_compare(IntPredicate::EQ, cur_bigs, marked_bigs, labels::LL_NOOP)?;
    let unchanged = cg
        .ir()
        .and(chunks_eq, bigs_eq, labels::LL_ARENA_RESET_UNCHANGED)?;

    let parent_fn = cg
        .ir()
        .insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::ARENA_INLINE_NO_INSERT_BLOCK))?;
    let fast = cg.ir().append_in(parent_fn, labels::LL_ARENA_RESET_FAST_BB);
    let slow = cg.ir().append_in(parent_fn, labels::LL_ARENA_RESET_SLOW_BB);
    let done = cg.ir().append_in(parent_fn, labels::LL_ARENA_RESET_DONE_BB);
    let br = cg.ir().cond_br(unchanged, fast, slow)?;
    // `unchanged` true is the hot rewind; the cold free path lands on the
    // false edge — same inverted shape as the alloc's `fits` branch.
    branch_weights::attach_flipped(cg.context, br, BranchProfile::ArenaChunkExhausted)?;

    let slot = cg.state.bindings.arena_cursor_slot;

    // Fast: bare cursor rewind. Rewind the global (for the caller) and the
    // slot (for a post-reset alloc, e.g. a per-loop scope's next iteration).
    cg.ir().position(fast);
    cg.ir().store(g.cursor.as_pointer_value(), marked_cursor)?;
    if let Some(slot) = slot {
        cg.ir().store(slot, marked_cursor)?;
    }
    cg.ir().br(done)?;

    // Slow: hand the whole reset to the runtime, which frees the excess
    // chunks/bigs and writes every global back — including the two counts.
    cg.ir().position(slow);
    RuntimeCall::new(cg, symbol::ARENA_RESET_TO_MARK, RuntimeReturn::Void)
        .arg_int(mark)
        .arg_ptr(g.cursor.as_pointer_value())
        .arg_ptr(g.chunk_base.as_pointer_value())
        .arg_ptr(g.chunk_end.as_pointer_value())
        .arg_ptr(g.chunks_len.as_pointer_value())
        .arg_ptr(g.bigs_len.as_pointer_value())
        .build(labels::LL_ARENA_RESET_TO_MARK_CALL)?;
    // The runtime rewound `@axle_arena_cursor`; reload the slot from it.
    if let Some(slot) = slot {
        let rewound = expect_int(
            cg.ir().load(
                i64_ty,
                g.cursor.as_pointer_value(),
                labels::LL_ARENA_CUR_LOAD,
            )?,
            "arena cursor global is an i64",
        )?;
        cg.ir().store(slot, rewound)?;
    }
    // It also popped the excess chunks, so the active chunk — and with it the
    // base / cap the fast path caches — is no longer the one the slots hold.
    refill_chunk_slots(cg)?;
    cg.ir().br(done)?;

    cg.ir().position(done);
    Ok(())
}
