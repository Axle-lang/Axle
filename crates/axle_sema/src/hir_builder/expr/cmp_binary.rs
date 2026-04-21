//! Comparison operators: `== != < <= > >=`. Result is always `Bool`.
//!
//! Audit §5.1 splits equality (`==`, `!=`) from ordering (`<`, …)
//! because the typing rules differ — equality works on any two
//! same-typed values, ordering requires an ordered domain. Both
//! share a HIR variant.

use super::super::ctx::SemaCtx;
use crate::error::SemanticError;
use axle_common::Span;
use axle_hir::{CmpOp, HirCmpBinary, HirExpr, HirExprKind, HirType};

pub fn equality(
    ctx: &mut SemaCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    build(ctx, op, lhs, rhs, span, /* require_ordered */ false)
}

pub fn ordering(
    ctx: &mut SemaCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    build(ctx, op, lhs, rhs, span, /* require_ordered */ true)
}

fn build(
    ctx: &mut SemaCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
    require_ordered: bool,
) -> HirExpr {
    // Ported from pass2_resolution::expr_binary_cmp. Equality works
    // on any two compatible types; ordering requires both sides to
    // be numeric. User↔User is accepted as "trust sema", Unit is
    // already-errored.
    if require_ordered {
        if !is_ordered(&lhs.ty) || !is_ordered(&rhs.ty) {
            ctx.err(SemanticError::type_mismatch(
                format!(
                    "Comparison operator requires ordered operands, got {:?} and {:?}",
                    lhs.ty, rhs.ty
                ),
                span,
            ));
        }
    } else if !cmp_compatible(&lhs.ty, &rhs.ty) {
        ctx.err(SemanticError::type_mismatch(
            format!(
                "Equality operator operands must be compatible, got {:?} and {:?}",
                lhs.ty, rhs.ty
            ),
            span,
        ));
    }
    ctx.make_expr(span, HirType::Bool, HirExprKind::CmpBinary(HirCmpBinary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
    }))
}

fn is_ordered(ty: &HirType) -> bool {
    ty.is_numeric() || matches!(ty, HirType::Char | HirType::Unit)
}

fn cmp_compatible(a: &HirType, b: &HirType) -> bool {
    if a == b {
        return true;
    }
    if a.is_numeric() && b.is_numeric() {
        return true;
    }
    matches!(
        (a, b),
        (HirType::User(_), HirType::User(_)) | (HirType::Unit, _) | (_, HirType::Unit)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::literals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn lt_returns_bool() {
        let mut ctx = SemaCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::int_literal(&mut ctx, 2, sp());
        let e = ordering(&mut ctx, CmpOp::Less, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert!(matches!(
            e.kind,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                ..
            })
        ));
    }
}
