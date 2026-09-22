//! `x++`, `x--`, `++x`, `--x` lowering.
//!
//! Reuses `super::assign::apply_arith_op` for the +/- step and
//! `super::after_store::after_store` for what the write then owes, so this
//! path and the compound-assignment one share both implementations.
//!
//! ## Overflow
//!
//! The `+ 1` / `- 1` step is emitted via `apply_arith_op` — same
//! `add` / `sub` instructions as bare `x = x + 1`, no `nsw` / `nuw`
//! flags. Matches Axle's spec-level wrap semantics
//! (see `axle_sema::hir_builder::expr::arith_binary` doc-comment):
//! `x++` on `i32::MAX` wraps to `i32::MIN`, never traps. Float
//! `x++` follows IEEE 754 (saturates at ±Inf).

use axle_hir::{ArithOp, HirLValue, HirType, IncDecOp};

use axle_codegen_kernel::ir::Value;
use axle_codegen_kernel::widths::SignFill;

use super::after_store::{after_store, attach_field_tbaa_load, Written};
use super::assign::apply_arith_op;
use super::lvalue::lvalue_ptr;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::tbaa::AliasTag;
use crate::hir_codegen::{array_storage, ProgramCodegen};
use crate::labels;

pub(in crate::hir_codegen) fn inc_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    op: IncDecOp,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let addr = lvalue_ptr(cg, target)?;
    let is_array_elem = array_storage::is_array_element_target(target);
    // Load through the array's storage shape and narrow to the HIR shape,
    // keeping read↔write in lock-step on the storage form exactly like
    // `compound` / `assign`. `inc_dec` only reaches numeric element types
    // (sema rejects a non-numeric `++`/`--`), whose storage == map, so
    // this is a no-op today; it keeps the three callers from drifting.
    let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;
    // Load through `load_with` (not a raw `build_load`) so `x++` carries the
    // same TBAA / `!align` / `!noundef` metadata as the `x += 1` compound
    // path — the read-modify-write choreography must not drift between the two
    // callers, and a raw load silently strips the aliasing info the optimiser
    // uses. Under a reinterpreting place the door states none of it, which is
    // the same answer at both callers.
    let loaded = cg.load_with(
        addr,
        result_ty,
        labels::LL_ID_LOAD,
        AliasTag::of_place(target),
    )?;
    attach_field_tbaa_load(cg, target, loaded)?;
    let current = array_storage::narrow_to_hir(cg, loaded, result_ty)?;
    // The load consumed the slot's most recent store; drop it from the
    // pending-store DSE tracker so the upcoming increment store doesn't
    // erase the init store this read depends on (a raw `build_load` on
    // a local pointer bypasses the invariant `load_local` maintains).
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
    let new_val = apply_arith_op(cg, arith_op, current, one, result_ty)?;
    // Widen back to the storage shape before the store so an array-element
    // slot is written at its full storage width (no-op for the numeric
    // element types `inc_dec` actually reaches).
    let stored = if is_array_elem {
        array_storage::widen_to_storage(cg, new_val, result_ty)?
    } else {
        new_val
    };
    let store_inst = cg.store_with(addr, stored, result_ty, AliasTag::of_place(target))?;
    // `arr[i]++` writes through `ptr`, so it owes the same four as `assign` /
    // `compound` — not least the GEP forwarding cache, or a later `arr[i]` read
    // in this block would observe the pre-increment value an earlier load
    // cached.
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
    // Post-fix returns the old value, pre-fix the new one.
    Ok(match op {
        IncDecOp::PostInc | IncDecOp::PostDec => current,
        IncDecOp::PreInc | IncDecOp::PreDec => new_val,
    })
}
