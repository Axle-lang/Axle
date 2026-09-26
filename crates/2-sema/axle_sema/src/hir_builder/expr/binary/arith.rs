//! Arithmetic binary operators: `+ - * / %`.
//!
//! The operands must both be numeric; the result type is their
//! promoted-numeric join so `1 + 1.5` types as `F64` instead of
//! the LHS's `I32`. The promotion helper lives on
//! [`crate::assignability::promote_numeric`] — shared with the
//! `cmp_binary` path so widening stays consistent.
//!
//! ## Overflow semantics
//!
//! Runtime integer arithmetic **wraps** on overflow per the
//! 2-complement representation — codegen emits `add` / `sub` / `mul`
//! without the `nsw` / `nuw` flags, so LLVM is not allowed to assume
//! no-overflow and the runtime result matches `i64::wrapping_add` &
//! co. Compile-time overflow IS rejected: `eval_const_arith` routes
//! through `checked_*` and `const_int_overflow` diagnoses any fold whose
//! value escapes the target type's range — including a fold that
//! overflows `i64` itself (`i64::MAX * 2` typed `i64`), reported against
//! the `i64` bounds. The target is the slot's own type when every leaf is
//! a literal ([`crate::hir_builder::expr::coerce::const_int`]), so
//! `let x : i8 = 100 + 100;` is refused for overflowing `i8` and not for
//! being an `i32`.
//! Float overflow follows IEEE 754 (saturates to
//! `±Inf`, never traps).

use axle_diagnostics::Span;
use axle_hir::{ArithOp, HirArithBinary, HirExpr, HirExprKind, HirType, ScalarSignedness};

use crate::assignability::{join_numeric, promote_numeric, NumericJoin};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::int_eval::limits;

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: ArithOp,
    mut lhs: HirExpr,
    mut rhs: HirExpr,
    span: Span,
) -> HirExpr {
    super::adopt_unsigned_literal_type(&mut lhs, &mut rhs);
    // Reject obvious primitive mismatches (`"str" * 2`, `10 - "5"`,
    // `f() + 1` where `f` returns `void`). String+anything goes through
    // StringConcat, not ArithBinary, so a non-numeric landing here is a
    // real error.
    if !operand_ok(&lhs) || !operand_ok(&rhs) {
        let l = ctx.pretty_type(&lhs.ty);
        let r = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::arithmetic_non_numeric(&l, &r, span));
    }
    // SIMD shape compatibility is owned by `promote_numeric`: it returns
    // `Some` exactly when both sides are the same vector shape (lanes +
    // element + signedness all equal) and `None` for a mismatch or a
    // scalar↔vector mix. Derive the diagnostic from that single rule
    // rather than re-testing the shape here, so the message and the
    // result-type stamp can never disagree (the shape rule lives in
    // exactly one place — CONV-005 spirit, intra-sema).
    let any_vec = matches!(&lhs.ty, HirType::Vec { .. }) || matches!(&rhs.ty, HirType::Vec { .. });
    if any_vec && promote_numeric(&lhs.ty, &rhs.ty).is_none() {
        let l = ctx.pretty_type(&lhs.ty);
        let r = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::arithmetic_non_numeric(&l, &r, span));
    }
    // Promote to the wider of the two operand types. Falls back to
    // the LHS type when either side is non-numeric (already
    // diagnosed) so an `Error`-tainted subtree doesn't spawn follow-on
    // cascades.
    //
    // A signed/unsigned pair is neither of those: both operands are fine and
    // the join is what has no answer, so it is reported here rather than
    // resolved by taking the left side's reading.
    let ty = match join_numeric(&lhs.ty, &rhs.ty) {
        NumericJoin::Ok(t) => t,
        NumericJoin::SignednessMismatch => {
            super::report_signedness_mix(ctx, &lhs.ty, &rhs.ty, span);
            HirType::Error
        }
        NumericJoin::NotNumeric => lhs.ty.clone(),
    };
    // Reject `_ / 0` and `_ % 0` for a literal-zero divisor — integer
    // *and* float. Integer `/ 0` traps (SIGFPE); float `/ 0.0` is trapped
    // at runtime too by the codegen `FLOAT_DIV` guard, so a provably-zero
    // float divisor is rejected here for consistency with that trap rather
    // than admitted on an IEEE-754 premise the runtime does not honour.
    // Non-literal zero divisors are not analysed (would need flow-sensitive
    // value tracking).
    if matches!(op, ArithOp::Div | ArithOp::Mod) && is_literal_zero(&rhs) {
        ctx.err(SemanticError::division_by_zero(span));
    }
    // Constant-fold reachability check: when both operands are
    // integer literals, evaluate the result with checked arithmetic
    // and emit `int_literal_out_of_range` if it overflows the
    // promoted target type. Catches `let x : i8 = 100 + 100;` which
    // would otherwise wrap silently at codegen time. Non-literal
    // operands are not analysed (would need flow-sensitive value
    // tracking).
    if let (HirExprKind::IntLiteral(l), HirExprKind::IntLiteral(r)) = (&lhs.kind, &rhs.kind) {
        // Reject literal `INT_MIN / -1` and `INT_MIN % -1` for the
        // promoted target type. LLVM `sdiv` / `srem` produce a
        // poison value on this pair (mathematical quotient is
        // INT_MAX + 1, doesn't fit). `checked_div` / `checked_rem`
        // already return None on the i64 case; check the narrower
        // promoted-type range too so `i8 INT_MIN / -1` is caught.
        if matches!(op, ArithOp::Div | ArithOp::Mod) && *r == -1 {
            if let Some((min, _)) = limits::signed_range_of(&ty) {
                if *l == min {
                    ctx.err(SemanticError::division_overflow(span));
                }
            }
        }
        // Fold the operation and report a value the target cannot hold. The
        // message names a **constant expression**, not a literal: the value is
        // one this fold computed, and `2147483647 + 1` reported as "integer
        // literal 2147483648" named a literal the source does not write.
        //
        // Only the innermost fold speaks. An operand whose own value already
        // escapes `ty` has been reported where it is — by the literal path, or
        // by this same check one level down — and a second message about what
        // it then produced names a consequence, not the mistake:
        // `let x : i8 = 100 * 2 - 1;` is one error about the 200.
        if let Some(range) = limits::signed_range_of(&ty) {
            let operands_fit = [*l, *r].iter().all(|v| range.0 <= *v && *v <= range.1);
            let folded = overflow_of(eval_const_arith(op, *l, *r), range);
            if let Some(value) = folded.filter(|_| operands_fit) {
                let ty_pretty = ctx.pretty_type(&ty);
                ctx.err(SemanticError::const_int_overflow(value, &ty_pretty, span));
            }
        }
    }
    // The promoted type IS the result type, IS the type both
    // operands must be coerced to before the op. Stamp it on the
    // payload so codegen reads one field instead of re-running the
    // promotion rule with its `promote_pair` duplicate.
    let unified_ty = ty.clone();
    ctx.make_expr(
        span,
        ty,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty,
            exactness: Default::default(),
        }),
    )
}

