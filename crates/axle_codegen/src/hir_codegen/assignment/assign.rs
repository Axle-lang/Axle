//! `target = value` and compound (`+=`, `-=`, …) lowering.
//!
//! Shares the cache-refresh / arithmetic-dispatch helpers with
//! [`super::inc_dec`] — the helpers live here because `assign` and
//! `compound` are the primary callers and `inc_dec` is the
//! single-step special case.

use super::super::numeric::coerce_numeric;
use super::super::{HeapPtrSlot, ProgramCodegen};
use super::lvalue::lvalue_ptr;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{ArithOp, HirExpr, HirLValue, HirType};
use inkwell::values::{BasicValueEnum, IntValue};

pub(in crate::hir_codegen) fn assign<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    value: &HirExpr,
    target_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let v = cg.lower_expr(value)?;
    // Coerce to the slot width before store — sema accepts narrower
    // initialisers for wider slots (e.g. `let n : i64 = i32_param`),
    // but LLVM `store` needs an exact-width match.
    let v = coerce_numeric(cg, v, target_ty)?;
    // Widen `Bool` to its array storage shape (i8) when writing to an
    // array element so LLVM sees consecutive byte-wide stores and can
    // vectorise / memset / memcpy them.
    let stored = if is_array_element_target(target) {
        super::super::array_storage::widen_to_storage(cg, v, target_ty)?
    } else {
        v
    };
    cg.mcg.builder.build_store(ptr, stored)?;
    refresh_local_cache_after_store(cg, target, v);
    Ok(v)
}

pub(in crate::hir_codegen) fn compound<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    target: &HirLValue,
    value: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;
    let current = cg
        .mcg
        .builder
        .build_load(llvm_ty, ptr, labels::LL_CPD_LOAD)?;
    let rhs = cg.lower_expr(value)?;
    let combined = apply_arith_op(cg, op, current, rhs, result_ty, labels::LL_CPD)?;
    cg.mcg.builder.build_store(ptr, combined)?;
    refresh_local_cache_after_store(cg, target, combined);
    Ok(combined)
}

/// Refresh the per-block load cache after writing to `target`.
///
/// For `HirLValue::Local`, the value we just stored is exactly what
/// a subsequent read of the same local in the same block must
/// observe — record it directly so the next `load_local(id)` is a
/// cache hit instead of an `alloca` reload. This is store-forwarding
/// at the codegen level: at -O1+ mem2reg + GVN produce the same
/// shape, but at -O0 the unoptimised IR pays a load+store+load on
/// every `x = x + 1` style update. Dropping the second load matters
/// most in tight inner loops (rolling hash, accumulators, induction
/// counters that don't fit the for-of phi shape).
///
/// The heap-pointer cache for the same slot is **invalidated** in
/// the same call: `arr = otherArr` rebinds the buffer pointer, so
/// any cached `arr[i]` base pointer is stale. Caching the new
/// pointer would also be sound — the stored value *is* the new
/// buffer for pointer-typed locals — but it would mean threading
/// the pointer-typed `BasicValueEnum` through a narrow channel for
/// little gain in practice. Pessimistic invalidation keeps the
/// rule simple.
///
/// Field / index / deref writes go through pointers the cache
/// doesn't index, so they're a no-op here. Aliasing concerns
/// (call clobbers, `&local`) keep the same conservative full-clear
/// rules they had before — only the *single-local* invalidation is
/// upgraded to a store-forward.
pub(super) fn refresh_local_cache_after_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    new_value: BasicValueEnum<'ctx>,
) {
    match target {
        HirLValue::Local(id) => {
            // Local stores never go through the array-element widening
            // (`is_array_element_target` returns false for `Local`), so
            // `new_value` matches the alloca's HIR-typed shape and is
            // safe to feed back into `load_local`.
            cg.record_local_load(id.0, new_value);
            cg.invalidate_heap_ptr(HeapPtrSlot::Local(id.0));
        }
        HirLValue::Param(id) => {
            // `load_param` doesn't currently consult the load cache,
            // but a heap-pointer-typed param assigned through a
            // mutable param slot still must drop the cached buffer
            // pointer.
            cg.invalidate_heap_ptr(HeapPtrSlot::Param(id.0));
        }
        _ => {}
    }
}

/// `true` when the lvalue points at an array slot — the only case
/// where storage may be wider than the HIR element type. Other lvalue
/// shapes (locals, fields, derefs) follow the natural HIR mapping
/// because the alloca / GEP was emitted with that exact type.
fn is_array_element_target(lv: &HirLValue) -> bool {
    matches!(lv, HirLValue::Index { .. })
}

/// Apply an `ArithOp` to two same-typed scalar values, dispatching
/// on `result_ty` to pick float vs signed-int LLVM ops. Shared by
/// `compound` and `inc_dec` so the float/int dispatch table only
/// lives in one place — adding a new ArithOp variant fails to
/// compile in both call sites at once.
///
/// Both operands are coerced to `result_ty` before dispatch so a
/// compound like `n_i64 += i32_literal` doesn't feed mismatched
/// widths to `build_int_signed_div` (which is invalid LLVM IR).
pub(super) fn apply_arith_op<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: BasicValueEnum<'ctx>,
    rhs: BasicValueEnum<'ctx>,
    result_ty: &HirType,
    label: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lhs = coerce_numeric(cg, lhs, result_ty)?;
    let rhs = coerce_numeric(cg, rhs, result_ty)?;
    if matches!(result_ty, HirType::F32 | HirType::F64) {
        let b = &cg.mcg.builder;
        let l = lhs.into_float_value();
        let r = rhs.into_float_value();
        let out = match op {
            ArithOp::Add => b.build_float_add(l, r, label)?,
            ArithOp::Sub => b.build_float_sub(l, r, label)?,
            ArithOp::Mul => b.build_float_mul(l, r, label)?,
            ArithOp::Div => b.build_float_div(l, r, label)?,
            ArithOp::Mod => b.build_float_rem(l, r, label)?,
        };
        Ok(out.into())
    } else {
        let b = &cg.mcg.builder;
        let l = lhs.into_int_value();
        let r = rhs.into_int_value();
        let out: IntValue<'ctx> = match op {
            ArithOp::Add => b.build_int_add(l, r, label)?,
            ArithOp::Sub => b.build_int_sub(l, r, label)?,
            ArithOp::Mul => b.build_int_mul(l, r, label)?,
            ArithOp::Div => b.build_int_signed_div(l, r, label)?,
            ArithOp::Mod => b.build_int_signed_rem(l, r, label)?,
        };
        Ok(out.into())
    }
}
