//! Arithmetic binary operators: `+ - * / %`.
//!
//! Audit §5.1 — sema has already classified the operands as
//! numeric before dispatching here. MVP typing: the result carries
//! the left operand's type (no widening yet). Proper widening
//! rules land when the expression-type environment is fleshed out.

use super::super::ctx::SemaCtx;
use axle_common::Span;
use axle_hir::{ArithOp, HirExpr, HirExprKind};

pub fn check(
    ctx: &mut SemaCtx,
    op: ArithOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    let ty = lhs.ty.clone();
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::ArithBinary {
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
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn add_i32_preserves_i32() {
        let mut ctx = SemaCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::int_literal(&mut ctx, 2, sp());
        let e = check(&mut ctx, ArithOp::Add, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(
            e.kind,
            HirExprKind::ArithBinary {
                op: ArithOp::Add,
                ..
            }
        ));
    }
}