/// Outcome of constant-folding `lhs op rhs` on `i64`.
enum ConstArith {
    /// The fold produced a representable value.
    Value(i128),
    /// The operation overflowed `i64` itself (e.g. `i64::MAX * 2`). The
    /// payload is the saturated bound (`i64::MAX` / `i64::MIN`) in the
    /// overflow direction — a stand-in for a value the target can't hold.
    Overflow(i128),
    /// The fold isn't analysable here — a `Div`/`Mod` by zero (diagnosed
    /// separately by the literal-zero guard) or a non-arithmetic op.
    NotFoldable,
}

/// The value a fold cannot hold in `range`, or `None` when it fits.
///
/// An `i64` overflow answers with the saturated bound, which stands in for a
/// value `i64` cannot represent at all.
fn overflow_of(folded: ConstArith, range: (i128, i128)) -> Option<i128> {
    match folded {
        ConstArith::Value(v) if v < range.0 || v > range.1 => Some(v),
        ConstArith::Overflow(saturated) => Some(saturated),
        ConstArith::Value(_) | ConstArith::NotFoldable => None,
    }
}

/// Evaluate `lhs op rhs` on `i64` with checked arithmetic, classifying
/// the result so the caller can route a true `i64` overflow to a range
/// diagnostic instead of conflating it with "not foldable".
fn eval_const_arith(op: ArithOp, lhs: i128, rhs: i128) -> ConstArith {
    let (checked, saturated) = match op {
        ArithOp::Add => (lhs.checked_add(rhs), lhs.saturating_add(rhs)),
        ArithOp::Sub => (lhs.checked_sub(rhs), lhs.saturating_sub(rhs)),
        ArithOp::Mul => (lhs.checked_mul(rhs), lhs.saturating_mul(rhs)),
        // `i64::MIN / -1` overflows; it is diagnosed by the dedicated
        // `INT_MIN / -1` guard above, so treat it as not-foldable here to
        // avoid a duplicate range diagnostic.
        ArithOp::Div if rhs != 0 => return classify_checked(lhs.checked_div(rhs)),
        ArithOp::Mod if rhs != 0 => return classify_checked(lhs.checked_rem(rhs)),
        _ => return ConstArith::NotFoldable,
    };
    match checked {
        Some(v) => ConstArith::Value(v),
        None => ConstArith::Overflow(saturated),
    }
}

/// Classify a `checked_div` / `checked_rem` result: `None` means the
/// `INT_MIN / -1` overflow already covered by the dedicated guard, so it
/// is treated as not-foldable rather than a second overflow report.
fn classify_checked(result: Option<i128>) -> ConstArith {
    match result {
        Some(v) => ConstArith::Value(v),
        None => ConstArith::NotFoldable,
    }
}

