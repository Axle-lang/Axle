//! Inlined arena allocation — the per-site bump-pointer fast path.
//!
//! One `ArenaAlloc` lowers to a bump of the mem2reg-promoted cursor slot
//! (`arena_inline::cursor_slot`) plus a `fits` check against the active
//! chunk's `@axle_arena_chunk_end`. The hot path never crosses the FFI
//! boundary: only a full chunk drops to `axle_arena_alloc_slow`, which
//! swaps a chunk and writes the five arena globals back. The mark/reset
//! lifecycle that brackets these allocations lives in the sibling
//! `arena_inline` module, which also owns the shared globals + cursor
//! slot this path reads.
//!
//! # Entry / exit invariants
//!
//! Entry: the builder sits in a live, unterminated block, and `size_const` is
//! the object's LLVM `store_size` — a compile-time constant, so every addition
//! below is bounded by `CHUNK_SIZE + sizeof(T) + ARENA_ALIGN`.
//!
//! Exit: the builder sits at the fast/slow merge and the returned pointer is
//! the φ of the two paths, non-null on both.
//!
//! # Out of memory aborts
//!
//! `axle_arena_alloc_slow` answers a refused chunk or standalone block with
//! null. The slow path goes through the same checked-allocation door as the
//! heap tiers (`ProgramCodegen::emit_refusable_alloc`), so that null aborts
//! with a message instead of reaching the constructor's stores as address zero
//! — the policy of every other tier: libc `malloc` behind the same door,
//! `axle_shared_alloc` inside the runtime.
//!
//! Recovering instead would mean polling after the slow call, and a poll that
//! can unwind makes every arena-allocating function one that may throw, so
//! each of its callers would poll in turn — a cost on every call to such a
//! function, for an exception nothing can usefully handle.

use axle_common::abi::{self, symbol};
use axle_common::IntBits;

use axle_codegen_kernel::annotate::ProvenAlignment;
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::heap::AllocRequest;
use axle_codegen_kernel::ir::{Addr, Function, Int, Pointer};
use axle_codegen_kernel::regions::{CondBranch, CondBranchElse, CondBranchLabels};
use axle_codegen_kernel::widths::{FlaggedOp, IntWrapFlags, SignFill};

use crate::error::CodegenError;
use crate::hir_codegen::alloc::arena_inline::{
    arena_globals, chunk_slots, cursor_slot, refill_chunk_slots,
};
use crate::hir_codegen::mem::Refusal;
use crate::hir_codegen::optimization::intrinsics::assume::intr_assume;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::{ArenaGlobals, ProgramCodegen};
use crate::labels;

/// `ARENA_ALIGN` as the `align(n)` a call-site attribute takes.
const ARENA_ALIGN_BYTES: u32 = symbol::ARENA_ALIGN as u32;

/// The slow path's refusal: a chunk or a standalone block the machine did not
/// serve.
const ARENA_REFUSAL: Refusal = Refusal {
    message: abi::ARENA_ALLOC_OUT_OF_MEMORY_MSG,
    call: labels::LL_ARENA_SLOW_PTR,
    compare: labels::LL_ARENA_SLOW_NULL,
    abort_block: labels::LL_ARENA_SLOW_NULL_PANIC,
    ok_block: labels::LL_ARENA_SLOW_NULL_OK,
    abort_call: labels::LL_ARENA_SLOW_NULL_ABORT,
};

/// The two SSA values the bump-pointer prologue produces: the aligned offset
/// the fast path addresses through, and the cursor it commits.
struct Bump<'ctx> {
    aligned: Int<'ctx>,
    new_cur: Int<'ctx>,
}

/// The prologue's result: the open fits-branch and the values it computed.
struct BumpCheck<'ctx> {
    paths: CondBranch<'ctx>,
    bump: Bump<'ctx>,
}

