//! Inlined arena allocation — the per-site bump-pointer fast path.
//!
//! One `ArenaAlloc` lowers to a bump of the mem2reg-promoted cursor slot
//! (`arena_inline::cursor_slot`) plus a `fits` check against the active
//! chunk's `@axle_arena_chunk_end`.
//!
//! The hot path never crosses the FFI boundary: only a full chunk drops to
//! `axle_arena_alloc_slow`, which swaps a chunk and writes the five arena
//! globals back.
//!
//! The mark/reset lifecycle that brackets these allocations lives in the
//! sibling `arena_inline` module, which also owns the shared globals + cursor
//! slot this path reads.
//!
//! # Entry / exit invariants
//!
//! Entry: the builder sits in a live, unterminated block, and `size` is a
//! non-zero byte count of one of two kinds. An object's LLVM `store_size` is a
//! small compile-time constant, so every addition below is bounded by
//! `CHUNK_SIZE + sizeof(T) + ARENA_ALIGN` and carries no-wrap flags. An array's
//! byte size may be a runtime value or a constant of any width, and then no
//! addition is flagged: the fit test is `size <= end - aligned`, which cannot
//! wrap, and a request larger than a chunk simply fails it and reaches the
//! slow path, where the runtime serves it as a standalone block.
//!
//! Exit: the builder sits at the fast/slow merge and the returned pointer is
//! the φ of the two paths, non-null on both.
//!
//! # Out of memory aborts
//!
//! `axle_arena_alloc_slow` answers a refused chunk or standalone block with
//! null. The slow path goes through the same checked-allocation door as the
//! heap tiers ([`ProgramCodegen::emit_refusable_alloc`]), so that null aborts
//! with a message instead of reaching the constructor's stores as address zero
//! — the policy of every other tier: libc `malloc` behind the same door,
//! `axle_shared_alloc` inside the runtime.
//!
//! Recovering instead would mean polling after the slow call, and a poll that
//! can unwind makes every arena-allocating function one that may throw, so
//! each of its callers would poll in turn — a cost on every call to such a
//! function, for an exception nothing can usefully handle.

use axle_common::abi::{self, symbol};
use axle_common::{limits, IntBits};

use axle_codegen_llvm_kernel::annotate::ProvenAlignment;
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::heap::AllocRequest;
use axle_codegen_llvm_kernel::ir::{Addr, Function, Int, Pointer};
use axle_codegen_llvm_kernel::regions::{CondBranch, CondBranchElse, CondBranchLabels};
use axle_codegen_llvm_kernel::widths::{FlaggedOp, IntWrapFlags, SignFill};

use crate::error::CodegenError;
use crate::hir_codegen::alloc::arena_inline::{
    arena_globals, chunk_slots, cursor_slot, refill_chunk_slots,
};
use crate::hir_codegen::mem::Refusal;
use crate::hir_codegen::optimization::intrinsics::assume::intr_assume;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::{ArenaGlobals, ProgramCodegen};
use crate::labels;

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

/// The largest constant request whose cursor sums are known not to wrap, so the
/// bump may carry `nsw nuw`: a chunk, an alignment and one object's size all
/// fit in 32 bits with room to spare in an `i64`.
const FLAGGED_REQUEST_MAX_BYTES: u64 = u32::MAX as u64;

/// What the base of every arena chunk and standalone block is aligned to: the
/// most a bump may round its cursor to and still yield an aligned address.
pub(in crate::hir_codegen) fn arena_block_alignment() -> ProvenAlignment {
    ProvenAlignment::from_exponent(limits::ARENA_ALIGN.trailing_zeros())
}

/// What is known about a request's byte size, which decides how the bump is
/// computed.
#[derive(Clone, Copy, Debug)]
enum RequestSize {
    /// A small constant: the sums carry no-wrap flags.
    Bounded,
    /// A runtime value or a constant of any width: the fit test is phrased so
    /// that no sum can wrap.
    Unbounded,
}

impl RequestSize {
    fn of(size: Int<'_>) -> Self {
        match size.zero_extended() {
            Some(bytes) if bytes <= FLAGGED_REQUEST_MAX_BYTES => RequestSize::Bounded,
            Some(_) | None => RequestSize::Unbounded,
        }
    }
}