/// `true` when an operand is acceptable for arithmetic. An operand
/// already diagnosed upstream — an `Error` node or an `Error` type —
/// defers so we don't cascade a second diagnostic. Otherwise the operand
/// must be numeric: a genuine `Unit` (`void`) result (a call to a
/// `void`-returning fn) is a real non-numeric and IS reported here,
/// mirroring the cast path's void-operand rejection. SIMD vectors with a
/// numeric lane shape are accepted: arith on `f64x4 + f64x4` lowers to
/// elementwise `fadd` via the existing scalar path (inkwell
/// `build_float_add` accepts vector operands).
fn operand_ok(e: &HirExpr) -> bool {
    if matches!(e.kind, HirExprKind::Error) || matches!(e.ty, HirType::Error) {
        return true;
    }
    match &e.ty {
        HirType::Vec { elem, .. } => elem.is_numeric(),
        ty => ty.is_numeric(),
    }
}

/// `true` iff `e` is a literal `0` (int) or `0.0` (float). Used by
/// the div / mod check to flag obvious zero divisors.
fn is_literal_zero(e: &HirExpr) -> bool {
    e.as_int_literal() == Some(0) || matches!(&e.kind, HirExprKind::FloatLiteral(v) if *v == 0.0)
}

#[cfg(test)]
mod tests {
    use axle_hir::{HirNodeId, HirType};

    use super::*;
    use crate::error::ErrorCode;
    use crate::hir_builder::expr::leaves::literals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn add_i32_preserves_i32() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::int_literal(&mut ctx, 2, sp());
        let e = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(
            e.kind,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                ..
            })
        ));
    }

    // Regression: mixing int and float must widen to the float,
    // not silently carry the LHS integer type.
    #[test]
    fn int_plus_float_widens_to_f64() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::float_literal(&mut ctx, 1.5, sp());
        let e = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::F64);
    }

    /// Two `i8` literal operands whose sum overflows `i8::MAX`
    /// must surface `int_literal_out_of_range` (E0001) at sema
    /// time — otherwise the result wraps silently at codegen.
    #[test]
    fn literal_arithmetic_overflow_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I8,
            HirExprKind::IntLiteral(100),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I8,
            HirExprKind::IntLiteral(100),
        );
        let _ = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&ErrorCode::E0001),
            "expected E0001 for i8 100+100, got {:?}",
            codes
        );
    }

    #[test]
    fn i8_plus_i64_widens_to_i64() {
        let mut ctx = LowerCtx::new();
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I8,
            HirExprKind::IntLiteral(1),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(2),
        );
        let e = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I64);
    }

    /// `x / 0` with a literal zero divisor must be rejected at sema —
    /// the alternative is a SIGFPE at runtime.
    #[test]
    fn test_arith_division_by_literal_zero_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 10, sp());
        let rhs = literals::int_literal(&mut ctx, 0, sp());
        let _ = check(&mut ctx, ArithOp::Div, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "10 / 0 must emit a division-by-zero diagnostic"
        );
    }

    /// `i32::MIN / -1` overflows (mathematical quotient is INT_MAX+1):
    /// LLVM `sdiv` produces poison, so sema must reject it.
    #[test]
    fn test_arith_division_overflow_min_by_neg_one_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(i32::MIN as i128),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(-1),
        );
        let _ = check(&mut ctx, ArithOp::Div, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "i32::MIN / -1 must emit a division-overflow diagnostic"
        );
    }

    /// `i64::MAX * 2` typed `i64` overflows `i64` during the fold itself —
    /// `checked_mul` returns `None`. The module must still reject it
    /// (E0001) rather than letting it wrap silently at runtime.
    #[test]
    fn test_arith_literal_overflow_past_i64_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(i128::from(i64::MAX)),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(2),
        );
        let _ = check(&mut ctx, ArithOp::Mul, lhs, rhs, sp());
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&ErrorCode::E0001),
            "i64::MAX * 2 (overflows i64) must emit E0001, got {:?}",
            codes
        );
    }

    /// A fold that stays within `i64` and within the target range must
    /// NOT emit a range diagnostic — the overflow path is for genuine
    /// overflow only, not every large literal.
    #[test]
    fn test_arith_literal_in_range_i64_is_clean() {
        let mut ctx = LowerCtx::new();
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(i128::from(i64::MAX) / 2),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(2),
        );
        let _ = check(&mut ctx, ArithOp::Mul, lhs, rhs, sp());
        assert!(
            ctx.errors.is_empty(),
            "an in-range i64 fold must not emit a range diagnostic, got {:?}",
            ctx.errors
        );
    }

    /// `"s" * 2` — a non-numeric operand surfaces `arithmetic_non_numeric`.
    #[test]
    fn test_arith_non_numeric_operand_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::string_literal(&mut ctx, "s", sp());
        let rhs = literals::int_literal(&mut ctx, 2, sp());
        let _ = check(&mut ctx, ArithOp::Mul, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "\"s\" * 2 must emit arithmetic_non_numeric"
        );
    }
}
