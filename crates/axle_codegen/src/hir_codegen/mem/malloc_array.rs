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
//! Sema rejects literal-non-positive counts. Dynamic counts pass
//! through a runtime guard (`count > 0`) before the allocation;
//! `malloc(0)` is platform-dependent and a negative `count`
//! underflows to a huge size on the unsigned-mul path inside LLVM, so
//! the guard turns "garbage allocation + eventual segfault on access"
//! into a clean abort at the offending call site.
//!
//! The guard is elided when sema's
//! `axle_sema::hir_builder::analysis::alloc_routing` stamps
//! [`MallocRuntimeCheck::None`] on the call site — sema already
//! rejects literal-zero/negative, so a literal positive `count`
//! propagates a `None` runtime check and the guard is skipped.
//! Dynamic counts carry [`MallocRuntimeCheck::RequireNonZero`] and
//! codegen emits the guard.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array::static_size_bytes;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_HEADER_SIZE, ARRAY_LEN_OFFSET};
use axle_hir::{HirExpr, HirType, MallocRuntimeCheck};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, PointerValue};
use inkwell::IntPredicate;

/// `malloc<T>(count)` — array allocation on the heap via the libc
/// `@malloc` declaration the single-element `HeapAlloc` path uses, so
/// the buffer survives the function that asked for it. Allocates the
/// `[ capacity | length ]` header plus `count * sizeof(T)` data bytes
/// and returns the pointer to element 0 (past the header).
///
/// Emits a runtime `count > 0` guard when sema stamped
/// `MallocRuntimeCheck::RequireNonZero` — see module docs.
pub(in crate::hir_codegen) fn malloc_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: &HirExpr,
    runtime_check: MallocRuntimeCheck,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let count_raw = cg.lower_expr(count)?.into_int_value();
    // Guard at the source width: after widening a negative count would
    // read as a huge positive value and slip past the `SLE 0` test.
    if matches!(runtime_check, MallocRuntimeCheck::RequireNonZero) {
        emit_array_size_guard(cg, count_raw)?;
    }
    let count = widen_count_to_i64(cg, count_raw)?;
    let elem_ty = cg.mcg.type_mapper.array_elem_storage_type(elem)?;
    let total = array_total_bytes(cg, count, elem_ty)?;
    // `i8` element ⇒ the request is exactly `total` bytes, through the
    // same inkwell `@malloc` the `new T()` path uses (consistent
    // signature module-wide); the header is laid out by hand.
    let base =
        cg.mcg
            .builder
            .build_array_malloc(cg.context.i8_type(), total, labels::LL_MALLOC_ARR)?;
    write_array_header(cg, base, count).map(Into::into)
}

/// Sign-extend a `malloc<T>(count)` count to the i64 width used for the
/// byte-size arithmetic and the `i64` header slots; a no-op when it is
/// already i64.
fn widen_count_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count: inkwell::values::IntValue<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    if count.get_type() == i64_ty {
        return Ok(count);
    }
    Ok(cg
        .mcg
        .builder
        .build_int_s_extend(count, i64_ty, labels::LL_ARR_COUNT_I64)?)
}

