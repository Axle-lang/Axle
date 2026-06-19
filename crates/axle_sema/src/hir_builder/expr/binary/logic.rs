//! Short-circuit logical operators: `&& ||`.
//!
//! Kept separate from `BitBinary` because codegen must emit a
//! branching pattern, not a bitwise op.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirLogicBinary, HirType, LogicOp};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: LogicOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    // Both operands of `&&` / `||` must be bool — short-circuit lowering
    // assumes a bool condition on each side.
    if !matches!(lhs.ty, HirType::Bool) {
        let found = ctx.pretty_type(&lhs.ty);
        ctx.err(SemanticError::logic_non_bool("left", &found, lhs.span));
    }
    if !matches!(rhs.ty, HirType::Bool) {
        let found = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::logic_non_bool("right", &found, rhs.span));
    }
    ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::LogicBinary(HirLogicBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_builder::expr::leaves::literals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn and_returns_bool() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::bool_literal(&mut ctx, true, sp());
        let rhs = literals::bool_literal(&mut ctx, false, sp());
        let e = check(&mut ctx, LogicOp::And, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert!(matches!(
            e.kind,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                ..
            })
        ));
    }
}