/// The two offsets the bump-pointer prologue produces: where the fast path
/// addresses the block, and the cursor it commits.
struct Bump<'ctx> {
    aligned: Int<'ctx>,
    next_cursor: Int<'ctx>,
}

/// The prologue's result: the open fits-branch and the offsets it computed.
struct BumpCheck<'ctx> {
    paths: CondBranch<'ctx>,
    bump: Bump<'ctx>,
}

/// Pointer to `size` fresh arena bytes, the φ of the in-chunk and
/// chunk-refill paths.
///
/// The bump rounds the cursor up to `align`, narrowed to
/// [`arena_block_alignment`] (the most the block base guarantees), so a small
/// leaf packs at its natural stride. `ProvenAlignment` is a power of two, which
/// is what makes the round-up mask exact.
///
/// `size` is non-zero: the runtime answers a zero-byte request with null, which
/// the refusal check would abort on.
pub(in crate::hir_codegen) fn emit_arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size: Int<'ctx>,
    align: ProvenAlignment,
) -> Result<Pointer<'ctx>, CodegenError> {
    let globals = arena_globals(cg)?;
    // The slow call writes the chunk and big-allocation counts back, so the
    // inlined mark/reset read them without a call.
    let slow_fn = cg.declare_runtime(symbol::ARENA_ALLOC_SLOW)?;
    let cursor_cell = cursor_slot(cg)?;
    let align = align.bytes().min(arena_block_alignment().bytes());
    let BumpCheck { paths, bump } = emit_bump_check(cg, size, u64::from(align), cursor_cell)?;
    let fast_ptr = emit_fast_path(cg, &bump, cursor_cell)?;
    let paths = paths.otherwise(&cg.ir(), Some(fast_ptr.into()))?;
    let slow_ptr = emit_slow_path(cg, &globals, slow_fn, size, cursor_cell)?;
    seal_paths(cg, paths, slow_ptr)
}

/// Computes the aligned offset and the next cursor from the hot cursor and
/// chunk-end slots, and opens the fits-branch; the builder stays at its entry
/// side.
///
/// The round-up to the site's alignment and the `nsw nuw` flags on both bumps
/// rest on the arena's bounds: the cursor stays in `[0, CHUNK_SIZE]` and `align`
/// is per site, so the mask cannot be elided (the arena tier page, "The bump
/// arithmetic"). An [`RequestSize::Unbounded`] request carries no flags and
/// compares the size against the room left (`end - aligned`, which the
/// cursor's `[0, end]` bound keeps non-negative) rather than the sum against the
/// end, so a size near `u64::MAX` cannot wrap into a fit.
fn emit_bump_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size: Int<'ctx>,
    align: u64,
    cursor_cell: Addr<'ctx>,
) -> Result<BumpCheck<'ctx>, CodegenError> {
    let request = RequestSize::of(size);
    let word = cg.types().int(IntBits::B64);

    // Cursor from the mem2reg-promoted slot, not the thread-local global.
    let cursor = cg
        .ir()
        .load_int_at(cursor_cell, labels::LL_ARENA_CUR_LOAD)?;
    let align_minus_one = word.const_bits(align - 1, SignFill::Zeroed);
    let align_mask = word.const_bits(!(align - 1), SignFill::Zeroed);
    let cursor_rounded_up = cg.ir().int_arith_flags(
        FlaggedOp::Add,
        cursor,
        align_minus_one,
        IntWrapFlags::NSW_NUW,
        labels::LL_ARENA_CUR_BUMPED,
    )?;
    let aligned = cg
        .ir()
        .and(cursor_rounded_up, align_mask, labels::LL_ARENA_ALIGNED)?;
    let next_cursor = match request {
        RequestSize::Bounded => cg.ir().int_arith_flags(
            FlaggedOp::Add,
            aligned,
            size,
            IntWrapFlags::NSW_NUW,
            labels::LL_ARENA_NEW_CUR,
        )?,
        // Read only on the fast path, which a wrapped sum never reaches.
        RequestSize::Unbounded => cg.ir().int_add(aligned, size, labels::LL_ARENA_NEW_CUR)?,
    };

    // From the hot slot, not `@axle_arena_chunk_end`: the runtime is the only
    // writer, so a call-free loop reads one φ instead of a thread-local load
    // per iteration (`arena_inline::chunk_slots`).
    let end_slot = chunk_slots(cg)?.end;
    let end = cg.ir().load_int_at(end_slot, labels::LL_ARENA_END_LOAD)?;
    let fits = match request {
        RequestSize::Bounded => cg.ir().int_compare(
            IntCmp::unsigned(OrderRel::Le),
            next_cursor,
            end,
            labels::LL_ARENA_FITS,
        )?,
        RequestSize::Unbounded => {
            let room = cg.ir().int_sub(end, aligned, labels::LL_ARENA_ROOM)?;
            cg.ir().int_compare(
                IntCmp::unsigned(OrderRel::Le),
                size,
                room,
                labels::LL_ARENA_FITS,
            )?
        }
    };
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
        bump: Bump {
            aligned,
            next_cursor,
        },
    })
}

