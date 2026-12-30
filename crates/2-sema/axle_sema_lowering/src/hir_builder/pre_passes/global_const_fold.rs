//! Operators over folded constants.
//!
//! Pipeline role: the arithmetic half of the global-initialiser evaluator
//! (`global_const_eval`). Entry: operand constants already folded to a type and
//! a value. Exit: the folded result, or a diagnostic and
//! [`FoldedConst::poison`], which every operator here answers with itself and
//! no further report, so one mistake is one diagnostic.
//!
//! Operands meet at the type two locals of theirs would (`global_const_operands`),
//! so a fold is never wider than the program it replaces; only the finished
//! value is carried into a slot. Integers are folded in `i128`.
//!
//! `+ - * <<` and negation are **errors** when the result leaves its type, where
//! the run-time operation would wrap: `1 << 31` over an `i32` is refused, as it is
//! for the tag of an enum. A shift count outside `0..width` is refused too. A float
//! of type `f32` is rounded to single precision after every operation.

use axle_common::IntKind;
use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::BinaryOp;
use axle_hir::program::HirConstValue;

use super::folded_const::FoldedConst;
use super::global_const_operands::{MetOperands, OperandPair, OperatorSite};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// Fold `lhs op rhs`.
pub(super) fn binary(
    ctx: &mut LowerCtx,
    site: OperatorSite,
    lhs: FoldedConst,
    rhs: FoldedConst,
) -> FoldedConst {
    if lhs.is_poison() || rhs.is_poison() {
        return FoldedConst::poison();
    }
    if site.op.is_shift() {
        return shift(ctx, site, lhs, rhs);
    }
    let met = match MetOperands::of(lhs, rhs) {
        Ok(met) => met,
        Err(mismatch) => {
            mismatch.report(ctx, site);
            return FoldedConst::poison();
        }
    };
    match (met.lhs, met.rhs) {
        (HirConstValue::Int(lhs), HirConstValue::Int(rhs)) => {
            int(ctx, site, met.ty, OperandPair { lhs, rhs })
        }
        (HirConstValue::Float(lhs), HirConstValue::Float(rhs)) => {
            float(ctx, site, met.ty, OperandPair { lhs, rhs })
        }
        (HirConstValue::Bool(lhs), HirConstValue::Bool(rhs)) => {
            boolean(ctx, site, OperandPair { lhs, rhs })
        }
        _ => refuse(ctx, site),
    }
}

/// Fold `-value`.
pub(super) fn negate(
    ctx: &mut LowerCtx,
    name: &str,
    operand: FoldedConst,
    span: Span,
) -> FoldedConst {
    if operand.is_poison() {
        return FoldedConst::poison();
    }
    match operand.value {
        HirConstValue::Int(value) => {
            FoldedConst::int_in_range(ctx, operand.ty, value.saturating_neg(), span)
        }
        HirConstValue::Float(value) => FoldedConst::float(operand.ty, -value),
        HirConstValue::Bool(_) | HirConstValue::Char(_) | HirConstValue::Str(_) => {
            refuse_unary(ctx, name, span)
        }
    }
}

/// Fold `!value`.
pub(super) fn logical_not(
    ctx: &mut LowerCtx,
    name: &str,
    operand: FoldedConst,
    span: Span,
) -> FoldedConst {
    if operand.is_poison() {
        return FoldedConst::poison();
    }
    match operand.value {
        HirConstValue::Bool(value) => FoldedConst::boolean(!value),
        HirConstValue::Int(_)
        | HirConstValue::Float(_)
        | HirConstValue::Char(_)
        | HirConstValue::Str(_) => refuse_unary(ctx, name, span),
    }
}

/// Fold `~value`: the complement within the type's width.
pub(super) fn bit_not(
    ctx: &mut LowerCtx,
    name: &str,
    operand: FoldedConst,
    span: Span,
) -> FoldedConst {
    if operand.is_poison() {
        return FoldedConst::poison();
    }
    let (Some(kind), HirConstValue::Int(value)) = (operand.ty.int_kind(), &operand.value) else {
        return refuse_unary(ctx, name, span);
    };
    FoldedConst::int_in_range(ctx, operand.ty, kind.wrap(!value), span)
}

