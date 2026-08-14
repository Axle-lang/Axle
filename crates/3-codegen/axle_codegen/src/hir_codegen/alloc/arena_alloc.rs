//! Inlined arena allocation — the per-site bump-pointer fast path.
//!
//! One `ArenaAlloc` lowers to a bump of the mem2reg-promoted cursor slot
//! (`arena_inline::cursor_slot`) plus a `fits` check against the active
//! chunk's `@axle_arena_chunk_end`. The hot path never crosses the FFI
//! boundary: only a full chunk drops to `axle_arena_alloc_slow`, which
//! swaps a chunk and writes the five arena globals back. The mark/reset
//! lifecycle that brackets these allocations lives in the sibling
//! `arena_inline` module, which also owns the shared globals + cursor
//! slot this path reads through `super::`.

use axle_common::abi::symbol;
use inkwell::basic_block::BasicBlock;
use inkwell::values::{FunctionValue, IntValue, PointerValue};
use inkwell::IntPredicate;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::arena_inline::{
    arena_globals, chunk_slots, cursor_slot, refill_chunk_slots,
};
use crate::hir_codegen::ctx::llvm_helpers::call_site_basic;
use crate::hir_codegen::optimization::intrinsics::assume::intr_assume;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::{ArenaGlobals, ProgramCodegen};
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr, Diamond};

/// SSA values produced by the bump-pointer prologue, threaded
/// through the fast / slow / merge branches.
struct AllocSites<'ctx> {
    aligned: IntValue<'ctx>,
    new_cur: IntValue<'ctx>,
    fast: BasicBlock<'ctx>,
    slow: BasicBlock<'ctx>,
    done: BasicBlock<'ctx>,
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

/// Emit the inlined arena fast-path + slow-path branch for one
/// allocation. Returns the resulting `ptr` (phi merge of the two
/// paths). `align` is the object's ABI alignment; the bump rounds the
/// cursor up to it (clamped to `ARENA_ALIGN`, the maximum the chunk base
/// guarantees) so a small leaf packs at its natural stride.
pub(in crate::hir_codegen) fn emit_arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size_const: IntValue<'ctx>,
    align: u32,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let globals = arena_globals(cg)?;
    let slow_fn = slow_path_fn(cg)?;
    let slot = cursor_slot(cg)?;
    // The chunk base is aligned to `ARENA_ALIGN`, so an offset aligned to
    // any power of two ≤ that yields a correctly-aligned pointer; clamp the
    // object's ABI alignment there and floor at 1.
    let align = (align as u64).clamp(1, symbol::ARENA_ALIGN);
    let sites = emit_bump_check(cg, size_const, align, slot)?;
    let fast_end = emit_fast_path(cg, &sites, slot)?;
    let slow_end = emit_slow_path(cg, &globals, slow_fn, size_const, &sites, slot)?;
    emit_merge_phi(cg, &sites, fast_end, slow_end)
}

