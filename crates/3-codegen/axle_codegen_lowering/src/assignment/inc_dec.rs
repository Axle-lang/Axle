//! `x++`, `x--`, `++x`, `--x` lowering.
//!
//! Reuses [`super::assign`]'s `apply_arith_op` for the +/- step and
//! [`super::after_store`] for what the write then owes, so this path and the
//! compound-assignment one share both.
//!
//! ## Overflow
//!
//! The step is the exact operation, the same as `x = x + 1`: its overflow
//! follows `ArithOverflow::PLAIN_OPERATOR` unless the node carries the range
//! engine's proof that it cannot leave the width (the semantics `ops::overflow`
//! lowers from the node's `exactness`). Float `x++` follows IEEE 754 (overflows
//! to ±Inf).

use axle_hir_core::ops::{ArithOp, IncDecOp};
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirIncDecExpr;

use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::widths::SignFill;

use super::after_store::{after_store, attach_field_tbaa_load, Written};
use super::assign::{apply_arith_op, CompoundOperands};
use super::lvalue::lvalue_ptr;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::tbaa::AliasTag;
use crate::{array_storage, ProgramCodegen};

/// Lowers `x++` / `x--` / `++x` / `--x`; a postfix form yields the old value,
/// a prefix form the new one.
pub(crate) fn inc_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    step: &HirIncDecExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let (target, op) = (&step.target, step.op);
    let addr = lvalue_ptr(cg, target)?;
    let is_array_elem = array_storage::is_array_element_target(target);
    // Only numeric element types reach here, whose storage shape is their mapped
    // shape, so the narrow below is a no-op that keeps read and write in step
    // with `compound` / `assign`.
    let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;
    // `load_with` gives `x++` the TBAA / `!align` / `!noundef` metadata of the
    // `x += 1` path; a raw load strips the aliasing info. Under a reinterpreting
    // place the door states none of it, for both callers alike.
    let loaded = cg.load_with(
        addr,
        result_ty,
        labels::LL_ID_LOAD,
        AliasTag::of_place(target),
    )?;
    attach_field_tbaa_load(cg, target, loaded)?;
    let current = array_storage::narrow_to_hir(cg, loaded, result_ty)?;
    // The load consumed the slot's last store: without dropping its pending
    // entry the increment store would erase the init store this read depends on.
    if let Some(id) = target.as_local() {
        cg.drop_pending_local_store(id.0);
    }
    let one: Value<'ctx> = if let Some(it) = llvm_ty.as_int() {
        it.const_bits(1, SignFill::SignExtended).into()
    } else if let Some(ft) = llvm_ty.as_float() {
        ft.const_value(1.0).into()
    } else {
        return Err(internal_err(msg::INC_DEC_NON_NUMERIC));
    };
    let arith_op = match op {
        IncDecOp::PreInc | IncDecOp::PostInc => ArithOp::Add,
        IncDecOp::PreDec | IncDecOp::PostDec => ArithOp::Sub,
    };
    let new_val = apply_arith_op(
        cg,
        arith_op,
        CompoundOperands {
            lhs: current,
            rhs: one,
            rhs_ty: result_ty,
            result_ty,
            exactness: step.exactness,
        },
    )?;
    // No-op for the numeric element types that reach here.
    let stored = if is_array_elem {
        array_storage::widen_to_storage(cg, new_val, result_ty)?
    } else {
        new_val
    };
    let store_inst = cg.store_with(addr, stored, result_ty, AliasTag::of_place(target))?;
    // `arr[i]++` owes the same four as `assign` / `compound`; skipping the GEP
    // forwarding cache would let a later `arr[i]` read see the pre-increment value.
    after_store(
        cg,
        target,
        Written {
            inst: store_inst,
            addr,
            hir_shaped: new_val,
            storage_shaped: stored,
        },
    )?;
    Ok(match op {
        IncDecOp::PostInc | IncDecOp::PostDec => current,
        IncDecOp::PreInc | IncDecOp::PreDec => new_val,
    })
}
