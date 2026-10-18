//! `x op= v` — the read-modify-write assignments, and the short-circuit ones
//! that cannot be.
//!
//! The arithmetic (`+=`, `-=`, `*=`, `/=`, `%=`) and bitwise (`|=`, `&=`,
//! `^=`, `<<=`, `>>=`) families share the [`HirCompoundExpr`] variant so
//! codegen evaluates the target's index / field path exactly once. A float
//! `/=` / `%=` on a place that re-reading is free is the exception: it lowers
//! as `place = place / v` so the divisor proofs, which are stamped on the
//! stand-alone division, reach it. The
//! short-circuit family (`&&=`, `||=`, `??=`) cannot ride it — a
//! read-modify-write always evaluates its right-hand side — so it desugars to
//! `Assign(target, target OP value)` and is gated to side-effect-free targets.
//!
//! Split from [`super`], which owns the plain `=` and the increments: what is
//! here is the family whose right-hand side is *combined* with the slot's own
//! value rather than stored into it, and that is what every rule below turns
//! on.

use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{
    ArithOp, BitOp, CompoundOp, HirAssignExpr, HirCompoundExpr, HirExpr, HirExprKind, HirLValue,
    HirType, LogicOp, PlaceRef,
};

use super::classify::{classify_arith, classify_bit, classify_logical, LogicalCompound};
use super::narrowing::{
    invalidate_narrowing, invalidate_null_narrowing, invalidate_type_narrowing,
};
use super::{check_assignable, lvalue_type};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::binary::arith;
use crate::hir_builder::expr::binary::bit_vector::{self, VectorBitOperands};
use crate::hir_builder::expr::binary::shift_count;
use crate::hir_builder::expr::coerce::into_slot;
use crate::hir_builder::expr::{check_null_coalesce, convert_expression, logic_binary, lvalue};

/// The scalar compound bitwise gate, mirroring the stand-alone operator's
/// (`binary::bit::check`): both the target and the RHS must be integer. A
/// float / bool compound bit (`f &= g`, `b ^= c`) is rejected with the same
/// E0001 so codegen's `apply_bit_op` (which assumes integer operands) is never
/// reached on a non-integer one. Already-errored subtrees (`Unit` / `Error`)
/// pass through without a duplicate diagnostic.
///
/// A shift count is not assigned into the slot — `x >>= n` shifts by `n`, it
/// does not store it — so it is exempt from the assignability gate exactly as
/// `x >> n` is exempt from the join. Without the exemption `c >>= 1` on a `u32`
/// reports "cannot assign i32 to a slot of type u32", about a value that never
/// reaches the slot. `& | ^` do combine with the slot's value, so they keep it.
fn gate_scalar_bit_compound(
    ctx: &mut LowerCtx,
    bit: BitOp,
    ty: &HirType,
    rhs: &HirExpr,
    span: Span,
) {
    if !(ty.is_integer() || ty.is_deferred()) || !(rhs.ty.is_integer() || rhs.ty.is_deferred()) {
        let lv_p = ctx.pretty_type(ty);
        let rhs_p = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::bitwise_non_integer(&lv_p, &rhs_p, span));
    }
    if !bit.is_shift() {
        check_assignable(ctx, &rhs.ty, ty, span);
    }
}

