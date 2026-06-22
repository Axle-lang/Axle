//! Comparison operators: `== != < <= > >=`. Result is always `Bool`.
//!
//! Equality (`==`, `!=`) is split from ordering (`<`, …) because
//! the typing rules differ — equality works on any two same-typed
//! values, ordering requires an ordered domain. Both share a HIR
//! variant.

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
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
    // Equality works on any two compatible types; ordering requires
    // both sides to be numeric. User↔User is accepted as "trust
    // sema", Unit is already-errored.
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
    // Common operand type — `promote_numeric` for the numeric case
    // (the wider type, so `i32 == f64` unifies to `F64` and both
    // sides compare as `f64`). For a non-numeric pair the
    // `lhs.ty` fallback is deliberately arbitrary and INERT: codegen
    // reads `unified_ty` only for the `String` and `User(enum)`
    // branches; every other non-numeric pair routes through
    // `cmp_pointers`, which ignores this field. A future reader must
    // not treat the fallback as a symmetric truth over the whole
    // non-numeric domain.
    let unified_ty =
        crate::assignability::promote_numeric(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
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
    use super::*;
    use crate::hir_builder::expr::leaves::literals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn typed(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(axle_hir::HirNodeId::new(0), sp(), ty, kind)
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

    /// `i32 == f64` — the unified operand type is the wider `F64`,
    /// so codegen compares both sides as floats.
    #[test]
    fn test_cmp_equality_int_float_unifies_to_f64() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::float_literal(&mut ctx, 1.5, sp());
        let e = equality(&mut ctx, CmpOp::Eq, lhs, rhs, sp());
        let HirExprKind::CmpBinary(c) = e.kind else {
            panic!("expected CmpBinary");
        };
        assert_eq!(c.unified_ty, HirType::F64);
    }

    /// `String < String` is not an ordered comparison — surface
    /// `comparison_unordered`.
    #[test]
    fn test_cmp_ordering_string_operands_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::string_literal(&mut ctx, "a", sp());
        let rhs = literals::string_literal(&mut ctx, "b", sp());
        let _ = ordering(&mut ctx, CmpOp::Less, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "String < String must emit comparison_unordered"
        );
    }

    /// `Bool == i32` — incompatible equality pair surfaces
    /// `equality_incompatible`.
    #[test]
    fn test_cmp_equality_bool_int_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = typed(HirType::Bool, HirExprKind::BoolLiteral(true));
        let rhs = literals::int_literal(&mut ctx, 1, sp());
        let _ = equality(&mut ctx, CmpOp::Eq, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "Bool == i32 must emit equality_incompatible"
        );
    }
}
