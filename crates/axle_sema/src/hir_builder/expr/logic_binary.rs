//! Short-circuit logical operators: `&& ||`.
//!
//! Audit §3.2 — kept separate from `BitBinary` because codegen must
//! emit a branching pattern, not a bitwise op.

use super::super::ctx::SemaCtx;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, LogicOp};

pub fn check(
    ctx: &mut SemaCtx,
    op: LogicOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Bool,
        HirExprKind::LogicBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        },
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
    fn and_returns_bool() {
        let mut ctx = SemaCtx::new();
        let lhs = literals::bool_literal(&mut ctx, true, sp());
        let rhs = literals::bool_literal(&mut ctx, false, sp());
        let e = check(&mut ctx, LogicOp::And, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert!(matches!(
            e.kind,
            HirExprKind::LogicBinary {
                op: LogicOp::And,
                ..
            }
        ));
    }
}
