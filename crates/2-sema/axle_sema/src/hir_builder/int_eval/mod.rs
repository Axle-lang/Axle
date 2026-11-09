//! Compile-time integer evaluation for pure literal expressions.
//!
//! Used by `var_decl` to detect overflow at assignment sites:
//! `let x : i8 = 100 + 100;` is silently truncating even
//! though sema can prove the right-hand value (200) doesn't fit
//! `i8`'s `[-128, 127]` range. This module supplies the two pieces
//! that gap needs:
//!
//! - [`try_eval`] folds a pure literal expression tree into a
//!   single `i128` value, short-circuiting on division by zero,
//!   overflow during the fold itself, any non-constant subtree, or
//!   an intermediate result that escapes the width it is computed in
//!   (which would wrap at runtime — folding past it would miscompile).
//! - [`limits::signed_range_of`] reports the inclusive bounds of
//!   each signed integer HIR type, and [`limits::fits`] — the helper
//!   the overflow sites actually call (`var_decl`, `const_fold`,
//!   `enum_`) — wraps it to answer "does this value fit this type?".
//!
//! The pieces are kept separate (one walks expressions, the others are
//! a pure type→range table and its value-in-range wrapper) so each can
//! be tested and reused independently.

pub mod limits;

use axle_hir::{ArithOp, BitOp, HirExpr, HirExprKind, HirType, UnaryOp};

/// Try to evaluate `expr` as a pure literal integer expression.
///
/// Returns `None` for anything that depends on a binding, calls a
/// function, or would overflow / divide-by-zero during the fold —
/// the caller should treat `None` as "we can't say" rather than
/// "the program is fine".
///
/// Every *nested* operation is width-checked by [`eval_operand`]: if an
/// intermediate value escapes the width it is computed in, the fold is
/// abandoned (`None`). Axle integer overflow wraps at runtime, so
/// `(100000 * 100000) / 100000 : i32` produces `14100` on the machine,
/// not the `100000` an unchecked `i128` fold would yield — collapsing to
/// that constant would be a silent miscompile. Only the **outermost**
/// result is left unchecked here: the caller owns that decision
/// (`const_fold` gates the fold on its own `fits`, `var_decl` turns an
/// out-of-range top-level value into an E0001).
pub(crate) fn try_eval(expr: &HirExpr) -> Option<i128> {
    match &expr.kind {
        HirExprKind::IntLiteral(v) => Some(*v),
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
            eval_operand(&u.operand).and_then(i128::checked_neg)
        }
        HirExprKind::ArithBinary(ab) => {
            let lhs = eval_operand(&ab.lhs)?;
            let rhs = eval_operand(&ab.rhs)?;
            apply_arith(ab.op, lhs, rhs)
        }
        HirExprKind::BitBinary(bb) => {
            let lhs = eval_operand(&bb.lhs)?;
            let rhs = eval_operand(&bb.rhs)?;
            apply_bit(bb.op, lhs, rhs, &expr.ty)
        }
        // Every variant not listed is non-const-evaluable by construction (it
        // reads a binding, calls a function, builds an aggregate, …) and must
        // fold to `None`. A new const-foldable variant (e.g. a `ConstRef` to a
        // known global) is added by giving it an explicit arm here, not by
        // widening this one.
        _ => None,
    }
}

/// Evaluate a **nested** operand, width-checking each operation's result
/// against the type it is computed in (`unified_ty` for arithmetic, the
/// node type for a shift / bitwise / negation). Returns `None` the moment
/// an intermediate value does not fit that width: it would wrap at
/// runtime, so folding the enclosing tree to any constant would
/// contradict the running program.
///
/// Distinct from [`try_eval`] only in that the top-level entry leaves its
/// own result unchecked (the caller range-checks it against the *target*
/// type) whereas every operand here is checked against its *operation*
/// width.
fn eval_operand(expr: &HirExpr) -> Option<i128> {
    match &expr.kind {
        HirExprKind::IntLiteral(v) => Some(*v),
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
            let v = eval_operand(&u.operand).and_then(i128::checked_neg)?;
            limits::fits(v, &expr.ty).then_some(v)
        }
        HirExprKind::ArithBinary(ab) => {
            let lhs = eval_operand(&ab.lhs)?;
            let rhs = eval_operand(&ab.rhs)?;
            let v = apply_arith(ab.op, lhs, rhs)?;
            limits::fits(v, &ab.unified_ty).then_some(v)
        }
        HirExprKind::BitBinary(bb) => {
            let lhs = eval_operand(&bb.lhs)?;
            let rhs = eval_operand(&bb.rhs)?;
            let v = apply_bit(bb.op, lhs, rhs, &expr.ty)?;
            limits::fits(v, &expr.ty).then_some(v)
        }
        _ => None,
    }
}

