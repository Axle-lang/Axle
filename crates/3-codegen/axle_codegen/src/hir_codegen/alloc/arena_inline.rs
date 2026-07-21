//! Inlined arena fast-path — allocation, mark, and reset.
//!
//! `ArenaAlloc`, the entry-block `mark`, and the scope-exit `reset` all
//! lower to bump-pointer / bit-twiddling instructions emitted directly
//! into the caller's IR. The Rust runtime is called only on cold edges:
//! the active chunk being full (allocation), or a chunk/big having been
//! pushed since the mark (reset). The common paths never cross the FFI
//! boundary — the win lands at `-O0`, before any inliner runs.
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
use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicType;
use inkwell::values::{FunctionValue, IntValue, PointerValue};
use inkwell::IntPredicate;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::call_site_basic;
use crate::hir_codegen::optimization::intrinsics::assume::intr_assume;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::runtime::call_builder::RuntimeReturn;
use crate::hir_codegen::{ArenaGlobals, ProgramCodegen};
use crate::labels;
use axle_codegen_kernel::{define_tls_global, expect_int, expect_ptr};

// ─────────────────────────────────────────────────────────────────
// Module-level lazy state
// ─────────────────────────────────────────────────────────────────

/// Lazily create-or-fetch the arena fast-path globals.
/// Idempotent across allocation sites: every `arena_alloc`
/// emission reuses the same `@axle_arena_cursor` etc.
///
/// **INVARIANT — single-module-per-binary.** The kernel gives these
/// globals `internal` linkage, so every Axle binary owns its own arena
/// state. A future multi-TU compilation mode that links several Axle
/// modules together would give each module its own globals,
/// desynchronising the chunk pool from the cursor. Open a follow-up
/// before introducing such a mode.
fn arena_globals<'ctx, 'hir>(cg: &mut ProgramCodegen<'ctx, 'hir>) -> ArenaGlobals<'ctx> {
    if let Some(g) = cg.mcg.arena_globals {
        return g;
    }
    let i64_ty = cg.context.i64_type().as_basic_type_enum();
    let ptr_ty = cg.opaque_ptr_type().as_basic_type_enum();
    let module = &cg.mcg.module;

    let cursor = define_tls_global(module, symbol::ARENA_CURSOR, i64_ty);
    cursor.set_initializer(&cg.context.i64_type().const_zero());

    let chunk_base = define_tls_global(module, symbol::ARENA_CHUNK_BASE, ptr_ty);
    chunk_base.set_initializer(&cg.opaque_ptr_type().const_null());

    let chunk_end = define_tls_global(module, symbol::ARENA_CHUNK_END, i64_ty);
    chunk_end.set_initializer(&cg.context.i64_type().const_zero());

    // Chunk / big-alloc counts — the mirror the mark packs and the reset fast
    // path compares, so neither needs an FFI call. Init 0: before the first
    // `ArenaAlloc` the arena holds no chunks / bigs, matching the runtime.
    let chunks_len = define_tls_global(module, symbol::ARENA_CHUNKS_LEN, i64_ty);
    chunks_len.set_initializer(&cg.context.i64_type().const_zero());

    let bigs_len = define_tls_global(module, symbol::ARENA_BIGS_LEN, i64_ty);
    bigs_len.set_initializer(&cg.context.i64_type().const_zero());

    let g = ArenaGlobals {
        cursor,
        chunk_base,
        chunk_end,
        chunks_len,
        bigs_len,
    };
    cg.mcg.arena_globals = Some(g);
    g
}

/// Declare-or-fetch the `axle_arena_alloc_slow` external function.
/// Signature: `ptr (i64 size, ptr cursor, ptr base, ptr end,
/// ptr chunks_len, ptr bigs_len)` — the last two are written back with the
/// live counts so the inlined mark/reset read them without a call.
fn slow_path_fn<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.opaque_ptr_type();
    let fn_ty = ptr_ty.fn_type(
        &[
            i64_ty.into(),
            ptr_ty.into(),
            ptr_ty.into(),
            ptr_ty.into(),
            ptr_ty.into(),
            ptr_ty.into(),
        ],
        false,
    );
    cg.declare_runtime_fn(symbol::ARENA_ALLOC_SLOW, fn_ty)
}

// ─────────────────────────────────────────────────────────────────
// Per-site emission
// ─────────────────────────────────────────────────────────────────