/// Pointer to `size_const` fresh arena bytes, the φ of the in-chunk and
/// chunk-refill paths. The bump rounds the cursor up to `align` (clamped to
/// `ARENA_ALIGN`, the most the chunk base guarantees) so a small leaf packs at
/// its natural stride.
pub(in crate::hir_codegen) fn emit_arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size_const: Int<'ctx>,
    align: u32,
) -> Result<Pointer<'ctx>, CodegenError> {
    let globals = arena_globals(cg)?;
    // The slow call writes the chunk and big-allocation counts back, so the
    // inlined mark/reset read them without a call.
    let slow_fn = cg.declare_runtime(symbol::ARENA_ALLOC_SLOW)?;
    let slot = cursor_slot(cg)?;
    // The chunk base is aligned to `ARENA_ALIGN`, so an offset aligned to
    // any power of two ≤ that yields a correctly-aligned pointer; clamp the
    // object's ABI alignment there and floor at 1.
    let align = (align as u64).clamp(1, symbol::ARENA_ALIGN);
    let BumpCheck { paths, bump } = emit_bump_check(cg, size_const, align, slot)?;
    let fast_ptr = emit_fast_path(cg, &bump, slot)?;
    let paths = paths.otherwise(&cg.ir(), Some(fast_ptr.into()))?;
    let slow_ptr = emit_slow_path(cg, &globals, slow_fn, size_const, slot)?;
    seal_paths(cg, paths, slow_ptr)
}

/// Computes `(aligned, new_cur)` from the hot cursor and chunk-end slots and
/// opens the fits-branch; the builder stays at its entry side.
///
/// The round-up to the site's alignment and the `nsw nuw` flags on both bumps
/// rest on the arena's bounds: the cursor stays in `[0, CHUNK_SIZE]` and `align`
/// is per site, so the mask cannot be elided (the arena tier page, "The bump
/// arithmetic").
fn emit_bump_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size_const: Int<'ctx>,
    align: u64,
    slot: Addr<'ctx>,
) -> Result<BumpCheck<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    // Cursor from the mem2reg-promoted slot, not the thread-local global.
    let cur = cg.ir().load_int_at(slot, labels::LL_ARENA_CUR_LOAD)?;
    let align_minus_one = i64_ty.const_bits(align - 1, SignFill::Zeroed);
    let neg_align = i64_ty.const_bits(!(align - 1), SignFill::Zeroed);
    let cur_plus = cg.ir().int_arith_flags(
        FlaggedOp::Add,
        cur,
        align_minus_one,
        IntWrapFlags::NSW_NUW,
        labels::LL_ARENA_CUR_BUMPED,
    )?;
    let aligned = cg.ir().and(cur_plus, neg_align, labels::LL_ARENA_ALIGNED)?;
    let new_cur = cg.ir().int_arith_flags(
        FlaggedOp::Add,
        aligned,
        size_const,
        IntWrapFlags::NSW_NUW,
        labels::LL_ARENA_NEW_CUR,
    )?;
    // From the hot slot, not `@axle_arena_chunk_end`: the runtime is the only
    // writer, so a call-free loop reads one φ instead of a thread-local load
    // per iteration (`arena_inline::chunk_slots`).
    let end_slot = chunk_slots(cg)?.end;
    let end = cg.ir().load_int_at(end_slot, labels::LL_ARENA_END_LOAD)?;
    let fits = cg.ir().int_compare(
        IntCmp::unsigned(OrderRel::Le),
        new_cur,
        end,
        labels::LL_ARENA_FITS,
    )?;
    let paths = CondBranch::open(
        &cg.ir(),
        fits,
        CondBranchLabels {
            then: labels::LL_ARENA_FAST_BB,
            els: labels::LL_ARENA_SLOW_BB,
            join: labels::LL_ARENA_DONE_BB,
        },
    )?;
    // The branch is built on `fits` — true is the hot in-chunk path — so
    // the exhaustion profile lands inverted.
    branch_weights::attach_flipped(cg.md(), paths.branch(), BranchProfile::ArenaChunkExhausted)?;

    Ok(BumpCheck {
        paths,
        bump: Bump { aligned, new_cur },
    })
}

