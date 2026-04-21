//! Arithmetic binary operators: `+ - * / %`.
//!
//! Audit §5.1 — sema has already classified the operands as
//! numeric before dispatching here. MVP typing: the result carries
//! the left operand's type (no widening yet). Proper widening
//! rules land when the expression-type environment is fleshed out.

use super::super::ctx::SemaCtx;
use crate::error::SemanticError;
use axle_common::Span;
use axle_hir::{ArithOp, HirArithBinary, HirExpr, HirExprKind, HirType};

pub fn check(
    ctx: &mut SemaCtx,
    op: ArithOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    // Reject the obvious primitive mismatches that the AST path
    // used to catch (`"str" * 2`, `10 - "5"`, etc.). String+anything
    // goes through StringConcat, not ArithBinary, so if a non-
    // numeric lands here it's a real error. Ported from
    // pass2_resolution::expr_binary_arith.
    if !is_numeric_or_deferred(&lhs.ty) || !is_numeric_or_deferred(&rhs.ty) {
        ctx.err(SemanticError::type_mismatch(
            format!(
                "Arithmetic operator requires numeric operands, got {:?} and {:?}",
                lhs.ty, rhs.ty
            ),
            span,
        ));
    }
    let ty = lhs.ty.clone();
    ctx.make_expr(span, ty, HirExprKind::ArithBinary(HirArithBinary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
    }))
}

/// Accept numeric types and known placeholders so we don't
/// double-fire on earlier errors. `Unit` is treated as "this
/// expression already produced a diagnostic" — skip.
fn is_numeric_or_deferred(ty: &HirType) -> bool {
    ty.is_numeric() || matches!(ty, HirType::Unit)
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
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                ..
            })
        ));
    }
}
