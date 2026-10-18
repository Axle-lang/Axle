//! Expression-level proofs the float-divisor walk reads: "this expression is
//! never zero", and "this expression is a constant of known sign".
//!
//! Every rule here is sound for the guard it discharges — `fcmp oeq x, 0.0` —
//! which a `NaN` passes, so a proof need only exclude `+0.0` and `-0.0`. A rule
//! that cannot be argued from IEEE semantics alone is absent: a product of
//! non-zero floats can underflow to zero and a narrowing conversion can
//! flush a tiny value, so neither is claimed.

use std::cmp::Ordering;
use std::collections::HashMap;

use axle_hir::{ArithOp, CastKind, HirExpr, HirExprKind, HirNodeId, HirType, UnaryOp};

use axle_sema_kernel::interval::Interval;

use super::known::{ConstSign, KnownValues, Slot};

/// The value a float literal holds once stored in `ty`: an `f32` slot rounds a
/// literal that an `f64` would keep non-zero down to zero.
fn stored_value(value: f64, ty: &HirType) -> f64 {
    if *ty == HirType::F32 {
        f64::from(value as f32)
    } else {
        value
    }
}

/// `Some(sign)` of a non-`NaN` float, `None` for `NaN`.
fn float_sign(value: f64) -> Option<ConstSign> {
    value.partial_cmp(&0.0).map(|order| match order {
        Ordering::Less => ConstSign::Negative,
        Ordering::Equal => ConstSign::Zero,
        Ordering::Greater => ConstSign::Positive,
    })
}

/// The sign of a literal as its type stores it; `None` for any other
/// expression and for a `NaN` literal, which lies on neither side of zero.
fn literal_sign(expr: &HirExpr) -> Option<ConstSign> {
    match &expr.kind {
        HirExprKind::FloatLiteral(value) => float_sign(stored_value(*value, &expr.ty)),
        HirExprKind::IntLiteral(value) => float_sign(*value as f64),
        _ => None,
    }
}

/// Whether a cast of a non-zero operand is itself non-zero.
///
/// Exhaustive, so a new conversion has to say which way it goes. An integer
/// converted to a float is at least `1.0` in magnitude, and a widening keeps the
/// value; a truncation drops the bits that made it non-zero, a float narrowing
/// can underflow, and a float-to-integer cast rounds `0.5` to `0`.
fn keeps_nonzero(kind: CastKind) -> bool {
    match kind {
        CastKind::IntWidening
        | CastKind::IntToFloat
        | CastKind::FloatWidening
        | CastKind::CheckedIntNarrowing => true,
        CastKind::IntTruncation
        | CastKind::FloatToInt
        | CastKind::FloatTruncation
        | CastKind::Reinterpret
        | CastKind::Upcast
        | CastKind::Downcast
        | CastKind::EnumToInt
        | CastKind::NullableWrap
        | CastKind::PtrToFn
        | CastKind::NullableUnwrap
        | CastKind::SharedArrayPayload
        | CastKind::SharedPayload => false,
    }
}

/// Whether `expr` provably evaluates to something other than zero (`±0.0` for a
/// float).
pub(super) fn nonzero(
    expr: &HirExpr,
    known: &KnownValues,
    ranges: &HashMap<HirNodeId, Interval>,
) -> bool {
    if let Some(slot) = Slot::of_expr(expr) {
        return known.is_nonzero(slot);
    }
    if let Some(sign) = literal_sign(expr) {
        return sign != ConstSign::Zero;
    }
    if let HirExprKind::Cast(cast) = &expr.kind {
        return keeps_nonzero(cast.kind)
            && (nonzero(&cast.expr, known, ranges)
                || ranges
                    .get(&cast.expr.id)
                    .is_some_and(|interval| interval.is_positive()));
    }
    if let HirExprKind::Unary(unary) = &expr.kind {
        return unary.op == UnaryOp::Neg && nonzero(&unary.operand, known, ranges);
    }
    if let HirExprKind::ArithBinary(_) = &expr.kind {
        return expr.ty.is_float() && strictly_positive(expr, known);
    }
    false
}

/// Whether `expr` is a compile-time constant (or a binding holding one) and
/// which side of zero it lies on.
///
/// A negative integer constant gives no sign: an unsigned operand compared
/// against it wraps, so the mathematical order the comparison proof relies on
/// would not be the machine's.
pub(super) fn const_sign(expr: &HirExpr, known: &KnownValues) -> Option<ConstSign> {
    if let Some(slot) = Slot::of_expr(expr) {
        return known.sign_of(slot);
    }
    if let Some(sign) = literal_sign(expr) {
        let negative_integer =
            sign == ConstSign::Negative && matches!(expr.kind, HirExprKind::IntLiteral(_));
        return (!negative_integer).then_some(sign);
    }
    if let HirExprKind::Unary(unary) = &expr.kind {
        if unary.op == UnaryOp::Neg {
            if let HirExprKind::FloatLiteral(value) = &unary.operand.kind {
                return float_sign(-stored_value(*value, &unary.operand.ty));
            }
        }
    }
    None
}

/// Whether `expr` is greater than zero or `NaN` — never zero, never negative.
///
/// A sum of a positive term and a non-negative one is at least the positive
/// term under round-to-nearest, so it cannot reach zero. Only a float `+`
/// qualifies: an integer sum wraps.
fn strictly_positive(expr: &HirExpr, known: &KnownValues) -> bool {
    if let Some(slot) = Slot::of_expr(expr) {
        return known.sign_of(slot) == Some(ConstSign::Positive);
    }
    if let Some(sign) = literal_sign(expr) {
        return sign == ConstSign::Positive;
    }
    if let HirExprKind::ArithBinary(arith) = &expr.kind {
        if arith.op == ArithOp::Add && expr.ty.is_float() {
            return (strictly_positive(&arith.lhs, known) && non_negative(&arith.rhs, known))
                || (non_negative(&arith.lhs, known) && strictly_positive(&arith.rhs, known));
        }
    }
    false
}

/// Whether `expr` is at least zero or `NaN` — never an ordered-negative value.
///
/// A square (`x * x`, the same binding read twice) is non-negative; a product
/// of two different values is not claimed, and neither is an integer product,
/// which wraps.
fn non_negative(expr: &HirExpr, known: &KnownValues) -> bool {
    if strictly_positive(expr, known) {
        return true;
    }
    if let Some(slot) = Slot::of_expr(expr) {
        return known.sign_of(slot) == Some(ConstSign::Zero);
    }
    if let Some(sign) = literal_sign(expr) {
        return sign != ConstSign::Negative;
    }
    if let HirExprKind::ArithBinary(arith) = &expr.kind {
        if expr.ty.is_float() && arith.op == ArithOp::Add {
            return non_negative(&arith.lhs, known) && non_negative(&arith.rhs, known);
        }
        if expr.ty.is_float() && arith.op == ArithOp::Mul {
            return matches!(
                (Slot::of_expr(&arith.lhs), Slot::of_expr(&arith.rhs)),
                (Some(l), Some(r)) if l == r
            );
        }
    }
    false
}
