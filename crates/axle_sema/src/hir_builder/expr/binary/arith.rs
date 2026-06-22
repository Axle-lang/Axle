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
//! co. Compile-time literal overflow IS rejected: `eval_const_arith`
//! routes through `checked_*` and `int_literal_out_of_range`
//! diagnoses any literal whose folded value escapes the promoted
//! type's range. Float overflow follows IEEE 754 (saturates to
//! `±Inf`, never traps).

use crate::assignability::promote_numeric;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::int_eval::limits;
use axle_diagnostics::Span;
use axle_hir::{ArithOp, HirArithBinary, HirExpr, HirExprKind, HirType};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: ArithOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    // Reject obvious primitive mismatches (`"str" * 2`, `10 - "5"`).
    // String+anything goes through StringConcat, not ArithBinary, so
    // a non-numeric landing here is a real error.
    if !is_numeric_or_deferred(&lhs.ty) || !is_numeric_or_deferred(&rhs.ty) {
        let l = ctx.pretty_type(&lhs.ty);
        let r = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::arithmetic_non_numeric(&l, &r, span));
    }
    // SIMD vectors: shapes must match exactly. No broadcasting (use
    // `.splat(...)` to lift a scalar) and no cross-shape arithmetic.
    if let (
        HirType::Vec {
            elem: ea,
            lanes: la,
            signed: sa,
        },
        HirType::Vec {
            elem: eb,
            lanes: lb,
            signed: sb,
        },
    ) = (&lhs.ty, &rhs.ty)
    {
        if la != lb || ea != eb || sa != sb {
            let l = ctx.pretty_type(&lhs.ty);
            let r = ctx.pretty_type(&rhs.ty);
            ctx.err(SemanticError::arithmetic_non_numeric(&l, &r, span));
        }
    } else if matches!(&lhs.ty, HirType::Vec { .. }) || matches!(&rhs.ty, HirType::Vec { .. }) {
        // Mixed scalar/vector is rejected; broadcasting requires an
        // explicit `.splat(...)` per the SIMD spec.
        let l = ctx.pretty_type(&lhs.ty);
        let r = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::arithmetic_non_numeric(&l, &r, span));
    }
    // Reject `_ / 0` and `_ % 0` when the divisor is a literal zero —
    // the alternative is a SIGFPE at runtime. Non-literal zero divisors
    // are not analysed (would need flow-sensitive value tracking).
    if matches!(op, ArithOp::Div | ArithOp::Mod) && is_literal_zero(&rhs) {
        ctx.err(SemanticError::division_by_zero(span));
    }
    // Promote to the wider of the two operand types. Falls back to
    // the LHS type when either side is non-numeric (already
    // diagnosed) so an `Error`-tainted subtree doesn't spawn follow-on
    // cascades.
    let ty = promote_numeric(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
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
        if let Some(result) = eval_const_arith(op, *l, *r) {
            if let Some(range) = limits::signed_range_of(&ty) {
                if result < range.0 || result > range.1 {
                    ctx.err(SemanticError::int_literal_out_of_range(
                        result, &ty, range, span,
                    ));
                }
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
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty,
        }),
    )
}

/// Evaluate `lhs op rhs` on `i64` with checked arithmetic. Returns
/// `None` if the op is `Div`/`Mod` with a zero divisor (already
/// diagnosed) or if the operation itself overflows `i64`.
fn eval_const_arith(op: ArithOp, lhs: i64, rhs: i64) -> Option<i64> {
    match op {
        ArithOp::Add => lhs.checked_add(rhs),
        ArithOp::Sub => lhs.checked_sub(rhs),
        ArithOp::Mul => lhs.checked_mul(rhs),
        ArithOp::Div if rhs != 0 => lhs.checked_div(rhs),
        ArithOp::Mod if rhs != 0 => lhs.checked_rem(rhs),
        _ => None,
    }
}

/// Accept numeric types and known placeholders so we don't
/// double-fire on earlier errors. `Unit` is treated as "this
/// expression already produced a diagnostic" — skip. SIMD vectors
/// with a numeric lane shape are accepted: arith on `f64x4 + f64x4`
/// lowers to elementwise `fadd` via the existing scalar path
/// (inkwell `build_float_add` accepts vector operands).
fn is_numeric_or_deferred(ty: &HirType) -> bool {
    if let HirType::Vec { elem, .. } = ty {
        return elem.is_numeric();
    }
    ty.is_numeric() || matches!(ty, HirType::Unit | HirType::Error)
}

/// `true` iff `e` is a literal `0` (int) or `0.0` (float). Used by
/// the div / mod check to flag obvious zero divisors.
fn is_literal_zero(e: &HirExpr) -> bool {
    e.as_int_literal() == Some(0) || matches!(&e.kind, HirExprKind::FloatLiteral(v) if *v == 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_builder::expr::leaves::literals;
    use axle_hir::HirType;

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
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I8,
            HirExprKind::IntLiteral(100),
        );
        let rhs = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I8,
            HirExprKind::IntLiteral(100),
        );
        let _ = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&crate::error::ErrorCode::E0001),
            "expected E0001 for i8 100+100, got {:?}",
            codes
        );
    }

    #[test]
    fn i8_plus_i64_widens_to_i64() {
        let mut ctx = LowerCtx::new();
        let lhs = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I8,
            HirExprKind::IntLiteral(1),
        );
        let rhs = HirExpr::new(
            axle_hir::HirNodeId::new(0),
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
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(i32::MIN as i64),
        );
        let rhs = HirExpr::new(
            axle_hir::HirNodeId::new(0),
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
