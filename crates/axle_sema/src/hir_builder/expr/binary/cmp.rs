//! Comparison operators: `== != < <= > >=`. Result is always `Bool`.
//!
//! Equality (`==`, `!=`) is split from ordering (`<`, …) because
//! the typing rules differ — equality works on any two same-typed
//! values, ordering requires an ordered domain. Both share a HIR
//! variant.

use super::super::super::ctx::LowerCtx;
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{CmpOp, HirCmpBinary, HirExpr, HirExprKind, HirType};

pub(crate) fn equality(
    ctx: &mut LowerCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    build(ctx, op, lhs, rhs, span, /* require_ordered */ false)
}

pub(crate) fn ordering(
    ctx: &mut LowerCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    build(ctx, op, lhs, rhs, span, /* require_ordered */ true)
}

fn build(
    ctx: &mut LowerCtx,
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
            let l = ctx.pretty_type(&lhs.ty);
            let r = ctx.pretty_type(&rhs.ty);
            ctx.err(SemanticError::comparison_unordered(&l, &r, span));
        }
    } else if !ctx.is_assignable_in(&lhs.ty, &rhs.ty, AssignContext::MatchArm)
        && !ctx.is_assignable_in(&rhs.ty, &lhs.ty, AssignContext::MatchArm)
    {
        // Equality is symmetric — accept the pair if either flow
        // direction would. Lets `q == null` (where `q : Box | null`
        // and `null : Nullable<Unit>`) typecheck via the null-
        // literal-into-nullable rule, regardless of whether the user
        // wrote `q == null` or `null == q`.
        let l = ctx.pretty_type(&lhs.ty);
        let r = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::equality_incompatible(&l, &r, span));
    }
    // Common operand type — `promote_numeric` for the numeric case,
    // `lhs.ty` otherwise (equality on classes / nullable / Bool …).
    // Codegen reads this field and skips the duplicated promotion
    // rule that previously lived in `expr::numeric::promote_pair`.
    let unified_ty = crate::assignability::promote_numeric(&lhs.ty, &rhs.ty)
        .unwrap_or_else(|| lhs.ty.clone());
    ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty,
        }),
    )
}

fn is_ordered(ty: &HirType) -> bool {
    ty.is_numeric() || matches!(ty, HirType::Char | HirType::Unit)
}

#[cfg(test)]
mod tests {
    use super::super::super::leaves::literals;
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn lt_returns_bool() {
        let mut ctx = LowerCtx::new();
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