/// Prologue: read cursor + chunk cap from their hot slots, compute
/// `(aligned, new_cur)`, branch to fast/slow based on whether the allocation
/// fits. Allocates the three basic blocks and leaves the builder positioned at
/// the entry side of the conditional branch.
///
/// ## Why the `+ (align-1) & ~(align-1)` round-up stays
///
/// It looks redundant — every writer of the cursor leaves it a multiple of
/// *some* site's alignment — and it is not, because `align` is **per site**:
/// `emit_arena_alloc` takes `abi_alignment(st)` clamped to `ARENA_ALIGN`. After
/// a `class P { var a : i32 }` the cursor is `4·k`, and a following `class Q`
/// holding an `i64` needs this `and` or it hands back a misaligned slot.
///
/// The only sound elision would rest on a whole-module floor `min` over every
/// arena site's clamped alignment — not a local fact (the reaching definitions
/// of the cursor include the entry mark and the slow-path load, both opaque),
/// not one codegen may derive (CONV-001), and not one sema can compute, since
/// it is an LLVM-layout fact. Two instructions per allocation do not repay a
/// whole-program analysis whose failure mode is a misaligned store. Always
/// rounding the *size* up to `ARENA_ALIGN` instead is the packing this code
/// deliberately gave up: a `{ i64 }` leaf packs at an 8-byte stride, and forcing
/// 16 would cost a third of `arena_micro`'s 24-byte nodes.
fn emit_bump_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size_const: IntValue<'ctx>,
    align: u64,
    slot: PointerValue<'ctx>,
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

    // Cursor from the mem2reg-promoted slot, not the thread-local global.
    let cur = expect_int(
        cg.ir().load(i64_ty, slot, labels::LL_ARENA_CUR_LOAD)?,
        "arena cursor slot is i64",
    )?;
    let align_minus_one = i64_ty.const_int(align - 1, false);
    let neg_align = i64_ty.const_int(!(align - 1), false);
    let cur_plus = cg
        .ir()
        .int_add(cur, align_minus_one, labels::LL_ARENA_CUR_BUMPED)?;
    let aligned = cg.ir().and(cur_plus, neg_align, labels::LL_ARENA_ALIGNED)?;
    let new_cur = cg
        .ir()
        .int_add(aligned, size_const, labels::LL_ARENA_NEW_CUR)?;
    // From the hot slot, not `@axle_arena_chunk_end`: the runtime is the only
    // writer, so a call-free loop reads one φ instead of a thread-local load
    // per iteration (`arena_inline::chunk_slots`).
    let end_slot = chunk_slots(cg)?.end;
    let end = expect_int(
        cg.ir().load(i64_ty, end_slot, labels::LL_ARENA_END_LOAD)?,
        "arena chunk_end slot is i64",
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

/// Fast path: chunk has room. Read the chunk base from its hot slot, commit the
/// new cursor, materialise the returned pointer as `chunk_base + aligned`.
fn emit_fast_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: &AllocSites<'ctx>,
    slot: PointerValue<'ctx>,
) -> Result<(BasicBlock<'ctx>, PointerValue<'ctx>), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    let assume_fn = intr_assume(cg.context, &cg.mcg.module)?;
    cg.ir().position(sites.fast);
    let base_slot = chunk_slots(cg)?.base;
    let base = expect_ptr(
        cg.ir()
            .load(ptr_ty, base_slot, labels::LL_ARENA_BASE_LOAD)?,
        "arena chunk_base slot is a pointer",
    )?;
    // `@axle_arena_chunk_base` is mutable so `!invariant.load` would
    // be unsound; but the fits ULE check above implies the chunk was
    // initialised, so `base` is non-null for the duration of the fast
    // path. Telling LLVM via @llvm.assume lets downstream null-check
    // elimination drop any redundant `base != null` guards later.
    let is_nonnull = cg.ir().is_not_null(base, labels::LL_ARENA_BASE_NONNULL)?;
    cg.ir()
        .call(assume_fn, &[is_nonnull.into()], labels::LL_NOOP)?;
    // Commit to the slot, not `@axle_arena_cursor` — mem2reg keeps it in a
    // register across the loop.
    cg.ir().store(slot, sites.new_cur)?;
    // SAFETY: the `arena.fits` ULE check above guarantees
    // `aligned + size_const <= chunk_end == base + CHUNK_SIZE`, so the
    // byte-granular step `base + aligned` stays inside the chunk's
    // allocation — the `inbounds` obligation `byte_gep` carries.
    let ptr = unsafe {
        cg.ir()
            .byte_gep(base, sites.aligned, labels::LL_ARENA_FAST_PTR)?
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
    slot: PointerValue<'ctx>,
) -> Result<(BasicBlock<'ctx>, PointerValue<'ctx>), CodegenError> {
    let i64_ty = cg.context.i64_type();
    cg.ir().position(sites.slow);
    // Cold scratch for `alloc_slow`'s cursor out-param. Passing the hot slot's
    // address to the opaque call would make it address-taken and block
    // mem2reg's promotion of the cursor; instead the runtime writes this cold
    // alloca and we copy it into the slot with a plain store, so the slot's
    // address never escapes and stays a register across the loop. base / end /
    // counts still write their globals (read only on the cold slow path).
    let scratch = cg.ir().alloca_in_entry(i64_ty, labels::LL_ARENA_SLOW_CUR)?;
    let site = cg.ir().call(
        slow_fn,
        &[
            size_const.into(),
            scratch.into(),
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
    let new_cur = expect_int(
        cg.ir().load(i64_ty, scratch, labels::LL_ARENA_CUR_LOAD)?,
        "arena slow-path cursor is i64",
    )?;
    cg.ir().store(slot, new_cur)?;
    // `axle_arena_alloc_slow` wrote `chunk_base` / `chunk_end` through the
    // addresses passed above, so the hot slots are stale from here on.
    refill_chunk_slots(cg)?;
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
    // Both paths always reach `sites.done` — each ends in an unconditional
    // `br` — so the diamond is the two-live shape.
    let joined = Diamond::seal(
        &cg.ir(),
        ptr_ty.into(),
        (Some(fast_ptr.into()), Some(fast_end)),
        (Some(slow_ptr.into()), Some(slow_end)),
        labels::LL_ARENA_PHI,
    )?;
    Ok(expect_ptr(
        joined,
        "arena fast/slow merge phi joins two pointers",
    )?)
}
