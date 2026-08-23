//! `malloc<T>(count)` — typed-count array allocation on the heap.
//!
//! The buffer carries a 16-byte `[ i64 capacity | i64 length ]`
//! prefix (`ARRAY_HEADER_SIZE`); the pointer handed back to the rest
//! of codegen points **past** that header, so every scalar / SIMD
//! index GEP addresses element 0 directly. The dynamic bounds guard
//! reads the length at `ptr - 8`, and the `Free` / `FreeArray`
//! lowerings recover the libc allocation base via
//! [`dynamic_array_alloc_base`] before releasing it.
//!
//! Sema rejects a non-integer count up front. A count of zero is a
//! valid empty allocation: the buffer always carries the
//! `[capacity|length]` header, so the real request is `header + 0`
//! bytes — never a platform-dependent `malloc(0)`. Only a **negative**
//! count is rejected by the runtime guard (`count >= 0`) below: it
//! underflows to a huge size on the unsigned-mul path inside LLVM, so
//! the guard turns "garbage allocation + eventual segfault on access"
//! into a clean abort at the offending call site.
//!
//! The guard is elided only when sema's
//! `axle_sema::hir_analyses::alloc_routing::decide_malloc_array` proves
//! the count is a non-negative literal (`>= 0`) and stamps
//! [`MallocRuntimeCheck::None`]. A negative literal or a dynamic
//! expression carries [`MallocRuntimeCheck::RequireNonNegative`], and
//! codegen emits the guard.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array::{
    attach_alloc_align, attach_dereferenceable, elem_align_bytes,
};
use crate::hir_codegen::alloc::tier_resolver::{resolve_tier, TierOps};
use crate::hir_codegen::ctx::llvm_helpers;
use crate::hir_codegen::mem::array_size::{
    array_total_bytes, widen_count_to_i64, ArraySize, CountBound,
};
use crate::hir_codegen::read::program::proven_count_ceiling;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_ptr;
use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_HEADER_SIZE, ARRAY_LEN_OFFSET};
use axle_hir::{HirAllocStrategy, HirExpr, HirType, MallocRuntimeCheck};
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::IntPredicate;

/// `malloc<T>(count)` — array allocation on the heap via the libc
/// `@malloc` declaration the single-element `HeapAlloc` path uses, so
/// the buffer survives the function that asked for it. Allocates the
/// `[ capacity | length ]` header plus `count * sizeof(T)` data bytes
/// and returns the pointer to element 0 (past the header).
///
/// Emits a runtime `count >= 0` guard when sema stamped
/// `MallocRuntimeCheck::RequireNonNegative` — see module docs.
///
/// `strategy` is the sema-stamped allocation tier. A constant
/// `malloc<T>(N)` whose total reaches `HUGE_PAGE_MIN_BYTES` is stamped
/// [`HirAllocStrategy::HugeAlloc`]: the buffer must come from the
/// huge-page allocator (`__axle_runtime_huge_alloc`) because the paired
/// scope-exit free sema inserts (`DropArray { free_size: Some(total) }`)
/// releases it via `__axle_runtime_huge_free` (an `munmap` on Linux).
/// Allocating such a buffer with libc `malloc` while freeing it with
/// `munmap` is a deallocator mismatch — silent heap corruption on
/// Linux. Codegen reads the stamped tier (CONV-001) rather than
/// re-deriving it from the size.
pub(in crate::hir_codegen) fn malloc_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
    strategy: HirAllocStrategy,
    runtime_check: MallocRuntimeCheck,
    zero_data: bool,
    supersedes: Option<&HirExpr>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Lowered before the count so the superseded pointer is read from the
    // binding that still names it — the free that used to bound its life is
    // gone, and `realloc` may move the block.
    let old = match supersedes {
        Some(e) => Some(expect_ptr(
            cg.lower_expr(e)?,
            msg::MALLOC_ARRAY_SUPERSEDED_NOT_A_POINTER,
        )?),
        None => None,
    };
    let count_raw = cg.lower_int(count)?;
    // Guard at the source width: after widening a negative count would
    // read as a huge positive value and slip past the `SLT 0` test.
    if matches!(runtime_check, MallocRuntimeCheck::RequireNonNegative) {
        emit_array_size_guard(cg, count_raw)?;
    }
    // The proven ceiling is read here, the one place that still holds the count's
    // HIR node; everything downstream takes the bound.
    let bound = match proven_count_ceiling(cg, count.id) {
        Some(hi) => CountBound::Ceiling(hi),
        None => CountBound::Unproven,
    };
    let count = widen_count_to_i64(cg, count_raw)?;
    malloc_array_core_with(
        cg,
        ArrayAlloc {
            elem,
            count,
            strategy,
            zero_data,
            supersedes: old,
            bound,
        },
    )
}