/// In-chunk path: commits the new cursor and returns `chunk_base + aligned`.
fn emit_fast_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bump: &Bump<'ctx>,
    slot: Addr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let assume_fn = intr_assume(cg.context, &cg.mcg.module)?;
    let base_slot = chunk_slots(cg)?.base;
    let base = cg.ir().load_ptr_at(base_slot, labels::LL_ARENA_BASE_LOAD)?;
    // `@axle_arena_chunk_base` is mutable, so `!invariant.load` would be unsound;
    // but the fits check above implies the chunk is initialised, so `base` is
    // non-null here. `@llvm.assume` lets null-check elimination drop later guards.
    let is_nonnull = cg.ir().is_not_null(base, labels::LL_ARENA_BASE_NONNULL)?;
    cg.ir().call(
        assume_fn,
        &CallArgs::new().and(is_nonnull.as_int()),
        labels::LL_NOOP,
    )?;
    // Commit to the slot, not `@axle_arena_cursor` — mem2reg keeps it in a
    // register across the loop.
    cg.ir().store_at(slot, bump.new_cur)?;
    // SAFETY: the `arena.fits` ULE check above guarantees
    // `aligned + size_const <= chunk_end == base + CHUNK_SIZE`, so the
    // byte-granular step `base + aligned` stays inside the chunk's
    // allocation — the `inbounds` obligation `byte_gep` carries.
    let ptr = unsafe {
        cg.ir()
            .byte_gep(base, bump.aligned, labels::LL_ARENA_FAST_PTR)?
    };
    Ok(ptr)
}

/// Chunk-refill path, taken when the chunk is full or uninitialised: the
/// runtime pops or allocates a chunk and writes cursor, base and end back
/// through the addresses passed.
///
/// The call goes through the checked-allocation door, so a refused chunk
/// aborts here rather than handing the constructor a null — see the module
/// header. Every returned block is `ARENA_ALIGN`-aligned: a fresh chunk's base
/// and a standalone block are both laid out at that alignment. The runtime's
/// other null — a zero-byte request — is not one this site can make: an arena
/// allocation is an object of a class, which carries its RTTI tag.
fn emit_slow_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    globals: &ArenaGlobals<'ctx>,
    slow_fn: Function<'ctx>,
    size_const: Int<'ctx>,
    slot: Addr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    // Cold scratch for `alloc_slow`'s cursor out-param: passing the hot slot's
    // address would make it address-taken and block mem2reg's promotion of the
    // cursor, so the runtime writes this cold alloca and we copy it in — the slot
    // stays a register across the loop.
    let scratch = cg.ir().slot_in_entry(i64_ty, labels::LL_ARENA_SLOW_CUR)?;
    // Seeded with the live cursor: `axle_arena_alloc_slow` has two early returns
    // that hand back a pointer without writing the out-param, so a fresh `alloca`
    // would leave the load below reading uninitialised stack as the cursor.
    let live_cur = cg.ir().load_int_at(slot, labels::LL_ARENA_CUR_LOAD)?;
    cg.ir().store_at(scratch, live_cur)?;
    let ptr = cg.emit_refusable_alloc(
        AllocRequest {
            allocator: slow_fn,
            args: &CallArgs::new()
                .and(size_const)
                .and(scratch.ptr())
                .and(globals.chunk_base.ptr())
                .and(globals.chunk_end.ptr())
                .and(globals.chunks_len.ptr())
                .and(globals.bigs_len.ptr()),
            align: ProvenAlignment::claim(ARENA_ALIGN_BYTES)?,
            dereferenceable: size_const.zero_extended(),
        },
        &ARENA_REFUSAL,
    )?;
    let new_cur = cg.ir().load_int_at(scratch, labels::LL_ARENA_CUR_LOAD)?;
    cg.ir().store_at(slot, new_cur)?;
    // `axle_arena_alloc_slow` wrote `chunk_base` / `chunk_end` through the
    // addresses passed above, so the hot slots are stale from here on.
    refill_chunk_slots(cg)?;
    Ok(ptr)
}

/// φ of the two paths' pointers; the builder ends at the merge so zero-init and
/// the constructor emit on the joined path.
fn seal_paths<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    paths: CondBranchElse<'ctx>,
    slow_ptr: Pointer<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let ptr_ty = cg.pointer_type();
    let joined = paths.seal(
        &cg.ir(),
        ptr_ty.into(),
        Some(slow_ptr.into()),
        labels::LL_ARENA_PHI,
    )?;
    Ok(downcast::expect_ptr(
        joined,
        "arena fast/slow merge phi joins two pointers",
    )?)
}