/// In-chunk path: commits the next cursor and returns `chunk_base + aligned`.
fn emit_fast_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bump: &Bump<'ctx>,
    cursor_cell: Addr<'ctx>,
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
    cg.ir().store_at(cursor_cell, bump.next_cursor)?;

    // SAFETY: `end` is the byte offset the chunk's allocation ends at, so every
    // offset in `[0, end]` addresses the chunk or one past it. The fits check
    // that guards this block proves `aligned + size <= end` in both forms: the
    // bounded one compares that sum directly, and the unbounded one compares
    // `size <= end - aligned`, whose subtraction the cursor's `[0, end]` bound
    // keeps non-negative. So `base + aligned` stays inside the chunk, the
    // `inbounds` obligation `byte_gep` carries.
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
/// header.
///
/// Every returned block is `ARENA_ALIGN`-aligned: a fresh chunk's base
/// and a standalone block are both laid out at that alignment.
///
/// The runtime's other null — a zero-byte request — is not one this site can
/// make: an arena object carries its RTTI tag and an arena array its header.
///
/// A request larger than a chunk is served by the runtime as a standalone block
/// the rewind releases, and leaves the cursor as the scratch was seeded.
fn emit_slow_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    globals: &ArenaGlobals<'ctx>,
    slow_fn: Function<'ctx>,
    size: Int<'ctx>,
    cursor_cell: Addr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let scratch = seed_slow_path_cursor(cg, cursor_cell)?;
    let ptr = cg.emit_refusable_alloc(
        AllocRequest {
            allocator: slow_fn,
            args: &CallArgs::new()
                .and(size)
                .and(scratch.ptr())
                .and(globals.chunk_base.ptr())
                .and(globals.chunk_end.ptr())
                .and(globals.chunks_len.ptr())
                .and(globals.bigs_len.ptr()),
            align: arena_block_alignment(),
            dereferenceable: size.zero_extended(),
        },
        &ARENA_REFUSAL,
    )?;
    let next_cursor = cg.ir().load_int_at(scratch, labels::LL_ARENA_CUR_LOAD)?;
    cg.ir().store_at(cursor_cell, next_cursor)?;

    // `axle_arena_alloc_slow` wrote `chunk_base` / `chunk_end` through the
    // addresses passed above, so the hot slots are stale from here on.
    refill_chunk_slots(cg)?;
    Ok(ptr)
}

/// The cold slot `axle_arena_alloc_slow` writes the new cursor into, seeded
/// with the live cursor.
///
/// Cold, because passing the hot slot's address would make it address-taken
/// and stop mem2reg from keeping the cursor in a register across the loop; the
/// runtime writes this slot and the caller copies it back. Seeded, because the
/// runtime has two early returns that hand back a pointer without writing the
/// out-param, and an unseeded slot would then read uninitialised stack as the
/// cursor.
fn seed_slow_path_cursor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cursor_cell: Addr<'ctx>,
) -> Result<Addr<'ctx>, CodegenError> {
    let word = cg.types().int(IntBits::B64);
    let scratch = cg.ir().slot_in_entry(word, labels::LL_ARENA_SLOW_CUR)?;
    let live_cursor = cg
        .ir()
        .load_int_at(cursor_cell, labels::LL_ARENA_CUR_LOAD)?;
    cg.ir().store_at(scratch, live_cursor)?;
    Ok(scratch)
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

#[cfg(test)]
#[path = "arena_alloc_tests.rs"]
mod tests;
