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
//!   each signed integer HIR type, and [`limits::fits`] — the helper
//!   the overflow sites actually call (`var_decl`, `const_fold`,
//!   `enum_`) — wraps it to answer "does this value fit this type?".
//!
//! The pieces are kept separate (one walks expressions, the others are
//! a pure type→range table and its value-in-range wrapper) so each can
//! be tested in isolation and reused independently when a future pass
//! needs any of them.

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
        // Every variant not listed is non-const-evaluable by
        // construction (it reads a binding, calls a function, builds an
        // aggregate, …) and must fold to `None`. A new const-foldable
        // variant (e.g. a future `ConstRef` to a known global) is added
        // by giving it an explicit arm here, not by widening this one.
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
        // `rhs == 0` → None (sema's E0019 path diagnoses literal-zero
        // divisors at the right span); `checked_*` also guards the
        // `i64::MIN / -1` poison pair. Exhaustive (no `_`) so a new
        // `ArithOp` breaks compilation rather than silently folding to
        // `None`.
        ArithOp::Div => (rhs != 0).then(|| lhs.checked_div(rhs)).flatten(),
        ArithOp::Mod => (rhs != 0).then(|| lhs.checked_rem(rhs)).flatten(),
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
        // `>>>` is logical: reinterpret the bits as unsigned so the
        // vacated high bits fill with zero, then reinterpret back. The
        // `< 64` guard keeps the same out-of-range discipline as the
        // arithmetic shifts (a count ≥ width is poison in LLVM).
        BitOp::Ushr => u32::try_from(rhs)
            .ok()
            .filter(|&s| s < 64)
            .map(|s| ((lhs as u64) >> s) as i64),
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

    #[test]
    fn test_try_eval_non_const_subtree_returns_none() {
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(axle_hir::LocalId::new(0)),
        );
        assert_eq!(try_eval(&local), None);
    }

    #[test]
    fn test_try_eval_neg_of_i64_min_overflows_to_none() {
        let neg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(lit(i64::MIN)),
            }),
        );
        assert_eq!(try_eval(&neg), None);
    }

    #[test]
    fn test_apply_bit_shift_amount_out_of_range_returns_none() {
        assert_eq!(apply_bit(BitOp::Shl, 1, 64), None);
        assert_eq!(apply_bit(BitOp::Shl, 1, -1), None);
        assert_eq!(apply_bit(BitOp::Shr, 1, 64), None);
        assert_eq!(apply_bit(BitOp::Shr, 256, 1), Some(128));
        // `>>>` is logical: the i64 sign bit shifts to a positive
        // result, where arithmetic `>>` would sign-extend.
        assert_eq!(apply_bit(BitOp::Ushr, i64::MIN, 4), Some(1i64 << 59));
        assert_eq!(apply_bit(BitOp::Shr, i64::MIN, 4), Some(i64::MIN >> 4));
        assert_ne!(
            apply_bit(BitOp::Ushr, i64::MIN, 4),
            apply_bit(BitOp::Shr, i64::MIN, 4)
        );
        assert_eq!(apply_bit(BitOp::Ushr, 1, 64), None);
    }

    #[test]
    fn test_apply_bit_logical_ops_fold() {
        assert_eq!(apply_bit(BitOp::And, 0b1100, 0b1010), Some(0b1000));
        assert_eq!(apply_bit(BitOp::Or, 0b1100, 0b1010), Some(0b1110));
        assert_eq!(apply_bit(BitOp::Xor, 0b1100, 0b1010), Some(0b0110));
        assert_eq!(apply_bit(BitOp::Shl, 1, 4), Some(16));
    }

    #[test]
    fn test_apply_arith_mod_by_zero_returns_none() {
        assert_eq!(apply_arith(ArithOp::Mod, 7, 0), None);
        assert_eq!(apply_arith(ArithOp::Mod, 7, 3), Some(1));
    }
}
