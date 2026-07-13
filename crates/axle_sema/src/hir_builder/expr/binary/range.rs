//! Range operators: `a..b` / `a..=b`.
//!
//! Both produce a `HirType::Range(T)` where `T` is the operand
//! type. The `inclusive` flag on the HIR variant distinguishes the
//! two.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirRangeBinary, HirType};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    inclusive: bool,
    mut lo: HirExpr,
    mut hi: HirExpr,
    span: Span,
) -> HirExpr {
    // Widen an integer-literal bound to the other bound's integer type so
    // the ubiquitous `0..arr.length` (an `i32` literal against an `i64`
    // length) type-checks without an explicit cast. Only a bare literal
    // retypes — its value is representation-independent — so no runtime
    // conversion is introduced and a genuine `i8`-var vs `i64`-var mismatch
    // still surfaces below.
    widen_literal_bound(&mut lo, &mut hi);
    // Both bounds must be numeric and share the same type. Without
    // these checks codegen would later trip on `coerce_numeric` for
    // non-numeric ops, with a span-less internal error. An
    // already-errored bound (`Unit` / `Error`) is treated as
    // "already diagnosed" so a single upstream fault doesn't spawn a
    // parasitic `range_bound_not_numeric` — same discipline as
    // `arith` / `bit` / `logic`.
    if !is_numeric_or_deferred(&lo.ty) {
        let found = ctx.pretty_type(&lo.ty);
        ctx.err(SemanticError::range_bound_not_numeric_lo(&found, lo.span));
    }
    if !is_numeric_or_deferred(&hi.ty) {
        let found = ctx.pretty_type(&hi.ty);
        ctx.err(SemanticError::range_bound_not_numeric_hi(&found, hi.span));
    }
    if lo.ty.is_numeric() && hi.ty.is_numeric() && lo.ty != hi.ty {
        let lo_pretty = ctx.pretty_type(&lo.ty);
        let hi_pretty = ctx.pretty_type(&hi.ty);
        ctx.err(SemanticError::range_bounds_type_mismatch(
            &lo_pretty, &hi_pretty, span,
        ));
    }

    let ty = HirType::Range(Box::new(lo.ty.clone()));
    // Default signedness — `analysis::range_signedness` overrides
    // for ranges whose both bounds are provably ≥ 0.
    ctx.make_expr(
        span,
        ty,
        HirExprKind::RangeBinary(HirRangeBinary {
            inclusive,
            lo: Box::new(lo),
            hi: Box::new(hi),
            signedness: axle_hir::RangeSignedness::default(),
        }),
    )
}

/// Accept numeric bounds and the already-diagnosed placeholders
/// (`Unit` / `Error`) so a failed subtree doesn't trigger a second,
/// parasitic `range_bound_not_numeric` diagnostic.
fn is_numeric_or_deferred(ty: &HirType) -> bool {
    ty.is_numeric() || matches!(ty, HirType::Unit | HirType::Error)
}

/// Retype a bare integer-literal bound to the *other* bound's integer type
/// when the two differ. Widening a literal is representation-free (no
/// runtime cast), so `0..arr.length` reads as an `i64` range. Only one
/// side may be the literal; two literals of different explicit types, or a
/// literal-vs-non-integer pairing, are left for the mismatch check.
fn widen_literal_bound(lo: &mut HirExpr, hi: &mut HirExpr) {
    let both_int = matches!(
        lo.ty,
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64
    ) && matches!(
        hi.ty,
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64
    );
    if !both_int || lo.ty == hi.ty {
        return;
    }
    match (
        matches!(lo.kind, HirExprKind::IntLiteral(_)),
        matches!(hi.kind, HirExprKind::IntLiteral(_)),
    ) {
        (true, false) => lo.ty = hi.ty.clone(),
        (false, true) => hi.ty = lo.ty.clone(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_builder::expr::leaves::literals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn exclusive_range_of_i32() {
        let mut ctx = LowerCtx::new();
        let lo = literals::int_literal(&mut ctx, 0, sp());
        let hi = literals::int_literal(&mut ctx, 10, sp());
        let e = check(&mut ctx, false, lo, hi, sp());
        assert_eq!(e.ty, HirType::Range(Box::new(HirType::I32)));
        assert!(matches!(
            e.kind,
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                ..
            })
        ));
    }

    #[test]
    fn inclusive_range_flag() {
        let mut ctx = LowerCtx::new();
        let lo = literals::int_literal(&mut ctx, 0, sp());
        let hi = literals::int_literal(&mut ctx, 10, sp());
        let e = check(&mut ctx, true, lo, hi, sp());
        assert!(matches!(
            e.kind,
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: true,
                ..
            })
        ));
    }

    /// `"a"..10` — a non-numeric bound surfaces `range_bound_not_numeric`.
    #[test]
    fn test_range_non_numeric_lower_bound_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lo = literals::string_literal(&mut ctx, "a", sp());
        let hi = literals::int_literal(&mut ctx, 10, sp());
        let _ = check(&mut ctx, false, lo, hi, sp());
        assert!(
            !ctx.errors.is_empty(),
            "non-numeric lower bound must emit a diagnostic"
        );
    }

    /// `0_i8 .. 10_i64` — mismatched bound types are rejected.
    #[test]
    fn test_range_mismatched_bound_types_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lo = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I8,
            HirExprKind::IntLiteral(0),
        );
        let hi = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(10),
        );
        let _ = check(&mut ctx, false, lo, hi, sp());
        assert!(
            !ctx.errors.is_empty(),
            "mismatched bound types must emit a diagnostic"
        );
    }

    /// `0 .. someI64` — a bare `i32` literal widens to the non-literal
    /// `i64` bound, so `0..arr.length` type-checks without a cast and the
    /// range is `Range(i64)`.
    #[test]
    fn test_range_literal_lower_widens_to_non_literal_upper() {
        let mut ctx = LowerCtx::new();
        let lo = literals::int_literal(&mut ctx, 0, sp()); // i32 literal
        let hi = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::Local(axle_hir::LocalId::new(0)), // non-literal i64
        );
        let e = check(&mut ctx, false, lo, hi, sp());
        assert!(ctx.errors.is_empty(), "widened literal must not mismatch");
        assert_eq!(e.ty, HirType::Range(Box::new(HirType::I64)));
    }

    /// An already-errored bound must NOT cascade a second diagnostic.
    #[test]
    fn test_range_errored_bound_does_not_cascade() {
        let mut ctx = LowerCtx::new();
        let lo = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::Error,
            HirExprKind::Error,
        );
        let hi = literals::int_literal(&mut ctx, 10, sp());
        let _ = check(&mut ctx, false, lo, hi, sp());
        assert!(
            ctx.errors.is_empty(),
            "errored bound must not cascade, got {:?}",
            ctx.errors
        );
    }
}
