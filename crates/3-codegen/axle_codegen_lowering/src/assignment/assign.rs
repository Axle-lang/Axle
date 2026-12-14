//! `target = value` and compound (`+=`, `-=`, …) lowering.
//!
//! Decides *what* is written where. What the write then owes the caches and
//! the metadata is [`super::after_store`]'s, and what a value must become to
//! occupy its slot is [`super::store_shape`]'s. The arithmetic dispatch stays
//! here and is shared with [`super::inc_dec`], the single-step special case of
//! the compound path.

use axle_hir_core::ops::{ArithOp, BitOp, CompoundOp};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::OverflowSafety;

use axle_hir::expr::{HirAssignExpr, HirCompoundExpr, HirLValue};

use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Value};

use super::after_store::{after_store, attach_field_tbaa_load, Written};
use super::lvalue::lvalue_ptr;
use super::store_shape::reconcile_store_shape;
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::numeric::coerce_numeric;
use crate::ops::{self, DivGuardClauses, DivPlan};
use crate::optimization::tbaa::AliasTag;
use crate::read::class;
use crate::{array_storage, ProgramCodegen};

/// Lowers `target = value` and returns the assigned value, so `=` reads as an
/// expression. The RHS is coerced to the slot width (and `Bool` to the `i8`
/// array-storage shape) before the store.
pub(crate) fn assign<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    assignment: &HirAssignExpr,
    target_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let (target, value) = (&assignment.target, &assignment.value);

    // A field whose child lives inside its parent has no pointer slot to store
    // into: the write *is* the construction. Decided before the lvalue is
    // resolved, because the two paths want the same GEP for opposite reasons —
    // one to store through, one to build in.
    if let HirLValue::Field {
        receiver,
        index,
        origin,
        ..
    } = target
    {
        if class::inlined_child(cg, *origin, *index).is_some() {
            let field = super::FieldRef {
                index: *index,
                origin: *origin,
            };

            return super::inlined_field::assign_into_inlined_field(cg, receiver, field, value);
        }
    }

    let addr = lvalue_ptr(cg, target)?;
    let v = cg.lower_expr(value)?;

    // A value that never came back (a call that ends the process) leaves nothing
    // to store, and the block admits no further instruction.
    if cg.current_block_is_terminated() {
        return Ok(v);
    }

    // A `Unit` in a differently-typed slot is a **diverging** arm: every path
    // left, but both `catch` arms need one shape. It cannot run, so give it the
    // slot's own zero, not the placeholder `i8` — compared against the
    // **address**, not `target_ty`, since sema stamps the arm's type.
    let v = if matches!(value.ty, HirType::Unit) && v.repr() != addr.holds() {
        cg.zero_of(addr.holds())
    } else {
        v
    };

    // Byte-wide `bool[]` stores let LLVM vectorise / memset / memcpy them.
    let stored = if array_storage::is_array_element_target(target) {
        array_storage::widen_to_storage(cg, v, target_ty)?
    } else {
        v
    };

    let reconciled = reconcile_store_shape(cg, addr, stored)?;
    let store_inst = cg.store_with(addr, reconciled, target_ty, AliasTag::of_place(target))?;
    after_store(
        cg,
        target,
        Written {
            inst: store_inst,
            addr,
            hir_shaped: v,
            storage_shaped: stored,
        },
    )?;
    Ok(v)
}