pub(crate) fn lower(
    ctx: &mut LowerCtx,
    target: &AstExpression,
    op: &AstBinaryOp,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    // `x += 1` on a `u32` means the `u32` 1: the right-hand side flows into
    // the slot exactly as a plain assignment's does. Without the slot's type
    // a bare literal took its own default `i32` and the gate below reported
    // "cannot assign i32 to a slot of type u32" about a value that fits.
    let slot = compound_slot_type(ctx, &lv, op);
    let rhs = into_slot::lower_into_slot(ctx, value, slot.as_ref(), into_slot::SlotKind::Place);

    // Upstream already diagnosed an invalid target. Its type maps to
    // `Unit`, which the arith / bit assignability gates below would
    // misread as a mismatch and report a spurious second diagnostic.
    if matches!(lv, HirLValue::Error) {
        return ctx.make_error(span, HirType::Unit);
    }

    if let Some(arith) = classify_arith(op) {
        // Same target-type rule as plain `assign` — `x += y`
        // reports `x`'s type, not `y`'s.
        let ty = lvalue_type(ctx, &lv);
        // Mirror `assign`'s assignability gate so e.g. `s += 42`
        // where `s : String` is rejected.
        check_assignable(ctx, &rhs.ty, &ty, span);
        invalidate_narrowing(ctx, &lv, Some(&rhs));
        if is_float_division_of_free_place(&lv, &ty, arith, &rhs) {
            return float_division_assign(ctx, lv, arith, target, rhs, span);
        }
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(arith),
                target: lv,
                value: Box::new(rhs),
            }),
        );
    }

    if let Some(bit) = classify_bit(op) {
        // Bitwise compound (`x |= v`, `x &= v`, …): emit a real `Compound`
        // variant rather than desugaring to `Assign(BitBinary(read(target),
        // rhs))` — the desugar form re-evaluates any side-effecting target
        // subexpression (`arr[f()] |= 1` would call `f()` twice, once for the
        // read, once for the write).
        let ty = lvalue_type(ctx, &lv);
        // `x <<= n` shifts by the same count `x = x << n` does, confined to
        // the slot's width by the one rule both spellings read.
        let rhs = if bit.is_shift() {
            shift_count::confine(ctx, &ty, rhs, span)
        } else {
            rhs
        };
        // The vector rule is the stand-alone operator's, against the slot's
        // shape; it already broadcast a scalar count, so the scalar gate has
        // nothing left to say about a vector compound.
        let rhs = match bit_vector::check_operands(ctx, bit, &ty, rhs, span) {
            VectorBitOperands::Scalar(rhs) => {
                gate_scalar_bit_compound(ctx, bit, &ty, &rhs, span);
                rhs
            }
            VectorBitOperands::Accepted(rhs) | VectorBitOperands::Rejected(rhs) => rhs,
        };
        invalidate_narrowing(ctx, &lv, Some(&rhs));
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Bit(bit),
                target: lv,
                value: Box::new(rhs),
            }),
        );
    }

    if let Some(logical) = classify_logical(op) {
        return logical_compound(ctx, lv, logical, target, value, span);
    }

    // An operator the three `classify_*` tables don't recognise is a parser↔sema
    // drift: `compound_to_binary_op` only ever produces operators those tables
    // cover. Diagnose the desync rather than returning a mute `HirExpr::Error`
    // that would swallow the fault and surface as an unexplained cascade.
    ctx.err(SemanticError::invalid_compound_operator(span));
    ctx.make_error(span, HirType::Unit)
}

/// The slot type a compound's right-hand side is lowered against, or `None`
/// when it is not a value the slot holds.
///
/// A **shift** count answers `None` for the reason
/// [`gate_scalar_bit_compound`] exempts it from the assignability gate: it is
/// shifted by, not stored. A **logical** compound answers `None` because
/// [`logical_compound`] re-lowers its right-hand side itself.
fn compound_slot_type(ctx: &LowerCtx, lv: &HirLValue, op: &AstBinaryOp) -> Option<HirType> {
    if matches!(lv, HirLValue::Error) {
        return None;
    }
    match (classify_arith(op), classify_bit(op)) {
        (_, Some(bit)) if bit.is_shift() => None,
        (None, None) => None,
        _ => Some(lvalue_type(ctx, lv)),
    }
}