/// SSA values produced by the bump-pointer prologue, threaded
/// through the fast / slow / merge branches.
struct AllocSites<'ctx> {
    aligned: IntValue<'ctx>,
    new_cur: IntValue<'ctx>,
    fast: BasicBlock<'ctx>,
    slow: BasicBlock<'ctx>,
    done: BasicBlock<'ctx>,
}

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
    let g = arena_globals(cg);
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
    let sh48 = i64_ty.const_int(48, false);
    let sh32 = i64_ty.const_int(32, false);
    let lo_mask = i64_ty.const_int(0xFFFF_FFFF, false);
    let chunks_hi = cg.ir().left_shift(chunks, sh48, labels::LL_NOOP)?;
    let bigs_mid = cg.ir().left_shift(bigs, sh32, labels::LL_NOOP)?;
    let cursor_lo = cg.ir().and(cursor, lo_mask, labels::LL_NOOP)?;
    let hi = cg.ir().or(chunks_hi, bigs_mid, labels::LL_NOOP)?;
    let mark = cg.ir().or(hi, cursor_lo, labels::LL_ARENA_MARK_PACK)?;
    Ok(mark)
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
    let g = arena_globals(cg);

    // Unpack the marked state — the exact inverse of the pack in
    // `emit_arena_mark` / the runtime's slow reset.
    let sh48 = i64_ty.const_int(48, false);
    let sh32 = i64_ty.const_int(32, false);
    let bigs_mask = i64_ty.const_int(0xFFFF, false);
    let lo_mask = i64_ty.const_int(0xFFFF_FFFF, false);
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

    // Fast: bare cursor rewind.
    cg.ir().position(fast);
    cg.ir().store(g.cursor.as_pointer_value(), marked_cursor)?;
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
    cg.ir().br(done)?;

    cg.ir().position(done);
    Ok(())
}

/// Emit the inlined arena fast-path + slow-path branch for one
/// allocation. Returns the resulting `ptr` (phi merge of the two
/// paths).
pub(in crate::hir_codegen) fn emit_arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size_const: IntValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let globals = arena_globals(cg);
    let slow_fn = slow_path_fn(cg)?;
    let sites = emit_bump_check(cg, &globals, size_const)?;
    let fast_end = emit_fast_path(cg, &globals, &sites)?;
    let slow_end = emit_slow_path(cg, &globals, slow_fn, size_const, &sites)?;
    emit_merge_phi(cg, &sites, fast_end, slow_end)
}

/// Prologue: load cursor + chunk_end, compute `(aligned, new_cur)`,
/// branch to fast/slow based on whether the allocation fits.
/// Allocates the three basic blocks and leaves the builder
/// positioned at the entry side of the conditional branch.
fn emit_bump_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    globals: &ArenaGlobals<'ctx>,
    size_const: IntValue<'ctx>,
) -> Result<AllocSites<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let parent_fn = cg
        .ir()
        .insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::ARENA_INLINE_NO_INSERT_BLOCK))?;
    let fast = cg.ir().append_in(parent_fn, labels::LL_ARENA_FAST_BB);
    let slow = cg.ir().append_in(parent_fn, labels::LL_ARENA_SLOW_BB);
    let done = cg.ir().append_in(parent_fn, labels::LL_ARENA_DONE_BB);

    let cur = expect_int(
        cg.ir().load(
            i64_ty,
            globals.cursor.as_pointer_value(),
            labels::LL_ARENA_CUR_LOAD,
        )?,
        "arena cursor is i64",
    )?;
    let align_minus_one = i64_ty.const_int(symbol::ARENA_ALIGN - 1, false);
    let neg_align = i64_ty.const_int(!(symbol::ARENA_ALIGN - 1), false);
    let cur_plus = cg
        .ir()
        .int_add(cur, align_minus_one, labels::LL_ARENA_CUR_BUMPED)?;
    let aligned = cg.ir().and(cur_plus, neg_align, labels::LL_ARENA_ALIGNED)?;
    let new_cur = cg
        .ir()
        .int_add(aligned, size_const, labels::LL_ARENA_NEW_CUR)?;
    let end = expect_int(
        cg.ir().load(
            i64_ty,
            globals.chunk_end.as_pointer_value(),
            labels::LL_ARENA_END_LOAD,
        )?,
        "arena chunk_end is i64",
    )?;
    let fits = cg
        .ir()
        .int_compare(IntPredicate::ULE, new_cur, end, labels::LL_ARENA_FITS)?;
    let br = cg.ir().cond_br(fits, fast, slow)?;
    // The branch is built on `fits` — true is the hot in-chunk path — so
    // the exhaustion profile lands inverted.
    branch_weights::attach_flipped(cg.context, br, BranchProfile::ArenaChunkExhausted)?;

    Ok(AllocSites {
        aligned,
        new_cur,
        fast,
        slow,
        done,
    })
}

