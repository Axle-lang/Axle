//! `x++`, `x--`, `++x`, `--x` lowering.
//!
//! Reuses `super::assign::apply_arith_op` and
//! `super::assign::refresh_local_cache_after_store` so the +/- step
//! and the post-store cache update share their implementations
//! with the compound-assignment path.
//!
//! ## Overflow
//!
//! The `+ 1` / `- 1` step is emitted via `apply_arith_op` — same
//! `add` / `sub` instructions as bare `x = x + 1`, no `nsw` / `nuw`
//! flags. Matches Axle's spec-level wrap semantics
//! (see `axle_sema::hir_builder::expr::arith_binary` doc-comment):
//! `x++` on `i32::MAX` wraps to `i32::MIN`, never traps. Float
//! `x++` follows IEEE 754 (saturates at ±Inf).

use super::assign::{
    apply_arith_op, attach_field_tbaa_load, attach_field_tbaa_store, record_gep_store_forwarding,
    refresh_local_cache_after_store, track_pending_store_for_dse,
};
use super::lvalue::lvalue_ptr;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{ArithOp, HirLValue, HirType, IncDecOp};
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn inc_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    op: IncDecOp,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let is_array_elem = crate::hir_codegen::array_storage::is_array_element_target(target);
    // Load through the array's storage shape and narrow to the HIR shape,
    // keeping read↔write in lock-step on the storage form exactly like
    // `compound` / `assign`. `inc_dec` only reaches numeric element types
    // (sema rejects a non-numeric `++`/`--`), whose storage == map, so
    // this is a no-op today; it keeps the three callers from drifting.
    let storage_ty = if is_array_elem {
        cg.mcg.type_mapper.array_elem_storage_type(result_ty)?
    } else {
        cg.mcg.type_mapper.map(result_ty)?
    };
    let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;
    // Load through `typed_load` (not a raw `build_load`) so `x++` carries
    // the same TBAA / `!align` / `!noundef` metadata as the `x += 1`
    // compound path — the read-modify-write choreography must not drift
    // between the two callers, and a raw load silently strips the
    // aliasing info the optimiser uses.
    let loaded = cg.typed_load(storage_ty, ptr, result_ty, labels::LL_ID_LOAD)?;
    attach_field_tbaa_load(cg, target, loaded)?;
    let current = crate::hir_codegen::array_storage::narrow_to_hir(cg, loaded, result_ty)?;
    // The load consumed the slot's most recent store; drop it from the
    // pending-store DSE tracker so the upcoming increment store doesn't
    // erase the init store this read depends on (a raw `build_load` on
    // a local pointer bypasses the invariant `load_local` maintains).
    if let Some(id) = target.as_local() {
        cg.drop_pending_local_store(id.0);
    }
    let one: BasicValueEnum<'ctx> = match llvm_ty {
        inkwell::types::BasicTypeEnum::IntType(it) => it.const_int(1, true).into(),
        inkwell::types::BasicTypeEnum::FloatType(ft) => ft.const_float(1.0).into(),
        _ => return Err(internal_err(msg::INC_DEC_NON_NUMERIC)),
    };
    let arith_op = match op {
        IncDecOp::PreInc | IncDecOp::PostInc => ArithOp::Add,
        IncDecOp::PreDec | IncDecOp::PostDec => ArithOp::Sub,
    };
    let new_val = apply_arith_op(cg, arith_op, current, one, result_ty)?;
    // Widen back to the storage shape before the store so an array-element
    // slot is written at its full storage width (no-op for the numeric
    // element types `inc_dec` actually reaches).
    let stored = if is_array_elem {
        crate::hir_codegen::array_storage::widen_to_storage(cg, new_val, result_ty)?
    } else {
        new_val
    };
    let store_inst = cg.typed_store(ptr, stored, result_ty)?;
    attach_field_tbaa_store(cg, target, store_inst)?;
    refresh_local_cache_after_store(cg, target, new_val);
    track_pending_store_for_dse(cg, target, store_inst);
    // `arr[i]++` writes through `ptr` and must invalidate / refresh
    // the GEP store-forwarding cache for the same SSA pointer, or a
    // subsequent `arr[i]` read in the same block would observe the
    // pre-increment value cached by an earlier load. The cache holds
    // the storage-shaped value the read seeder runs back through
    // `narrow_to_hir`, matching `assign` / `compound`.
    record_gep_store_forwarding(cg, target, ptr, stored);
    // Post-fix returns the old value, pre-fix the new one.
    Ok(match op {
        IncDecOp::PostInc | IncDecOp::PostDec => current,
        IncDecOp::PreInc | IncDecOp::PreDec => new_val,
    })
}