/// Lowers a compound assignment (`+=`, `|=`, …) through one resolved lvalue
/// pointer and returns the combined value.
pub(crate) fn compound<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    compound: &HirCompoundExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let (op, target, value) = (compound.op, &compound.target, &compound.value);

    // One `lvalue_ptr` call evaluates the side effects of `arr[f()] |= 1` once.
    let addr = lvalue_ptr(cg, target)?;
    let is_array_elem = array_storage::is_array_element_target(target);

    // The read width is the address's — for an element the *storage* shape
    // (`Bool` → i8) the `ElemGep` was computed through, keeping read↔write in
    // lock-step. `narrow_to_hir` below takes the value back to the HIR shape
    // (i8 → i1), which asks `result_ty`, not a width.
    let loaded = cg.load_with(
        addr,
        result_ty,
        labels::LL_CPD_LOAD,
        AliasTag::of_place(target),
    )?;
    attach_field_tbaa_load(cg, target, loaded)?;
    let current = array_storage::narrow_to_hir(cg, loaded, result_ty)?;

    // The load consumed the slot's last store: without dropping its pending
    // entry the compound store would erase the init store this read depends on.
    // `load_local` honours the same invariant; a raw `typed_load` does not.
    if let Some(id) = target.as_local() {
        cg.drop_pending_local_store(id.0);
    }

    let rhs = cg.lower_expr(value)?;
    let operands = CompoundOperands {
        lhs: current,
        rhs,
        rhs_ty: &value.ty,
        result_ty,
        exactness: compound.exactness,
    };

    let combined = match op {
        CompoundOp::Arith(a) => apply_arith_op(cg, a, operands)?,
        CompoundOp::Bit(b) => apply_bit_op(cg, b, operands)?,
    };

    // i1 → i8 for `bool[]`: the byte-wide slot is fully written, and the
    // forwarding cache gets the storage-shaped value its readers narrow.
    let stored = if is_array_elem {
        array_storage::widen_to_storage(cg, combined, result_ty)?
    } else {
        combined
    };

    let store_inst = cg.store_with(addr, stored, result_ty, AliasTag::of_place(target))?;
    after_store(
        cg,
        target,
        Written {
            inst: store_inst,
            addr,
            hir_shaped: combined,
            storage_shaped: stored,
        },
    )?;
    Ok(combined)
}

/// The two operands of a compound step and the types that reconcile them: the
/// right side is coerced from `rhs_ty` to the target's `result_ty`.
pub(super) struct CompoundOperands<'a, 'ctx> {
    /// The target's current value.
    pub lhs: Value<'ctx>,
    pub rhs: Value<'ctx>,
    pub rhs_ty: &'a HirType,
    /// The target's type, which is also the left operand's.
    pub result_ty: &'a HirType,
    /// What the node's source meant by an integer result outside the width, and
    /// the engine's verdict on it; inert for a float, a vector or a bitwise step.
    pub exactness: OverflowSafety,
}

/// Bit-family counterpart of [`apply_arith_op`]: a `Compound { op: Bit(_) }`
/// lowers to the same LLVM instruction as a stand-alone `BitBinary`, without
/// re-walking the target.
fn apply_bit_op<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: BitOp,
    operands: CompoundOperands<'_, 'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let CompoundOperands {
        lhs,
        rhs,
        rhs_ty,
        result_ty,
        exactness: _,
    } = operands;

    // `coerce_numeric` is a no-op on `Vec` and the integer extractions below
    // refuse a lane bundle, so a vector compound takes the stand-alone
    // operator's vector door first, with the lane's signedness.
    if let HirType::Vec { .. } = result_ty {
        let reading = Signedness::from_signed(result_ty.scalar_signedness().is_signed());
        return ops::bit_vector(cg, ops::VectorBitOperands { op, lhs, rhs }, reading);
    }

    let lhs = coerce_numeric(cg, lhs, result_ty, result_ty)?;
    let rhs = coerce_numeric(cg, rhs, rhs_ty, result_ty)?;

    // Sema's compound bitwise gate (E0001) makes both sides integers; the typed
    // guard turns a gate regression into an error rather than a crash.
    let l = downcast::expect_int(lhs, msg::COMPOUND_BIT_NON_INTEGER)?;
    let r = downcast::expect_int(rhs, msg::COMPOUND_BIT_NON_INTEGER)?;

    // `x >>= n` must select the same instruction `x = x >> n` does — the shifted
    // value's signedness. `result_ty` is the target's type, which for a compound
    // assignment *is* the left operand (the witness `HirBitBinary::signedness`
    // carries on the stand-alone path); both read `scalar_signedness`.
    let signed = result_ty.scalar_signedness().is_signed();
    let out: Int<'ctx> = match op {
        BitOp::And => cg.ir().and(l, r, labels::LL_AND)?,
        BitOp::Or => cg.ir().or(l, r, labels::LL_OR)?,
        BitOp::Xor => cg.ir().xor(l, r, labels::LL_XOR)?,
        BitOp::Shl => cg.ir().left_shift(l, r, labels::LL_SHL)?,
        BitOp::Shr => {
            let label = if signed {
                labels::LL_ASHR
            } else {
                labels::LL_LSHR
            };
            cg.ir()
                .right_shift(l, r, Signedness::from_signed(signed), label)?
        }
        BitOp::Ushr => cg
            .ir()
            .right_shift(l, r, Signedness::Unsigned, labels::LL_LSHR)?,
    };

    Ok(out.into())
}

