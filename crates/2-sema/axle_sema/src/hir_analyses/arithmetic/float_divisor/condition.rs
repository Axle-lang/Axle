//! Which bindings a branch condition proves non-zero.
//!
//! Entry: a condition that performs no write, and the outcome (`true` / `false`)
//! a path through it assumes. Exit: the bindings that hold a non-zero value on
//! every execution reaching that outcome.
//!
//! # The one rule
//!
//! A comparison of a binding `d` against a constant `c` proves `d != 0` for an
//! outcome exactly when evaluating the same comparison at `d = 0` gives the
//! *opposite* outcome: were `d` zero, the path could not have been taken. The
//! rule never asks what the comparison does for a `NaN`, because zero is not
//! one — a `NaN` binding may well satisfy the outcome, and it is still not a
//! zero divisor. That is why the negative outcomes (`!(d <= 0.0)`, which a
//! `NaN` also satisfies) prove exactly what the positive ones do.

use std::cmp::Ordering;

use axle_hir::{CmpOp, HirCmpBinary, HirExpr, HirExprKind, HirType, LogicOp, UnaryOp};

use super::known::{ConstSign, KnownValues, Slot};
use super::proof;

/// Which operand of the comparison is the binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubjectSide {
    Left,
    Right,
}

/// The value a condition evaluated to on the path being assumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Truth {
    True,
    False,
}

impl Truth {
    /// The truth a path takes when `satisfied` says whether it ran on a
    /// satisfied condition.
    pub(super) fn of(satisfied: bool) -> Self {
        if satisfied {
            Truth::True
        } else {
            Truth::False
        }
    }

    fn negated(self) -> Self {
        match self {
            Truth::True => Truth::False,
            Truth::False => Truth::True,
        }
    }

    fn is_true(self) -> bool {
        self == Truth::True
    }
}

/// Push onto `out` every binding `cond` proves non-zero when it evaluates to
/// `outcome`. `known` supplies the signs of constants held in bindings.
pub(super) fn nonzero_slots_when(
    cond: &HirExpr,
    outcome: Truth,
    known: &KnownValues,
    out: &mut Vec<Slot>,
) {
    if let HirExprKind::CmpBinary(cmp) = &cond.kind {
        compare_slots(cmp, outcome, known, out);
        return;
    }
    if let HirExprKind::LogicBinary(logic) = &cond.kind {
        // Only the outcomes that force both operands to a known value: `a && b`
        // true, `a || b` false. The others say nothing about either side.
        let both_forced = matches!(
            (logic.op, outcome),
            (LogicOp::And, Truth::True) | (LogicOp::Or, Truth::False)
        );
        if both_forced {
            nonzero_slots_when(&logic.lhs, outcome, known, out);
            nonzero_slots_when(&logic.rhs, outcome, known, out);
        }
        return;
    }
    if let HirExprKind::Unary(unary) = &cond.kind {
        if unary.op == UnaryOp::LogicalNot {
            nonzero_slots_when(&unary.operand, outcome.negated(), known, out);
        }
    }
}

fn compare_slots(cmp: &HirCmpBinary, outcome: Truth, known: &KnownValues, out: &mut Vec<Slot>) {
    let Some((slot, operand, sign, side)) = binding_against_constant(cmp, known) else {
        return;
    };
    if compare_preserves_zero(&operand.ty, &cmp.unified_ty)
        && excludes_zero(cmp.op, sign, side, outcome)
    {
        out.push(slot);
    }
}

/// The comparison read as "binding against constant": the binding, its operand
/// node, the constant's sign and which side the binding sits on. `None` when
/// neither operand is a binding facing a known constant.
fn binding_against_constant<'a>(
    cmp: &'a HirCmpBinary,
    known: &KnownValues,
) -> Option<(Slot, &'a HirExpr, ConstSign, SubjectSide)> {
    if let (Some(slot), Some(sign)) = (Slot::of_expr(&cmp.lhs), proof::const_sign(&cmp.rhs, known))
    {
        return Some((slot, cmp.lhs.as_ref(), sign, SubjectSide::Left));
    }
    if let (Some(slot), Some(sign)) = (Slot::of_expr(&cmp.rhs), proof::const_sign(&cmp.lhs, known))
    {
        return Some((slot, cmp.rhs.as_ref(), sign, SubjectSide::Right));
    }
    None
}

/// Whether comparing a value of type `operand` in type `unified` keeps zero
/// zero and non-zero non-zero.
///
/// A widening does; a narrowing compare would truncate a non-zero value to
/// zero. Declining on any pair this does not recognise is the safe direction:
/// it costs a guard, never a missed trap.
fn compare_preserves_zero(operand: &HirType, unified: &HirType) -> bool {
    if operand == unified {
        return true;
    }
    if unified.is_float() {
        return operand.is_integer() || *operand == HirType::F32;
    }
    match (operand.int_kind(), unified.int_kind()) {
        (Some(from), Some(to)) => from.is_signed() == to.is_signed() && to.bits() >= from.bits(),
        _ => false,
    }
}