/// One heap-array allocation's inputs (CONV-014). Six values travelled
/// positionally through this path, three of them `bool`/`Option`-shaped; naming
/// them also gives the newly-threaded proven ceiling somewhere to sit that does
/// not lengthen the list again.
struct ArrayAlloc<'ctx, 'a> {
    /// Element type — the storage size the byte request is built from.
    elem: &'a HirType,
    /// The i64-widened, non-negative element count.
    count: IntValue<'ctx>,
    /// The tier stamped by `alloc_routing`, which pairs allocator with
    /// deallocator.
    strategy: HirAllocStrategy,
    /// Whether the data region must be zeroed after allocation.
    zero_data: bool,
    /// The user pointer of the buffer this allocation supersedes, when the
    /// realloc recogniser stamped one.
    supersedes: Option<PointerValue<'ctx>>,
    /// What is known about how large the count can get — the input that decides
    /// whether the byte-size arithmetic keeps its overflow trap.
    bound: CountBound,
}

/// Allocate the `[ header | data ]` heap array for an already-lowered,
/// i64-widened, **positive** element `count` and return the user pointer past
/// the `[ capacity | length ]` header. Shared by [`malloc_array`] (which lowers
/// and guards the count first) and the dynamic `T[]` literal
/// (`aggregates::array::heap_array_init`, whose count is the constant element
/// count so it needs no runtime guard).
pub(in crate::hir_codegen) fn malloc_array_core<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: IntValue<'ctx>,
    strategy: HirAllocStrategy,
    zero_data: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    malloc_array_core_with(
        cg,
        ArrayAlloc {
            elem,
            count,
            strategy,
            zero_data,
            supersedes: None,
            // No HIR node here — the caller already reduced the count to a
            // value, so there is nothing left to look a proof up on. A `T[]`
            // literal's constant element count folds on the constant path
            // ahead of the bound; a spread / join total is a genuine runtime
            // value and keeps its guard, which is what `Unproven` says.
            bound: CountBound::Unproven,
        },
    )
}

/// [`malloc_array_core`], plus the buffer this allocation **supersedes** when
/// sema stamped one ([`axle_hir::HirReallocSource`]). With a superseded buffer
/// the block is grown through `realloc`, which carries the old contents itself —
/// the copy and the free that used to do so were deleted by the recogniser, so
/// honouring the field is not optional. Ignore it and the new buffer holds
/// whatever the allocator last left there.
fn malloc_array_core_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    alloc: ArrayAlloc<'ctx, '_>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ArrayAlloc {
        elem,
        count,
        strategy,
        zero_data,
        supersedes,
        bound,
    } = alloc;
    // The tier's allocator/deallocator pairing and its `[cap|len]` header
    // prefix both come from the single `resolve_tier` table (CONV-001/005).
    let ops = resolve_tier(strategy)?;
    let total = array_total_bytes(
        cg,
        ArraySize {
            count,
            elem,
            header: ops.header_size,
            bound,
        },
    )?;
    // `total` is the exact byte request. The header is laid out by
    // hand below; alignment tracks the real element type.
    let align = elem_align_bytes(cg, elem);
    let base = match supersedes {
        Some(old_user) => emit_buffer_realloc(cg, total, align, old_user)?,
        None => emit_buffer_alloc(cg, strategy, &ops, total, align)?,
    };
    // An owning-element array (sema-stamped `zero_data`) must have its data
    // zeroed: `malloc` leaves it uninitialised and the header writes
    // `length = count`, so the scope-exit per-element `RefcountDec` / dtor
    // walk would touch a garbage pointer in any slot never written. A zeroed
    // slot is null, making that walk a null-safe no-op (CONV-001: the
    // decision is `alloc_routing`'s, codegen only transcribes the flag). The
    // header bytes are zeroed too, then overwritten by `write_array_header`.
    if zero_data {
        let zero = cg.context.i8_type().const_zero();
        cg.ir().memset(base, 8, zero, total)?;
    }
    write_array_header(cg, base, count).map(Into::into)
}