/// Fast path: chunk has room. Load `chunk_base`, commit the new
/// cursor, materialise the returned pointer as `chunk_base + aligned`.
fn emit_fast_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    globals: &ArenaGlobals<'ctx>,
    sites: &AllocSites<'ctx>,
) -> Result<(BasicBlock<'ctx>, PointerValue<'ctx>), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    let i8_ty = cg.context.i8_type();
    let assume_fn = intr_assume(cg.context, &cg.mcg.module)?;
    cg.ir().position(sites.fast);
    let base = expect_ptr(
        cg.ir().load(
            ptr_ty,
            globals.chunk_base.as_pointer_value(),
            labels::LL_ARENA_BASE_LOAD,
        )?,
        "arena chunk_base is a pointer",
    )?;
    // `@axle_arena_chunk_base` is mutable so `!invariant.load` would
    // be unsound; but the fits ULE check above implies the chunk was
    // initialised, so `base` is non-null for the duration of the fast
    // path. Telling LLVM via @llvm.assume lets downstream null-check
    // elimination drop any redundant `base != null` guards later.
    let is_nonnull = cg.ir().is_not_null(base, labels::LL_ARENA_BASE_NONNULL)?;
    cg.ir()
        .call(assume_fn, &[is_nonnull.into()], labels::LL_NOOP)?;
    cg.ir()
        .store(globals.cursor.as_pointer_value(), sites.new_cur)?;
    // SAFETY: the `arena.fits` ULE check above guarantees
    // `aligned + size_const <= chunk_end == base + CHUNK_SIZE`, so
    // `base + aligned` stays inside the chunk's allocation —
    // exactly the precondition for `in_bounds_gep`. It stays raw —
    // inkwell marks GEP `unsafe`, which the kernel `#![forbid(unsafe_code)]`s.
    let ptr = unsafe {
        cg.ir()
            .gep_in_bounds(i8_ty, base, &[sites.aligned], labels::LL_ARENA_FAST_PTR)?
    };
    cg.ir().br(sites.done)?;
    // `position_at_end(sites.fast)` then a single un-branched
    // emission means the active block is still `sites.fast`. We
    // return it as the phi predecessor — re-reading the builder's
    // insert block would be a tautology.
    Ok((sites.fast, ptr))
}

/// Slow path: chunk full or uninitialised. Call into the Rust
/// runtime which pops a freelist chunk (or allocates a new one)
/// and writes back the updated cursor / base / end via the global
/// addresses we pass through.
fn emit_slow_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    globals: &ArenaGlobals<'ctx>,
    slow_fn: FunctionValue<'ctx>,
    size_const: IntValue<'ctx>,
    sites: &AllocSites<'ctx>,
) -> Result<(BasicBlock<'ctx>, PointerValue<'ctx>), CodegenError> {
    cg.ir().position(sites.slow);
    let site = cg.ir().call(
        slow_fn,
        &[
            size_const.into(),
            globals.cursor.as_pointer_value().into(),
            globals.chunk_base.as_pointer_value().into(),
            globals.chunk_end.as_pointer_value().into(),
            globals.chunks_len.as_pointer_value().into(),
            globals.bigs_len.as_pointer_value().into(),
        ],
        labels::LL_ARENA_SLOW_PTR,
    )?;
    let ptr = expect_ptr(
        call_site_basic(site).ok_or_else(|| internal_err(msg::ARENA_INLINE_SLOW_VOID))?,
        "arena slow path returns a pointer",
    )?;
    cg.ir().br(sites.done)?;
    Ok((sites.slow, ptr))
}

/// Merge block: phi the fast/slow result and leave the builder
/// positioned at the merge so the surrounding pipeline (zero-init
/// + ctor) emits on the joined path.
fn emit_merge_phi<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: &AllocSites<'ctx>,
    (fast_end, fast_ptr): (BasicBlock<'ctx>, PointerValue<'ctx>),
    (slow_end, slow_ptr): (BasicBlock<'ctx>, PointerValue<'ctx>),
) -> Result<PointerValue<'ctx>, CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    cg.ir().position(sites.done);
    let mut phi = cg.ir().phi_seal(ptr_ty, labels::LL_ARENA_PHI)?;
    phi.add_incoming(&fast_ptr, fast_end)
        .add_incoming(&slow_ptr, slow_end);
    Ok(expect_ptr(
        phi.seal()?,
        "arena fast/slow merge phi joins two pointers",
    )?)
}