/// Applies an `ArithOp` to a compound step, picking the float, integer or
/// vector family from `result_ty`. Shared by `compound` and `inc_dec`, so the
/// dispatch table lives once.
///
/// Both operands are coerced to `result_ty` first: `n_i64 += i32_literal` would
/// otherwise feed mismatched widths to the integer ops, which is invalid IR.
pub(super) fn apply_arith_op<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    operands: CompoundOperands<'_, 'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let CompoundOperands {
        lhs,
        rhs,
        rhs_ty,
        result_ty,
        exactness,
    } = operands;

    // A vector compound takes the stand-alone vector path so the lane-wise
    // division guard and lane signedness apply; `coerce_numeric` is a no-op on
    // `Vec` and the scalar extractions refuse a lane bundle, so this comes first.
    if let HirType::Vec { elem, .. } = result_ty {
        let operands = ops::ArithOperands { op, lhs, rhs };
        let plan = DivPlan {
            clauses: DivGuardClauses::Full,
            signedness: elem.scalar_signedness(),
        };

        return ops::arith_vector(cg, operands, plan);
    }

    let lhs = coerce_numeric(cg, lhs, result_ty, result_ty)?;
    let rhs = coerce_numeric(cg, rhs, rhs_ty, result_ty)?;
    if result_ty.is_float() {
        // The stand-alone float path keeps the FpMode stamping on `x /= y`.
        let l = downcast::expect_float(lhs, msg::COMPOUND_ARITH_NON_FLOAT)?;
        let r = downcast::expect_float(rhs, msg::COMPOUND_ARITH_NON_FLOAT)?;
        let out = ops::arith_float(cg, ops::ArithOperands { op, lhs: l, rhs: r })?;
        Ok(out.into())
    } else {
        // The stand-alone path keeps the div / rem guard on `x /= y`; the
        // target's type is the left operand, so it names `udiv` vs `sdiv`.
        let l = downcast::expect_int(lhs, msg::COMPOUND_ARITH_NON_INTEGER)?;
        let r = downcast::expect_int(rhs, msg::COMPOUND_ARITH_NON_INTEGER)?;

        // `+= -= *=` and `++ --` read the node's meaning and verdict through the
        // same table as the stand-alone operators: checked, flagged or wrapping.
        if let Some(op) = ops::CheckedOp::of(op) {
            let plan = ops::OverflowPlan {
                op,
                safety: exactness,
                signedness: result_ty.scalar_signedness(),
            };

            let out = ops::lower_int(cg, plan, ops::IntOperands { lhs: l, rhs: r })?;
            return Ok(out.into());
        }

        // No per-node `div_guard` stamp exists on a compound target, so every
        // guard clause stays.
        let plan = DivPlan {
            clauses: DivGuardClauses::Full,
            signedness: result_ty.scalar_signedness(),
        };

        let out = ops::arith_int(cg, ops::ArithOperands { op, lhs: l, rhs: r }, plan)?;
        Ok(out.into())
    }
}
