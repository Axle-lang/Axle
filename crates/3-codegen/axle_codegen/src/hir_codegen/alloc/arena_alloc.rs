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
/// the fast path addresses through, and the cursor it commits. The blocks are
/// the region's.
struct Bump<'ctx> {
    aligned: Int<'ctx>,
    new_cur: Int<'ctx>,
}

/// Emit the inlined arena fast-path + slow-path branch for one
/// allocation. Returns the resulting `ptr` (phi merge of the two
/// paths). `align` is the object's ABI alignment; the bump rounds the
/// cursor up to it (clamped to `ARENA_ALIGN`, the maximum the chunk base
/// guarantees) so a small leaf packs at its natural stride.
pub(in crate::hir_codegen) fn emit_arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size_const: Int<'ctx>,
    align: u32,
) -> Result<Pointer<'ctx>, CodegenError> {
    let globals = arena_globals(cg)?;
    // `axle_arena_alloc_slow` writes the live chunk and big-allocation counts
    // back, so the inlined mark/reset read them without a call.
    let slow_fn = cg.declare_runtime(symbol::ARENA_ALLOC_SLOW)?;
    let slot = cursor_slot(cg)?;
    // The chunk base is aligned to `ARENA_ALIGN`, so an offset aligned to
    // any power of two ≤ that yields a correctly-aligned pointer; clamp the
    // object's ABI alignment there and floor at 1.
    let align = (align as u64).clamp(1, symbol::ARENA_ALIGN);
    let (paths, bump) = emit_bump_check(cg, size_const, align, slot)?;
    let fast_ptr = emit_fast_path(cg, &bump, slot)?;
    let paths = paths.otherwise(&cg.ir(), Some(fast_ptr.into()))?;
    let slow_ptr = emit_slow_path(cg, &globals, slow_fn, size_const, slot)?;
    seal_paths(cg, paths, slow_ptr)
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
///
/// ## Why both bumps carry `nsw nuw`
///
/// A no-wrap flag is a claim, and a wrong one yields `poison` the `fits`
/// branch below would then read — immediate UB rather than a wrong number
/// (`axle_codegen_kernel::widths::IntWrapFlags`). The claim here rests on the
/// arena's own bounds, not on a local dataflow fact:
///
/// * every writer of `@axle_arena_cursor` leaves it in `[0, CHUNK_SIZE]` — the
///   fast path stores `new_cur`, which the branch has just proven `<= end`,
///   and the slow path stores the runtime's `aligned + size_us` under the same
///   ceiling;
/// * `align - 1` is at most `ARENA_ALIGN - 1`, and `size_const` is one object's
///   LLVM `store_size`.
///
/// So both sums stay under `CHUNK_SIZE + ARENA_ALIGN + sizeof(T)`, which is
/// non-negative and orders of magnitude below `i64::MAX` — signed and unsigned
/// alike. Flagging them is what lets SCEV fold the round-up against a chunk's
/// successive allocations instead of re-deriving the range at each one.
fn emit_bump_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size_const: Int<'ctx>,
    align: u64,
    slot: Addr<'ctx>,
) -> Result<(CondBranch<'ctx>, Bump<'ctx>), CodegenError> {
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

    Ok((paths, Bump { aligned, new_cur }))
}

/// Fast path: chunk has room. Read the chunk base from its hot slot, commit the
/// new cursor, materialise the returned pointer as `chunk_base + aligned`.
fn emit_fast_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bump: &Bump<'ctx>,
    slot: Addr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let assume_fn = intr_assume(cg.context, &cg.mcg.module)?;
    let base_slot = chunk_slots(cg)?.base;
    let base = cg.ir().load_ptr_at(base_slot, labels::LL_ARENA_BASE_LOAD)?;
    // `@axle_arena_chunk_base` is mutable so `!invariant.load` would
    // be unsound; but the fits ULE check above implies the chunk was
    // initialised, so `base` is non-null for the duration of the fast
    // path. Telling LLVM via @llvm.assume lets downstream null-check
    // elimination drop any redundant `base != null` guards later.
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

/// Slow path: chunk full or uninitialised. Call into the Rust
/// runtime which pops a freelist chunk (or allocates a new one)
/// and writes back the updated cursor / base / end via the global
/// addresses we pass through.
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
    // Cold scratch for `alloc_slow`'s cursor out-param. Passing the hot slot's
    // address to the opaque call would make it address-taken and block
    // mem2reg's promotion of the cursor; instead the runtime writes this cold
    // alloca and we copy it into the slot with a plain store, so the slot's
    // address never escapes and stays a register across the loop. base / end /
    // counts still write their globals (read only on the cold slow path).
    let scratch = cg.ir().slot_in_entry(i64_ty, labels::LL_ARENA_SLOW_CUR)?;
    // Seeded with the live cursor, because `axle_arena_alloc_slow` has two
    // early returns that hand back a pointer without writing the out-parameter
    // at all — a request larger than a chunk, which is served beside the chunk
    // pool, and a zero-byte request. The runtime documents both as "leave the
    // cursor unchanged", and that is true of the thread-local it was written
    // against; against a fresh `alloca` it means the load below reads
    // uninitialised stack and commits it as the arena cursor. Seeding makes the
    // round-trip a no-op and restores the invariant the bump's no-wrap flags
    // rest on.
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
            align: ARENA_ALIGN_BYTES,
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

/// Close the region: φ the fast / slow pointer and leave the builder at the
/// merge, so the surrounding pipeline (zero-init + ctor) emits on the joined
/// path.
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