/// Fold an integer operator. The operands sit inside a 64-bit window, so a sum
/// or a difference fits an `i128` and only a product of two 64-bit values can
/// leave it; the saturated figure is outside every type's window and is what
/// gets reported.
fn int(
    ctx: &mut LowerCtx,
    site: OperatorSite,
    ty: HirType,
    operands: OperandPair<i128>,
) -> FoldedConst {
    let OperandPair { lhs, rhs } = operands;
    let is_division = matches!(site.op, BinaryOp::Div | BinaryOp::Mod);
    if is_division && !division_is_defined(ctx, site, &ty, &operands) {
        return FoldedConst::poison();
    }
    let folded = match site.op {
        BinaryOp::Add => lhs.saturating_add(rhs),
        BinaryOp::Sub => lhs.saturating_sub(rhs),
        BinaryOp::Mul => lhs.saturating_mul(rhs),
        BinaryOp::Div => lhs / rhs,
        BinaryOp::Mod => lhs % rhs,
        BinaryOp::BitAnd => lhs & rhs,
        BinaryOp::BitOr => lhs | rhs,
        BinaryOp::BitXor => lhs ^ rhs,
        BinaryOp::Eq => return FoldedConst::boolean(lhs == rhs),
        BinaryOp::NotEq => return FoldedConst::boolean(lhs != rhs),
        BinaryOp::Less => return FoldedConst::boolean(lhs < rhs),
        BinaryOp::LessEq => return FoldedConst::boolean(lhs <= rhs),
        BinaryOp::Greater => return FoldedConst::boolean(lhs > rhs),
        BinaryOp::GreaterEq => return FoldedConst::boolean(lhs >= rhs),
        BinaryOp::StrictEq
        | BinaryOp::StrictNotEq
        | BinaryOp::And
        | BinaryOp::Or
        | BinaryOp::ShiftLeft
        | BinaryOp::ShiftRight
        | BinaryOp::UShiftRight
        | BinaryOp::Range
        | BinaryOp::RangeInclusive
        | BinaryOp::NullCoalesce => return refuse(ctx, site),
    };
    FoldedConst::int_in_range(ctx, ty, folded, site.span)
}

/// Whether `lhs / rhs` (or `%`) has a value: a zero divisor does not, and
/// neither does `MIN / -1` — the quotient does not fit, and the hardware
/// instruction answers poison for the pair, remainder included. Reports the
/// reason when it does not.
fn division_is_defined(
    ctx: &mut LowerCtx,
    site: OperatorSite,
    ty: &HirType,
    operands: &OperandPair<i128>,
) -> bool {
    if operands.rhs == 0 {
        ctx.err(SemanticError::division_by_zero(site.span));
        return false;
    }
    let overflows = ty
        .int_kind()
        .is_some_and(|kind| kind.is_signed() && operands.rhs == -1 && operands.lhs == kind.min());
    if overflows {
        ctx.err(SemanticError::division_overflow(site.span));
        return false;
    }
    true
}

/// Fold a shift of the integer `lhs` by the integer `rhs`.
///
/// The count must lie in `0..width`, as it must for a literal count at run
/// time (`shift_count_too_wide`, whose message states the valid range, a
/// negative count included). `<<` answers the exact product, which the type then
/// holds or refuses; `>>` replicates the sign, and `>>>` shifts the unsigned image
/// of the value and reads the result back in the type.
fn shift(
    ctx: &mut LowerCtx,
    site: OperatorSite,
    lhs: FoldedConst,
    rhs: FoldedConst,
) -> FoldedConst {
    let (HirConstValue::Int(value), HirConstValue::Int(count)) = (&lhs.value, &rhs.value) else {
        return refuse(ctx, site);
    };
    let Some(kind) = lhs.ty.int_kind() else {
        return refuse(ctx, site);
    };
    let width = kind.bits();
    if *count < 0 || *count >= i128::from(width) {
        let type_name = ctx.pretty_type(&lhs.ty);
        ctx.err(SemanticError::shift_count_too_wide(
            *count, width, &type_name, site.span,
        ));
        return FoldedConst::poison();
    }
    let shifted = match site.op {
        BinaryOp::ShiftLeft => value << count,
        BinaryOp::ShiftRight => value >> count,
        BinaryOp::UShiftRight => {
            let unsigned = IntKind::of(kind.width(), false);
            kind.wrap(unsigned.wrap(*value) >> count)
        }
        _ => return refuse(ctx, site),
    };
    FoldedConst::int_in_range(ctx, lhs.ty, shifted, site.span)
}

/// Fold a float operator.
fn float(
    ctx: &mut LowerCtx,
    site: OperatorSite,
    ty: HirType,
    operands: OperandPair<f64>,
) -> FoldedConst {
    let OperandPair { lhs, rhs } = operands;
    let value = match site.op {
        BinaryOp::Add => lhs + rhs,
        BinaryOp::Sub => lhs - rhs,
        BinaryOp::Mul => lhs * rhs,
        BinaryOp::Div => lhs / rhs,
        BinaryOp::Mod => lhs % rhs,
        BinaryOp::Eq => return FoldedConst::boolean(lhs == rhs),
        BinaryOp::NotEq => return FoldedConst::boolean(lhs != rhs),
        BinaryOp::Less => return FoldedConst::boolean(lhs < rhs),
        BinaryOp::LessEq => return FoldedConst::boolean(lhs <= rhs),
        BinaryOp::Greater => return FoldedConst::boolean(lhs > rhs),
        BinaryOp::GreaterEq => return FoldedConst::boolean(lhs >= rhs),
        BinaryOp::StrictEq
        | BinaryOp::StrictNotEq
        | BinaryOp::And
        | BinaryOp::Or
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor
        | BinaryOp::ShiftLeft
        | BinaryOp::ShiftRight
        | BinaryOp::UShiftRight
        | BinaryOp::Range
        | BinaryOp::RangeInclusive
        | BinaryOp::NullCoalesce => return refuse(ctx, site),
    };
    FoldedConst::float(ty, value)
}