/// `a &&= b` / `a ||= b` / `a ??= b` — short-circuit compounds.
///
/// Unlike the arith / bit families these cannot ride
/// `HirCompoundExpr`: a read-modify-write always evaluates the RHS,
/// but the whole point of the logical forms is that `b` runs only
/// when the assignment actually happens. The lowering reuses the
/// canonical short-circuit binaries instead — `a = a && b` shape —
/// with the target read converted independently of the write lvalue.
///
/// Reading the target twice (once as the binary's LHS, once as the
/// assignment address) is sound only when the target has no
/// side-effecting subexpression, so the form is gated to plain
/// variables and field chains; an `Index` / `Deref` target (whose
/// receiver or index could call) is rejected with a typed hint.
fn logical_compound(
    ctx: &mut LowerCtx,
    lv: HirLValue,
    op: LogicalCompound,
    target: &AstExpression,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    // `lv` is guaranteed non-`Error` here: `compound` short-circuits on
    // `HirLValue::Error` before routing into this path, so no second
    // diagnostic can stack on an already-diagnosed target.
    let ty = lvalue_type(ctx, &lv);
    if !lvalue_is_pure(&lv) {
        ctx.err(SemanticError::logical_compound_target_impure(span));
        return ctx.make_error(span, HirType::Unit);
    }

    // Pure target ⇒ re-converting the AST read is observationally a single
    // evaluation. The canonical binary checkers own the typing rules (bool
    // operands for `&&` / `||`, nullable peel for `??`) and produce the
    // short-circuiting HIR shape codegen already lowers.
    let read = convert_expression(ctx, target);
    let rhs = convert_expression(ctx, value);
    let mut combined = match op {
        LogicalCompound::And => logic_binary::check(ctx, LogicOp::And, read, rhs, span),
        LogicalCompound::Or => logic_binary::check(ctx, LogicOp::Or, read, rhs, span),
        LogicalCompound::Coalesce => check_null_coalesce(ctx, read, rhs, span),
    };
    // The invalidations read the value as the author wrote it; the wrap below
    // only makes it *look* nullable.
    invalidate_null_narrowing(ctx, &lv, &combined);
    invalidate_type_narrowing(ctx, &lv);
    // `??` strips nullability, so for a tagged `{ i1, T }` slot its value is
    // re-wrapped, as a plain assignment's is.
    if matches!(op, LogicalCompound::Coalesce) {
        into_slot::wrap_for_nullable_slot(ctx, &mut combined, &ty);
    }

    check_assignable(ctx, &combined.ty, &ty, span);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Assign(HirAssignExpr {
            target: lv,
            value: Box::new(combined),
        }),
    )
}

/// Whether `place /= rhs` (or `%=`) is a float division the stand-alone
/// operator can carry instead.
///
/// The compound node holds no division plan, so a divisor proof has nowhere to
/// land on it. A place that re-reading is free (see [`lvalue_is_pure`]) loses
/// nothing by being spelled `place = place / rhs`: a binding is its own slot and
/// a field a constant offset, so both forms emit the same load, divide and
/// store. The operands must already share the slot's type — the compound
/// coerces both to it, the binary to their join — and a literal-zero divisor
/// stays on the compound path, which does not report it.
fn is_float_division_of_free_place(
    place: &HirLValue,
    place_ty: &HirType,
    op: ArithOp,
    rhs: &HirExpr,
) -> bool {
    matches!(op, ArithOp::Div | ArithOp::Mod)
        && place_ty.is_float()
        && rhs.ty == *place_ty
        && !arith::is_literal_zero(rhs)
        && lvalue_is_pure(place)
}

/// `place = place OP rhs`, the stand-alone division the divisor analyses stamp.
///
/// The read half is re-converted from the source target, as
/// [`logical_compound`] does, so the binary checker owns the typing.
fn float_division_assign(
    ctx: &mut LowerCtx,
    place: HirLValue,
    op: ArithOp,
    target: &AstExpression,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    let ty = lvalue_type(ctx, &place);
    let read = convert_expression(ctx, target);
    let quotient = arith::check(ctx, op, read, rhs, span);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Assign(HirAssignExpr {
            target: place,
            value: Box::new(quotient),
        }),
    )
}

/// `true` when re-evaluating the lvalue's read form cannot observe a
/// side effect: a plain binding, or a field chain whose every link is
/// a binding / `self` / another field. An `Index` / `Deref` link (or
/// any other expression kind in the chain) may run user code, so the
/// `a = a OP b` desugar would execute it twice.
fn lvalue_is_pure(lv: &HirLValue) -> bool {
    match lv {
        HirLValue::Local(_) | HirLValue::Param(_) => true,
        HirLValue::Field { receiver, .. } => receiver.as_place().is_some_and(expr_is_pure_chain),
        HirLValue::Index { .. } | HirLValue::Deref(_) | HirLValue::Error => false,
    }
}

fn expr_is_pure_chain(place: PlaceRef) -> bool {
    match place {
        PlaceRef::Local(_) | PlaceRef::Param(_) | PlaceRef::SelfExpr => true,
        PlaceRef::Field(f) => f.receiver.as_place().is_some_and(expr_is_pure_chain),
        _ => false,
    }
}
