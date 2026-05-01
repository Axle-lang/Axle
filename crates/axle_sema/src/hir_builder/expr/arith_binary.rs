//! Arithmetic binary operators: `+ - * / %`.
//!
//! The operands must both be numeric; the result type is their
//! promoted-numeric join so `1 + 1.5` types as `F64` instead of
//! the LHS's `I32`. The promotion helper lives on
//! [`crate::assignability::promote_numeric`] — shared with the
//! `cmp_binary` path so widening stays consistent.

use super::super::ctx::LowerCtx;
use crate::assignability::promote_numeric;
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{ArithOp, HirArithBinary, HirExpr, HirExprKind, HirType};

pub fn check(ctx: &mut LowerCtx, op: ArithOp, lhs: HirExpr, rhs: HirExpr, span: Span) -> HirExpr {
    // Reject obvious primitive mismatches (`"str" * 2`, `10 - "5"`).
    // String+anything goes through StringConcat, not ArithBinary, so
    // a non-numeric landing here is a real error.
    if !is_numeric_or_deferred(&lhs.ty) || !is_numeric_or_deferred(&rhs.ty) {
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
        if let Some(result) = eval_const_arith(op, *l, *r) {
            if let Some(range) = sized_int_range(&ty) {
                if result < range.0 || result > range.1 {
                    ctx.err(SemanticError::int_literal_out_of_range(
                        result, &ty, range, span,
                    ));
                }
            }
        }
    }
    ctx.make_expr(
        span,
        ty,
        HirExprKind::ArithBinary(HirArithBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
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

/// Inclusive `(min, max)` range for each sized integer type.
/// Mirrors the helper in `literals.rs` — kept here to avoid making
/// that module's helper crate-public for one extra call site.
fn sized_int_range(t: &HirType) -> Option<(i64, i64)> {
    Some(match t {
        HirType::I8 => (i8::MIN as i64, i8::MAX as i64),
        HirType::I16 => (i16::MIN as i64, i16::MAX as i64),
        HirType::I32 => (i32::MIN as i64, i32::MAX as i64),
        HirType::I64 => (i64::MIN, i64::MAX),
        _ => return None,
    })
}

/// Accept numeric types and known placeholders so we don't
/// double-fire on earlier errors. `Unit` is treated as "this
/// expression already produced a diagnostic" — skip.
fn is_numeric_or_deferred(ty: &HirType) -> bool {
    ty.is_numeric() || matches!(ty, HirType::Unit | HirType::Error)
}

/// `true` iff `e` is a literal `0` (int) or `0.0` (float). Used by
/// the div / mod check to flag obvious zero divisors.
fn is_literal_zero(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::IntLiteral(0) => true,
        HirExprKind::FloatLiteral(v) => *v == 0.0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::literals;
    use super::*;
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
}