/// Grow the block behind `old_user` to `total` bytes through libc `realloc`,
/// returning the new **header base**.
///
/// `realloc` owns the whole `[ header | data ]` block, so it takes the header
/// base — `old_user` walked back to `ARRAY_CAP_OFFSET` — and the header is
/// rewritten by the caller exactly as on the fresh path. The old contents come
/// across for free, which is the entire point: the recogniser deleted the copy
/// on the strength of it.
///
/// Only the `LibcMalloc` tier reaches here; the recogniser refuses every other,
/// because no other tier's deallocator pairs with `realloc`.
fn emit_buffer_realloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    total: IntValue<'ctx>,
    align: u32,
    old_user: PointerValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    // The same walk-back the `Free` / `FreeArray` lowerings use — `realloc`
    // releases the old block itself, so it must be handed the exact base
    // `free` would have been, from the one helper that computes it.
    //
    // Except on null. The walk-back is `old_user - ARRAY_HEADER_SIZE`, and
    // on a null pointer that is `0xffff_ffff_ffff_fff0` — handing *that* to
    // `realloc` is heap corruption, not a no-op. A null buffer is reachable
    // here: the recogniser accepts a `field_reclaim`-synthesised free of a
    // field, and such a field is zero-initialised, so the first growth of a
    // never-allocated buffer arrives with `old_user == null`.
    //
    // `realloc(NULL, n)` is defined by the C standard as `malloc(n)`, so the
    // whole fix is to let the null through unoffset. A `select` rather than a
    // branch: both arms are already computed and neither can fault.
    let raw_base = dynamic_array_alloc_base(cg, old_user)?;
    let ptr_ty_null = cg.opaque_ptr_type();
    let is_null = cg.ir().ptr_compare(
        IntPredicate::EQ,
        old_user,
        ptr_ty_null.const_null(),
        labels::LL_REALLOC_OLD_IS_NULL,
    )?;
    let old_base = expect_ptr(
        cg.ir().select(
            is_null,
            ptr_ty_null.const_null(),
            raw_base,
            labels::LL_REALLOC_OLD_BASE,
        )?,
        msg::REALLOC_OLD_BASE_NOT_A_POINTER,
    )?;
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.opaque_ptr_type();
    let realloc_ty = ptr_ty.fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let realloc = cg.declare_runtime_fn(axle_common::abi::symbol::REALLOC, realloc_ty)?;
    let site = cg.ir().call(
        realloc,
        &[old_base.into(), total.into()],
        labels::LL_MALLOC_ARR,
    )?;
    attach_alloc_align(cg, site, align);
    Ok(expect_ptr(
        llvm_helpers::call_site_basic(site)
            .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?,
        msg::REALLOC_RETURNED_NO_POINTER,
    )?)
}

/// Allocate the raw `[ header | data ]` buffer for the sema-stamped
/// tier. `HugeAlloc` routes through `__axle_runtime_huge_alloc(i64)`
/// (freed by the matching `__axle_runtime_huge_free` / `munmap`);
/// `LibcMalloc` through the shared `malloc(i64)` choke point so the
/// module carries one `malloc` signature.
///
/// `malloc<T>(count)` is an uninitialised 1-arg heap allocation: only
/// the malloc-family tiers back it. [`resolve_tier`] supplies the huge
/// allocator symbol and rejects the storage-only tiers (stack / arena /
/// FFI); a calloc / shared tier at this site is a sema/codegen drift,
/// refused with a typed error rather than collapsed to libc malloc —
/// which would mismatch the paired scope-exit free and silently corrupt
/// the heap (CONV-001).
fn emit_buffer_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    strategy: HirAllocStrategy,
    ops: &TierOps,
    total: IntValue<'ctx>,
    align: u32,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match strategy {
        HirAllocStrategy::HugeAlloc => {
            let i64_ty = cg.context.i64_type();
            let huge_ty = cg.opaque_ptr_type().fn_type(&[i64_ty.into()], false);
            let huge = cg.declare_runtime_fn(ops.allocator, huge_ty)?;
            let site = cg.ir().call(huge, &[total.into()], labels::LL_MALLOC_ARR)?;
            // The huge buffer is a fresh, container-owned allocation
            // (`noalias` comes from the `__axle_runtime_huge_alloc` decl):
            // give the optimiser the element alignment, and — the huge tier
            // is only stamped for a constant total — the
            // `dereferenceable_or_null(N)` byte count, so loads through the
            // buffer can be hoisted / vectorised. Parity with the const
            // malloc/calloc array paths.
            attach_alloc_align(cg, site, align);
            if let Some(bytes) = total.get_zero_extended_constant() {
                attach_dereferenceable(cg, site, bytes);
            }
            Ok(expect_ptr(
                llvm_helpers::call_site_basic(site)
                    .ok_or_else(|| internal_err(msg::MALLOC_RETURNED_NO_VALUE))?,
                "huge-alloc runtime fn returns the buffer pointer",
            )?)
        }
        HirAllocStrategy::LibcMalloc => cg.emit_libc_malloc(total, align),
        // Calloc / shared tiers own a valid allocator but not for an
        // uninitialised `malloc<T>(n)`; the storage-only tiers were
        // already refused by `resolve_tier`. Both are sema drift here.
        HirAllocStrategy::LibcCalloc
        | HirAllocStrategy::HugeCalloc
        | HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => Err(internal_err(msg::MALLOC_ARRAY_UNEXPECTED_TIER)),
    }
}

