//! `target = value` and compound (`+=`, `-=`, …) lowering.
//!
//! Decides *what* is written where. What the write then owes the caches and
//! the metadata is [`super::after_store`]'s, and what a value must become to
//! occupy its slot is [`super::store_shape`]'s. The arithmetic dispatch stays
//! here and is shared with [`super::inc_dec`], the single-step special case of
//! the compound path.

use axle_hir::{ArithOp, BitOp, CompoundOp, HirExpr, HirLValue, HirType};

use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Int, Value};

use super::after_store::{after_store, attach_field_tbaa_load, Written};
use super::lvalue::lvalue_ptr;
use super::store_shape::reconcile_store_shape;
use crate::error::{msg, CodegenError};
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::ops::{self, DivGuardClauses};
use crate::hir_codegen::optimization::tbaa::AliasTag;
use crate::hir_codegen::read::class;
use crate::hir_codegen::{array_storage, ProgramCodegen};
use crate::labels;

/// Lower `target = value`: resolve the lvalue pointer, coerce the RHS
/// to the slot width (and `Bool`→`i8` array-storage shape), store, then
/// refresh the load / DSE / GEP-forwarding caches. Returns the assigned
/// value so `=` reads as an expression.
pub(in crate::hir_codegen) fn assign<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    value: &HirExpr,
    target_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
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
            return super::assign_into_inlined_field(cg, receiver, *index, *origin, value);
        }
    }
    let addr = lvalue_ptr(cg, target)?;
    let v = cg.lower_expr(value)?;
    // A `Unit` in a differently-typed slot is a **diverging** arm: every path
    // left, but both `catch` arms need one shape. It cannot run, so give it the
    // slot's own zero, not the placeholder `i8` — compared against the
    // **address**, not `target_ty`, since sema stamps the arm's type.
    let v = if matches!(value.ty, HirType::Unit) && v.repr() != addr.holds() {
        cg.zero_of(addr.holds())
    } else {
        v
    };
    // Coerce to the slot width before store — sema accepts narrower
    // initialisers for wider slots (e.g. `let n : i64 = i32_param`),
    // but LLVM `store` needs an exact-width match.
    let v = coerce_numeric(cg, v, &value.ty, target_ty)?;
    // Widen `Bool` to its array storage shape (i8) when writing to an
    // array element so LLVM sees consecutive byte-wide stores and can
    // vectorise / memset / memcpy them.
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

/// Lower a compound assignment (`+=`, `|=`, …): resolve the lvalue
/// once, load the current value, apply `op` against the RHS, and store
/// the result back through the same pointer. Returns the combined value.
pub(in crate::hir_codegen) fn compound<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CompoundOp,
    target: &HirLValue,
    value: &HirExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    // Single `lvalue_ptr` call: any side effects in the target's
    // index / field path (e.g. `arr[f()] |= 1`) are evaluated once.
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
    // The load consumed the slot's most recent store, so that pending-store entry
    // must be dropped. Without this the upcoming compound store would erase the
    // init store this read depends on and the load would read uninitialised
    // memory. `load_local` honours the same invariant; a raw `typed_load` does not.
    if let Some(id) = target.as_local() {
        cg.drop_pending_local_store(id.0);
    }
    let rhs = cg.lower_expr(value)?;
    let operands = CompoundOperands {
        lhs: current,
        rhs,
        rhs_ty: &value.ty,
        result_ty,
    };
    let combined = match op {
        CompoundOp::Arith(a) => apply_arith_op(cg, a, operands)?,
        CompoundOp::Bit(b) => apply_bit_op(cg, b, operands)?,
    };
    // Widen the result back to the storage shape (i1 → i8 for `bool[]`)
    // before the store so the byte-wide slot is fully written; the
    // forwarding cache is seeded with the same storage-shaped value the
    // read seeder expects to `narrow_to_hir`.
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
}

/// Bit-family counterpart of [`apply_arith_op`]. Mirrors the dispatch
/// in `crate::hir_codegen::ops::bit` so a `Compound { op: Bit(_) }` lowers
/// to the same LLVM instruction as a stand-alone `BitBinary` —
/// without re-walking the target.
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
    } = operands;
    // `coerce_numeric` is a no-op on `Vec` and the integer extractions below
    // refuse a lane bundle, so a vector compound takes the stand-alone
    // operator's vector door first, with the lane's signedness.
    if let HirType::Vec { .. } = result_ty {
        let reading = Signedness::from_signed(result_ty.scalar_signedness().is_signed());
        return ops::bit_vector(cg, op, lhs, rhs, reading);
    }
    let lhs = coerce_numeric(cg, lhs, result_ty, result_ty)?;
    let rhs = coerce_numeric(cg, rhs, rhs_ty, result_ty)?;
    // Defence in depth: sema's compound bitwise gate rejects non-integer
    // operands (E0001), so both sides are integers here. Extract through the
    // typed guard so a narrowing that assumed the kind could not crash the
    // compiler if the gate ever regressed.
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
    operands: CompoundOperands<'_, 'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let CompoundOperands {
        lhs,
        rhs,
        rhs_ty,
        result_ty,
    } = operands;
    // SIMD compound (`v += w`, `v /= w`): route through the shared vector path so
    // the lane-wise division guard and lane signedness apply as for a stand-alone
    // `v + w`. `coerce_numeric` is a no-op on `Vec` and the scalar extractions
    // would refuse a lane bundle, so this branch must come first.
    if let HirType::Vec { elem, .. } = result_ty {
        return ops::arith_vector(cg, op, lhs, rhs, elem.scalar_signedness());
    }
    let lhs = coerce_numeric(cg, lhs, result_ty, result_ty)?;
    let rhs = coerce_numeric(cg, rhs, rhs_ty, result_ty)?;
    if result_ty.is_float() {
        // Delegate to the standalone float path so the divisor-zero
        // guard (and FpMode stamping) fires on compound `x /= y` too;
        // the shared helper owns the canonical per-op label.
        let l = downcast::expect_float(lhs, msg::COMPOUND_ARITH_NON_FLOAT)?;
        let r = downcast::expect_float(rhs, msg::COMPOUND_ARITH_NON_FLOAT)?;
        let out = ops::arith_float(cg, op, l, r)?;
        Ok(out.into())
    } else {
        // Delegate to the standalone arith path so the div / rem guard fires on
        // `x /= y` too. The target's type is the left operand, so it names the
        // instruction family (`udiv` vs `sdiv`) the stand-alone operator picks.
        let l = downcast::expect_int(lhs, msg::COMPOUND_ARITH_NON_INTEGER)?;
        let r = downcast::expect_int(rhs, msg::COMPOUND_ARITH_NON_INTEGER)?;
        // No per-node `div_guard` stamp exists on a compound target, so every
        // guard clause stays.
        let out = ops::arith_int(
            cg,
            op,
            l,
            r,
            result_ty.scalar_signedness(),
            DivGuardClauses::Full,
        )?;
        Ok(out.into())
    }
}
