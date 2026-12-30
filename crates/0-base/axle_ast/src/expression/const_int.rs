//! The integer an expression over literals computes, read off the AST.
//!
//! An enum discriminant is needed before any expression is lowered, by sema for
//! the enums of the program and by the stdlib build for the enums it exports.
//! Both read this fold, so a tag is the same number in the module that declares
//! the enum and in one that imports it.
//!
//! The carrier is `i128`, wider than any type a discriminant is stored in, and
//! whoever stores the result holds it to its own width.

use super::{BinaryOp, Expression, ExpressionKind, UnaryOp};

impl Expression {
    /// The constant this expression is, or `None` when it reads anything but an
    /// integer literal or computes a value the carrier does not hold.
    pub fn const_int(&self) -> Option<i128> {
        match &self.kind {
            ExpressionKind::IntLiteral(value) => Some(*value),
            ExpressionKind::Unary { op, operand } => op.fold_int(operand.const_int()?),
            ExpressionKind::Binary { left, op, right } => {
                op.fold_int(left.const_int()?, right.const_int()?)
            }
            _ => None,
        }
    }
}

impl UnaryOp {
    fn fold_int(&self, value: i128) -> Option<i128> {
        match self {
            UnaryOp::Negate => value.checked_neg(),
            UnaryOp::BitNot => Some(!value),
            UnaryOp::LogicalNot => None,
        }
    }
}

impl BinaryOp {
    /// `left <op> right` over two known integers, `None` for a result the carrier
    /// does not hold and for an operator that yields no integer. `>>>` is among
    /// those: what it shifts in depends on a width no type has given yet.
    ///
    /// Enumerated with no `_`, so a new operator says here whether it folds.
    fn fold_int(&self, left: i128, right: i128) -> Option<i128> {
        match self {
            BinaryOp::Add => left.checked_add(right),
            BinaryOp::Sub => left.checked_sub(right),
            BinaryOp::Mul => left.checked_mul(right),
            BinaryOp::Div => left.checked_div(right),
            BinaryOp::Mod => left.checked_rem(right),
            BinaryOp::BitAnd => Some(left & right),
            BinaryOp::BitOr => Some(left | right),
            BinaryOp::BitXor => Some(left ^ right),
            BinaryOp::ShiftLeft => shifted_left(left, u32::try_from(right).ok()?),
            BinaryOp::ShiftRight => left.checked_shr(u32::try_from(right).ok()?),
            BinaryOp::UShiftRight
            | BinaryOp::Eq
            | BinaryOp::NotEq
            | BinaryOp::StrictEq
            | BinaryOp::StrictNotEq
            | BinaryOp::Less
            | BinaryOp::LessEq
            | BinaryOp::Greater
            | BinaryOp::GreaterEq
            | BinaryOp::And
            | BinaryOp::Or
            | BinaryOp::Range
            | BinaryOp::RangeInclusive
            | BinaryOp::NullCoalesce => None,
        }
    }
}

/// `value << count`, or `None` when a bit is shifted out. `checked_shl` alone
/// refuses the count and not the loss: it answers 0 for `2 << 127`.
fn shifted_left(value: i128, count: u32) -> Option<i128> {
    let shifted = value.checked_shl(count)?;
    (shifted >> count == value).then_some(shifted)
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;
    use axle_diagnostics::Span;

    use super::*;

    fn node(kind: ExpressionKind) -> Expression {
        Expression::new(kind, Span::new(0, 1), NodeId::new(0))
    }

    fn int(value: i128) -> Expression {
        node(ExpressionKind::IntLiteral(value))
    }

    fn folded(left: i128, op: BinaryOp, right: i128) -> Option<i128> {
        node(ExpressionKind::Binary {
            left: Box::new(int(left)),
            op,
            right: Box::new(int(right)),
        })
        .const_int()
    }

    #[test]
    fn test_const_int_folds_the_integer_operators() {
        assert_eq!(folded(6, BinaryOp::Add, 4), Some(10));
        assert_eq!(folded(6, BinaryOp::Mod, 4), Some(2));
        assert_eq!(folded(6, BinaryOp::BitXor, 4), Some(2));
        assert_eq!(folded(1, BinaryOp::ShiftLeft, 4), Some(16));
        assert_eq!(folded(-16, BinaryOp::ShiftRight, 2), Some(-4));
    }

    #[test]
    fn test_const_int_of_a_left_shift_refuses_a_lost_bit() {
        assert_eq!(folded(1, BinaryOp::ShiftLeft, 126), Some(1 << 126));
        assert_eq!(folded(-1, BinaryOp::ShiftLeft, 127), Some(i128::MIN));
        assert_eq!(folded(0, BinaryOp::ShiftLeft, 127), Some(0));
        for (value, count) in [(1, 127), (2, 127), (3, 126), (1, 128), (1, -1)] {
            assert_eq!(
                folded(value, BinaryOp::ShiftLeft, count),
                None,
                "{value} << {count}"
            );
        }
    }

    #[test]
    fn test_const_int_refuses_what_the_carrier_cannot_hold() {
        assert_eq!(folded(i128::MAX, BinaryOp::Add, 1), None);
        assert_eq!(folded(1, BinaryOp::Div, 0), None);
        assert_eq!(folded(1, BinaryOp::Mod, 0), None);
        assert_eq!(folded(i128::MIN, BinaryOp::Div, -1), None);
    }

    #[test]
    fn test_const_int_refuses_a_name_and_a_comparison() {
        assert_eq!(
            node(ExpressionKind::Identifier("n".into())).const_int(),
            None
        );
        assert_eq!(folded(1, BinaryOp::Less, 2), None);
    }
}