/// Lay the `[ capacity | length ]` header out ahead of the user data
/// and return the user-visible pointer (`base + ARRAY_HEADER_SIZE`).
/// Both slots are addressed off that user pointer through the same
/// named offsets the free path and the bounds guard read — one
/// coordinate system, no raw byte literals. Capacity and length both
/// equal `count` for a fresh `malloc<T>(n)` (no spare capacity today).
fn write_array_header<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base: PointerValue<'ctx>,
    count: inkwell::values::IntValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let header = cg.context.i64_type().const_int(ARRAY_HEADER_SIZE, false);
    // SAFETY: `base` points at an allocation of `ARRAY_HEADER_SIZE + data`
    // bytes, so the byte-granular step by `ARRAY_HEADER_SIZE` lands one-past
    // the header — the user element-0, inside the same allocation. That is
    // the `inbounds` obligation `byte_gep` carries, and the header slots
    // written just below step back through the same `byte_gep`, so the whole
    // header arithmetic uses one coordinate system. The GEP computes an
    // address without dereferencing, so no memory is touched here.
    let user = unsafe {
        cg.ir()
            .byte_gep(base, header, labels::LL_ARR_HDR_USER_GEP)?
    };
    let cap_slot = header_slot(cg, user, ARRAY_CAP_OFFSET, labels::LL_ARR_HDR_CAP_GEP)?;
    cg.ir().store(cap_slot, count)?;
    let len_slot = header_slot(cg, user, ARRAY_LEN_OFFSET, labels::LL_ARR_HDR_LEN_GEP)?;
    cg.ir().store(len_slot, count)?;
    Ok(user)
}

/// GEP to the header slot `offset` bytes from the user-visible
/// pointer. The single place header arithmetic lives for every
/// buffer that carries one: dynamic arrays (driven by the
/// `ARRAY_*_OFFSET` constants — the allocation's header write, the
/// free paths, the dynamic bounds guard) and strings (the `i64`
/// length header at `-STRING_HEADER_SIZE`, read by
/// `builtins::strings`).
pub(in crate::hir_codegen) fn header_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
    offset: i64,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let off = cg.ir().const_i64(offset);
    // SAFETY: `user_ptr` is the user-visible payload pointer of a buffer
    // that always carries its header immediately before that pointer
    // (`ARRAY_HEADER_SIZE` for arrays, `STRING_HEADER_SIZE` for strings),
    // so the in-range negative header offsets and forward element offsets
    // stay within the allocation — the `inbounds` obligation `byte_gep`
    // carries. `byte_gep` is `unsafe` only as an inkwell API boundary; it
    // emits a non-dereferencing byte-granular address computation.
    Ok(unsafe { cg.ir().byte_gep(user_ptr, off, label)? })
}

/// Recover the libc allocation base of a dynamic-array buffer from its
/// user-visible pointer: the capacity slot at `ARRAY_CAP_OFFSET` is the
/// start of the allocation. Used by the `Free` / `FreeArray` lowerings.
pub(in crate::hir_codegen) fn dynamic_array_alloc_base<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    header_slot(cg, user_ptr, ARRAY_CAP_OFFSET, labels::LL_ARR_HDR_BASE_GEP)
}

/// Emit `if (count < 0) { axle_panic_msg(...); unreachable; }` and
/// leave the builder positioned in the `ok` continuation block so the
/// caller can keep emitting the malloc.
///
/// A zero count is *not* rejected: it is a valid empty allocation
/// (`header + 0` bytes, a header-only buffer). Only a negative count
/// traps — it underflows the unsigned byte-size product to a huge
/// value.
///
/// The shared `emit_runtime_guard` helper owns the panic_bb /
/// ok_bb / cond_branch / position_at_end dance — this site only
/// builds the `count < 0` condition.
fn emit_array_size_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count_v: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;

    let zero = count_v.get_type().const_zero();
    let bad = cg
        .ir()
        .int_compare(IntPredicate::SLT, count_v, zero, labels::LL_ARR_SIZE_CMP)?;
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_ARR_SIZE_PANIC,
        labels::LL_ARR_SIZE_OK,
        labels::LL_ARR_SIZE_ABORT,
        axle_common::abi::ARRAY_ALLOC_COUNT_NEGATIVE_MSG,
    )
}
