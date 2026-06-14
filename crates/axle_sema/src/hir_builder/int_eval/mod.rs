//! Compile-time integer evaluation for pure literal expressions.
//!
//! Used by `var_decl` to detect overflow at assignment sites:
//! `let x : i8 = 100 + 100;` is silently truncating today even
//! though sema can prove the right-hand value (200) doesn't fit
//! `i8`'s `[-128, 127]` range. This module supplies the two pieces
//! that gap needs:
//!
//! - [`try_eval`] folds a pure literal expression tree into a
//!   single `i64` value, short-circuiting on division by zero,
//!   overflow during the fold itself, or any non-constant subtree.
//! - [`limits::signed_range_of`] reports the inclusive bounds of
//!   each signed integer HIR type so the caller can validate.
//!
//! The two are kept separate (one walks expressions, the other is
//! a pure type→range table) so each can be tested in isolation and
//! reused independently when a future pass needs either piece.

pub mod limits;

use axle_hir::{ArithOp, BitOp, HirExpr, HirExprKind, UnaryOp};

/// Try to evaluate `expr` as a pure literal integer expression.
///
/// Returns `None` for anything that depends on a binding, calls a
/// function, or would overflow / divide-by-zero during the fold —
/// the caller should treat `None` as "we can't say" rather than
/// "the program is fine".
pub(crate) fn try_eval(expr: &HirExpr) -> Option<i64> {
    match &expr.kind {
        HirExprKind::IntLiteral(v) => Some(*v),
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
            try_eval(&u.operand).and_then(i64::checked_neg)
        }
        HirExprKind::ArithBinary(ab) => {
            let lhs = try_eval(&ab.lhs)?;
            let rhs = try_eval(&ab.rhs)?;
            apply_arith(ab.op, lhs, rhs)
        }
        HirExprKind::BitBinary(bb) => {
            let lhs = try_eval(&bb.lhs)?;
            let rhs = try_eval(&bb.rhs)?;
            apply_bit(bb.op, lhs, rhs)
        }
        _ => None,
    }
}

/// Combine two evaluated integers through an arithmetic op. Each
/// arm uses checked arithmetic; a wrap propagates `None` so the
/// caller doesn't see a silently-wrapped result. Division and
/// modulo with `rhs == 0` also return `None` — sema's E0019 path
/// already diagnoses literal-zero divisors elsewhere.
fn apply_arith(op: ArithOp, lhs: i64, rhs: i64) -> Option<i64> {
    match op {
        ArithOp::Add => lhs.checked_add(rhs),
        ArithOp::Sub => lhs.checked_sub(rhs),
        ArithOp::Mul => lhs.checked_mul(rhs),
        ArithOp::Div if rhs != 0 => lhs.checked_div(rhs),
        ArithOp::Mod if rhs != 0 => lhs.checked_rem(rhs),
        _ => None,
    }
}

/// Combine two evaluated integers through a bitwise / shift op. A shift
/// amount outside `0..64` returns `None` (the shift would be undefined /
/// platform-dependent), keeping the same checked discipline as
/// [`apply_arith`].
fn apply_bit(op: BitOp, lhs: i64, rhs: i64) -> Option<i64> {
    match op {
        BitOp::And => Some(lhs & rhs),
        BitOp::Or => Some(lhs | rhs),
        BitOp::Xor => Some(lhs ^ rhs),
        BitOp::Shl => u32::try_from(rhs).ok().and_then(|s| lhs.checked_shl(s)),
        BitOp::Shr => u32::try_from(rhs).ok().and_then(|s| lhs.checked_shr(s)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirNodeId, HirType, HirUnaryExpr};

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
            }),
        )
    }

    #[test]
    fn literal_evaluates_to_itself() {
        assert_eq!(try_eval(&lit(7)), Some(7));
    }

    #[test]
    fn add_of_literals_folds() {
        assert_eq!(
            try_eval(&arith(ArithOp::Add, lit(100), lit(100))),
            Some(200)
        );
    }

    #[test]
    fn unary_neg_folds() {
        let neg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(lit(5)),
            }),
        );
        assert_eq!(try_eval(&neg), Some(-5));
    }

    #[test]
    fn overflow_during_fold_returns_none() {
        // i64::MAX + 1 overflows checked_add → None.
        assert_eq!(try_eval(&arith(ArithOp::Add, lit(i64::MAX), lit(1))), None,);
    }

    #[test]
    fn division_by_zero_returns_none() {
        assert_eq!(try_eval(&arith(ArithOp::Div, lit(7), lit(0))), None);
    }
}