/// Combine two evaluated integers through an arithmetic op. Each
/// arm uses checked arithmetic; a wrap propagates `None` so the
/// caller doesn't see a silently-wrapped result. Division and
/// modulo with `rhs == 0` also return `None` — sema's E0019 path
/// already diagnoses literal-zero divisors elsewhere.
fn apply_arith(op: ArithOp, lhs: i128, rhs: i128) -> Option<i128> {
    match op {
        ArithOp::Add => lhs.checked_add(rhs),
        ArithOp::Sub => lhs.checked_sub(rhs),
        ArithOp::Mul => lhs.checked_mul(rhs),
        // `rhs == 0` → None (sema's E0019 path diagnoses literal-zero divisors
        // at the right span); `checked_*` also guards the `i128::MIN / -1`
        // poison pair. Exhaustive (no `_`) so a new `ArithOp` breaks
        // compilation rather than silently folding to `None`.
        ArithOp::Div => (rhs != 0).then(|| lhs.checked_div(rhs)).flatten(),
        ArithOp::Mod => (rhs != 0).then(|| lhs.checked_rem(rhs)).flatten(),
    }
}

/// Combine two evaluated integers through a bitwise / shift op. A shift
/// count outside the operand type's width returns `None` (the shift would be
/// undefined / platform-dependent); a `<<` whose result leaves the width wraps,
/// as the instruction does.
fn apply_bit(op: BitOp, lhs: i128, rhs: i128, ty: &HirType) -> Option<i128> {
    // Every shift below needs the **operand type's** width, not the carrying
    // value's: a literal is held in `i128` and the program shifts an
    // `i8`/`i32`/… A `>>>` filling vacated bits with zero is meaningful only
    // against the type's own bit pattern, and a count at or past that width is
    // poison in LLVM. Without a type there is nothing to fold against —
    // "not a constant".
    let kind = ty.int_kind()?;
    let bits = kind.bits();
    match op {
        BitOp::And => Some(lhs & rhs),
        BitOp::Or => Some(lhs | rhs),
        BitOp::Xor => Some(lhs ^ rhs),
        // `<<` is a bit operation: the run-time instruction drops the bits that
        // leave the width, so the folded value does the same (`1 << 31` over an
        // `i32` is the sign bit, not an overflow).
        BitOp::Shl => u32::try_from(rhs)
            .ok()
            .filter(|&s| s < bits)
            .and_then(|s| lhs.checked_shl(s))
            .map(|shifted| kind.wrap(shifted)),
        BitOp::Shr => u32::try_from(rhs)
            .ok()
            .filter(|&s| s < bits)
            .and_then(|s| lhs.checked_shr(s)),
        // `>>>` is logical: mask to the operand's own width first, shift zeros
        // in from the top, read the result back at that type. Without the mask a
        // narrower operand would fold at `i64` width and the result would lie.
        BitOp::Ushr => u32::try_from(rhs)
            .ok()
            .filter(|&s| s < bits)
            .map(|s| kind.wrap((lhs & ((1i128 << bits) - 1)) >> s)),
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirNodeId, HirUnaryExpr, LocalId, ScalarSignedness};

    use super::*;

    fn lit(v: i128) -> HirExpr {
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
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        )
    }

    fn arith_ty(op: ArithOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                exactness: Default::default(),
            }),
        )
    }

    #[test]
    fn literal_evaluates_to_itself() {
        assert_eq!(try_eval(&lit(7)), Some(7));
    }

    #[test]
    fn test_try_eval_intermediate_overflow_abandons_fold() {
        // `(100000 * 100000) / 100000 : i32` — the product overflows i32
        // and wraps at runtime (→ 14100), so folding to the i64 quotient
        // 100000 would be a miscompile. The fold must be refused.
        let inner = arith(ArithOp::Mul, lit(100_000), lit(100_000)); // i32
        let outer = arith(ArithOp::Div, inner, lit(100_000)); // i32
        assert_eq!(try_eval(&outer), None);
    }

    #[test]
    fn test_try_eval_intermediate_within_width_still_folds() {
        // Same shape at i64 width — every intermediate fits, so it folds.
        let inner = arith_ty(ArithOp::Mul, lit(100_000), lit(100_000), HirType::I64);
        let outer = arith_ty(ArithOp::Div, inner, lit(100_000), HirType::I64);
        assert_eq!(try_eval(&outer), Some(100_000));
    }

    #[test]
    fn test_try_eval_top_level_overflow_is_still_returned() {
        // The outermost result is deliberately left unchecked here — the
        // caller (var_decl / const_fold) range-checks it against the
        // target type. `100 + 100 : i8` must still return 200 so the
        // let-binding path can raise E0001 against the i8 slot.
        let e = arith_ty(ArithOp::Add, lit(100), lit(100), HirType::I8);
        assert_eq!(try_eval(&e), Some(200));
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

    /// `i64::MAX + 1` folds to the value, and the **caller** is what rejects it.
    ///
    /// The evaluator works at the width a literal is carried at, which holds
    /// this sum exactly; `try_eval` documents that only the outermost result is
    /// left unchecked, because the caller range-checks it against the target
    /// type. So the refusal moved rather than disappeared — and it moved
    /// somewhere better: the fold now knows *which* value overflowed, and
    /// `var_decl` reports "evaluates to 9223372036854775808 which overflows type
    /// i64" where an unrepresentable intermediate could only decline to fold.
    #[test]
    fn overflow_during_fold_yields_the_value_for_the_caller_to_reject() {
        let sum = try_eval(&arith(ArithOp::Add, lit(i128::from(i64::MAX)), lit(1)));
        assert_eq!(sum, Some(i128::from(i64::MAX) + 1));
        assert!(
            !limits::fits(sum.expect("the sum folds"), &HirType::I64),
            "the caller's range check is what refuses this, and it must"
        );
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
            HirExprKind::Local(LocalId::new(0)),
        );
        assert_eq!(try_eval(&local), None);
    }

    #[test]
    fn test_try_eval_neg_of_i64_min_yields_the_value_for_the_caller_to_reject() {
        let neg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(lit(i128::from(i64::MIN))),
            }),
        );
        // `-i64::MIN` has no `i64` to land in, and the carrier holds it: the
        // fold succeeds and the type check refuses it, naming the value.
        let v = try_eval(&neg);
        assert_eq!(v, Some(-i128::from(i64::MIN)));
        assert!(!limits::fits(v.expect("the negation folds"), &HirType::I64));
    }

    #[test]
    fn test_apply_bit_shift_amount_out_of_range_returns_none() {
        assert_eq!(apply_bit(BitOp::Shl, 1, 64, &HirType::I64), None);
        assert_eq!(apply_bit(BitOp::Shl, 1, -1, &HirType::I64), None);
        assert_eq!(apply_bit(BitOp::Shr, 1, 64, &HirType::I64), None);
        assert_eq!(apply_bit(BitOp::Shr, 256, 1, &HirType::I64), Some(128));
        // `>>>` is logical: the i64 sign bit shifts to a positive
        // result, where arithmetic `>>` would sign-extend.
        assert_eq!(
            apply_bit(BitOp::Ushr, i128::from(i64::MIN), 4, &HirType::I64),
            Some(1i128 << 59)
        );
        assert_eq!(
            apply_bit(BitOp::Shr, i128::from(i64::MIN), 4, &HirType::I64),
            Some(i128::from(i64::MIN) >> 4)
        );
        assert_ne!(
            apply_bit(BitOp::Ushr, i128::from(i64::MIN), 4, &HirType::I64),
            apply_bit(BitOp::Shr, i128::from(i64::MIN), 4, &HirType::I64)
        );
        assert_eq!(apply_bit(BitOp::Ushr, 1, 64, &HirType::I64), None);
    }

    #[test]
    fn test_apply_bit_logical_ops_fold() {
        assert_eq!(
            apply_bit(BitOp::And, 0b1100, 0b1010, &HirType::I64),
            Some(0b1000)
        );
        assert_eq!(
            apply_bit(BitOp::Or, 0b1100, 0b1010, &HirType::I64),
            Some(0b1110)
        );
        assert_eq!(
            apply_bit(BitOp::Xor, 0b1100, 0b1010, &HirType::I64),
            Some(0b0110)
        );
        assert_eq!(apply_bit(BitOp::Shl, 1, 4, &HirType::I64), Some(16));
    }

    #[test]
    fn test_apply_bit_shl_into_the_sign_bit_wraps_within_the_type() {
        assert_eq!(
            apply_bit(BitOp::Shl, 1, 31, &HirType::I32),
            Some(i128::from(i32::MIN))
        );
        assert_eq!(apply_bit(BitOp::Shl, 1, 7, &HirType::I8), Some(-128));
        assert_eq!(apply_bit(BitOp::Shl, 1, 32, &HirType::I32), None);
    }

    #[test]
    fn test_apply_arith_mod_by_zero_returns_none() {
        assert_eq!(apply_arith(ArithOp::Mod, 7, 0), None);
        assert_eq!(apply_arith(ArithOp::Mod, 7, 3), Some(1));
    }
}