/// `ARRAY_HEADER_SIZE + count * sizeof(elem)`, as an i64 value.
///
/// When both the count and the element storage size are statically
/// known the whole byte count folds to one literal: LLVM rejects
/// `mul` / `add` *constant expressions* in bitcode, so a const-count
/// allocation (the common stdlib case, e.g. the HashMap ctor's
/// `malloc<i8>(32)`) must not emit a constexpr. A dynamic count emits
/// real instructions — one operand is a runtime value, so nothing
/// folds to a constexpr.
fn array_total_bytes<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count: inkwell::values::IntValue<'ctx>,
    elem_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let elem_size = static_size_bytes(elem_ty);
    // A *constant* count reaching here is sema-proven positive (literal
    // `≤ 0` is rejected upstream), so reading it zero-extended is the
    // correct unsigned byte count; `checked_mul`/`checked_add` abort on
    // the (unreachable) overflow rather than wrap.
    if let (Some(count_const), Some(sz)) = (count.get_zero_extended_constant(), elem_size) {
        let bytes = count_const
            .checked_mul(sz)
            .and_then(|data| data.checked_add(ARRAY_HEADER_SIZE))
            .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_SIZE_OVERFLOW))?;
        return Ok(i64_ty.const_int(bytes, false));
    }
    let size_v = match elem_size {
        Some(sz) => i64_ty.const_int(sz, false),
        None => elem_ty
            .size_of()
            .ok_or_else(|| internal_err(msg::MALLOC_ARRAY_UNSIZED_ELEMENT))?,
    };
    let data_bytes = cg
        .mcg
        .builder
        .build_int_mul(count, size_v, labels::LL_ARR_DATA_BYTES)?;
    let header = i64_ty.const_int(ARRAY_HEADER_SIZE, false);
    Ok(cg
        .mcg
        .builder
        .build_int_add(data_bytes, header, labels::LL_ARR_TOTAL_BYTES)?)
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
    // SAFETY: `base` is the result of `build_array_malloc`, a valid
    // non-null pointer to an allocation of `ARRAY_HEADER_SIZE + data`
    // bytes, so offsetting by `ARRAY_HEADER_SIZE` lands one-past the
    // header (the user element-0). inkwell's `build_gep` is `unsafe`
    // only as an API boundary — LLVM GEP computes an address without
    // dereferencing, so no memory is touched here.
    let user = unsafe {
        cg.mcg.builder.build_gep(
            cg.context.i8_type(),
            base,
            &[header],
            labels::LL_ARR_HDR_USER_GEP,
        )?
    };
    let cap_slot = header_slot(cg, user, ARRAY_CAP_OFFSET, labels::LL_ARR_HDR_CAP_GEP)?;
    cg.mcg.builder.build_store(cap_slot, count)?;
    let len_slot = header_slot(cg, user, ARRAY_LEN_OFFSET, labels::LL_ARR_HDR_LEN_GEP)?;
    cg.mcg.builder.build_store(len_slot, count)?;
    Ok(user)
}

/// GEP to the header slot `offset` bytes from the user-visible
/// pointer. The single place dynamic-array header arithmetic lives,
/// driven by the `ARRAY_*_OFFSET` constants — shared by the allocation
/// (header write), the free paths, and the dynamic bounds guard.
pub(in crate::hir_codegen) fn header_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    user_ptr: PointerValue<'ctx>,
    offset: i64,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let off = cg.context.i64_type().const_int(offset as u64, true);
    // SAFETY: `user_ptr` is the user element-0 pointer of a buffer that
    // always carries the `ARRAY_HEADER_SIZE`-byte header, so the in-range
    // `ARRAY_*_OFFSET` (a small negative, into the header) and forward
    // element offsets stay within the allocation. `build_gep` is `unsafe`
    // only as an inkwell API boundary — it emits a non-dereferencing
    // address computation.
    Ok(unsafe {
        cg.mcg
            .builder
            .build_gep(cg.context.i8_type(), user_ptr, &[off], label)?
    })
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

/// Emit `if (count <= 0) { axle_panic_msg(...); unreachable; }`
/// and leave the builder positioned in the `ok` continuation block
/// so the caller can keep emitting the malloc.
///
/// The shared `emit_runtime_guard` helper owns the panic_bb /
/// ok_bb / cond_branch / position_at_end dance — this site only
/// builds the `count <= 0` condition.
fn emit_array_size_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count_v: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::runtime_call::emit_runtime_guard;

    let zero = count_v.get_type().const_zero();
    let bad = cg.mcg.builder.build_int_compare(
        IntPredicate::SLE,
        count_v,
        zero,
        labels::LL_ARR_SIZE_CMP,
    )?;
    emit_runtime_guard(
        cg,
        bad,
        labels::LL_ARR_SIZE_PANIC,
        labels::LL_ARR_SIZE_OK,
        labels::LL_ARR_SIZE_ABORT,
        "array allocation: count must be > 0",
    )
}