/// Fold a `bool` operator.
fn boolean(ctx: &mut LowerCtx, site: OperatorSite, operands: OperandPair<bool>) -> FoldedConst {
    let OperandPair { lhs, rhs } = operands;
    let value = match site.op {
        BinaryOp::And => lhs && rhs,
        BinaryOp::Or => lhs || rhs,
        BinaryOp::Eq => lhs == rhs,
        BinaryOp::NotEq => lhs != rhs,
        BinaryOp::Add
        | BinaryOp::Sub
        | BinaryOp::Mul
        | BinaryOp::Div
        | BinaryOp::Mod
        | BinaryOp::StrictEq
        | BinaryOp::StrictNotEq
        | BinaryOp::Less
        | BinaryOp::LessEq
        | BinaryOp::Greater
        | BinaryOp::GreaterEq
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor
        | BinaryOp::ShiftLeft
        | BinaryOp::ShiftRight
        | BinaryOp::UShiftRight
        | BinaryOp::Range
        | BinaryOp::RangeInclusive
        | BinaryOp::NullCoalesce => return refuse(ctx, site),
    };
    FoldedConst::boolean(value)
}

/// An operator the constant grammar does not fold, or an operand type it does
/// not apply to. Reported as a non-constant initialiser of the constant being
/// declared.
fn refuse(ctx: &mut LowerCtx, site: OperatorSite) -> FoldedConst {
    refuse_unary(ctx, site.name, site.span)
}

/// [`refuse`] for a unary operator, which has no [`OperatorSite`].
fn refuse_unary(ctx: &mut LowerCtx, name: &str, span: Span) -> FoldedConst {
    ctx.err(SemanticError::global_requires_const_initializer(name, span));
    FoldedConst::poison()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span() -> Span {
        Span::new(0, 1)
    }

    fn constant(ty: HirType, value: i128) -> FoldedConst {
        FoldedConst {
            ty,
            value: HirConstValue::Int(value),
        }
    }

    fn shifted(op: BinaryOp, ty: HirType, value: i128, count: i128) -> FoldedConst {
        let mut ctx = LowerCtx::new();
        let site = OperatorSite {
            name: "X",
            op: &op,
            span: span(),
        };
        shift(
            &mut ctx,
            site,
            constant(ty, value),
            constant(HirType::I32, count),
        )
    }

    /// A left shift that leaves its type is refused, at both ends of the range.
    #[test]
    fn test_shift_left_past_the_type_is_refused() {
        assert!(shifted(BinaryOp::ShiftLeft, HirType::I32, 1, 31).is_poison());
        assert!(shifted(BinaryOp::ShiftLeft, HirType::I8, 1, 7).is_poison());
        assert!(shifted(BinaryOp::ShiftLeft, HirType::I32, -3, 31).is_poison());
        assert!(shifted(BinaryOp::ShiftLeft, HirType::U64, u64::MAX.into(), 63).is_poison());
    }

    /// The bounds themselves are held: `-1 << 31` is the least `i32`, and the top bit
    /// of an unsigned type is a value of it.
    #[test]
    fn test_shift_left_onto_a_bound_is_held() {
        let least = shifted(BinaryOp::ShiftLeft, HirType::I32, -1, 31);
        assert!(matches!(least.value, HirConstValue::Int(i) if i == i128::from(i32::MIN)));
        let top = shifted(BinaryOp::ShiftLeft, HirType::U32, 1, 31);
        assert!(matches!(top.value, HirConstValue::Int(i) if i == 1 << 31));
    }

    /// `>>` replicates the sign and `>>>` fills with zero: `-1 >> 1` stays `-1`
    /// where `-1 >>> 1` is `i32::MAX`.
    #[test]
    fn test_shift_right_arithmetic_and_logical_differ_on_a_negative() {
        let arithmetic = shifted(BinaryOp::ShiftRight, HirType::I32, -1, 1);
        assert!(matches!(arithmetic.value, HirConstValue::Int(-1)));
        let logical = shifted(BinaryOp::UShiftRight, HirType::I32, -1, 1);
        assert!(matches!(logical.value, HirConstValue::Int(i) if i == i128::from(i32::MAX)));
    }

    /// A count outside `0..width` is refused, a negative one included.
    #[test]
    fn test_shift_count_outside_the_width_is_refused() {
        assert!(shifted(BinaryOp::ShiftLeft, HirType::I32, 1, 32).is_poison());
        assert!(shifted(BinaryOp::ShiftLeft, HirType::I32, 1, -1).is_poison());
    }
}