/// Whether the comparison `op`, with the constant of sign `sign` on the side
/// opposite the binding, gives `!outcome` when the binding is zero.
fn excludes_zero(op: CmpOp, sign: ConstSign, side: SubjectSide, outcome: Truth) -> bool {
    let constant_against_zero = match sign {
        ConstSign::Negative => Ordering::Less,
        ConstSign::Zero => Ordering::Equal,
        ConstSign::Positive => Ordering::Greater,
    };
    // The comparison reads `left op right`: with the binding on the left that is
    // `0 op constant`, with it on the right `constant op 0`.
    let order = match side {
        SubjectSide::Left => constant_against_zero.reverse(),
        SubjectSide::Right => constant_against_zero,
    };
    holds(op, order) != outcome.is_true()
}

/// Whether `op` is satisfied by operands that compare as `order`.
fn holds(op: CmpOp, order: Ordering) -> bool {
    match op {
        CmpOp::Eq => order == Ordering::Equal,
        CmpOp::NotEq => order != Ordering::Equal,
        CmpOp::Less => order == Ordering::Less,
        CmpOp::LessEq => order != Ordering::Greater,
        CmpOp::Greater => order == Ordering::Greater,
        CmpOp::GreaterEq => order != Ordering::Less,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_excludes_zero_strict_greater_than_zero_proves_true_outcome() {
        // `d > 0.0` taken: zero would have failed it.
        assert!(excludes_zero(
            CmpOp::Greater,
            ConstSign::Zero,
            SubjectSide::Left,
            Truth::True
        ));
    }

    #[test]
    fn test_excludes_zero_greater_equal_zero_proves_nothing() {
        // `d >= 0.0` taken: zero satisfies it.
        assert!(!excludes_zero(
            CmpOp::GreaterEq,
            ConstSign::Zero,
            SubjectSide::Left,
            Truth::True
        ));
    }

    #[test]
    fn test_excludes_zero_greater_equal_positive_proves_true_outcome() {
        assert!(excludes_zero(
            CmpOp::GreaterEq,
            ConstSign::Positive,
            SubjectSide::Left,
            Truth::True
        ));
    }

    #[test]
    fn test_excludes_zero_less_equal_negative_constant_proves_true_outcome() {
        assert!(excludes_zero(
            CmpOp::LessEq,
            ConstSign::Negative,
            SubjectSide::Left,
            Truth::True
        ));
    }

    #[test]
    fn test_excludes_zero_equality_with_zero_proves_the_false_outcome() {
        // `d == 0.0` failed: zero would have satisfied it.
        assert!(excludes_zero(
            CmpOp::Eq,
            ConstSign::Zero,
            SubjectSide::Left,
            Truth::False
        ));
        assert!(!excludes_zero(
            CmpOp::Eq,
            ConstSign::Zero,
            SubjectSide::Left,
            Truth::True
        ));
    }

    #[test]
    fn test_excludes_zero_failed_less_equal_zero_proves_non_zero_even_for_nan() {
        // `d <= 0.0` failed: `d` is positive or `NaN`, and neither is zero.
        assert!(excludes_zero(
            CmpOp::LessEq,
            ConstSign::Zero,
            SubjectSide::Left,
            Truth::False
        ));
    }

    #[test]
    fn test_excludes_zero_swapped_operands_read_the_opposite_order() {
        // `0.0 < d` is `d > 0.0`.
        assert!(excludes_zero(
            CmpOp::Less,
            ConstSign::Zero,
            SubjectSide::Right,
            Truth::True
        ));
        // `5.0 > d` says `d < 5.0`, which zero satisfies.
        assert!(!excludes_zero(
            CmpOp::Greater,
            ConstSign::Positive,
            SubjectSide::Right,
            Truth::True
        ));
    }

    #[test]
    fn test_compare_preserves_zero_refuses_a_narrowing_compare() {
        assert!(compare_preserves_zero(&HirType::F32, &HirType::F64));
        assert!(compare_preserves_zero(&HirType::I32, &HirType::I64));
        assert!(compare_preserves_zero(&HirType::I64, &HirType::F32));
        assert!(!compare_preserves_zero(&HirType::F64, &HirType::F32));
        assert!(!compare_preserves_zero(&HirType::I64, &HirType::I32));
        assert!(!compare_preserves_zero(&HirType::I32, &HirType::U64));
    }
}
