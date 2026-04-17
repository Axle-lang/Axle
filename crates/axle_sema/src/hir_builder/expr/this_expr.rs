//! `this` / `self` — receiver of the enclosing method.
//!
//! Audit §5.1 maps the AST's `This` directly to `HirExprKind::This`.
//! The operand type should be the enclosing class's `HirType::User`;
//! for now we emit `HirType::Unit` as a placeholder because the
//! method-context stack isn't wired yet (lands with P.8 when
//! HirFunction assembly starts walking methods). The HIR variant
//! itself is final — only the type refinement is deferred.

use super::super::ctx::SemaCtx;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

pub fn check(ctx: &mut SemaCtx, span: Span) -> HirExpr {
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::Unit,
        HirExprKind::This,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn this_produces_this_variant() {
        let mut ctx = SemaCtx::new();
        let e = check(&mut ctx, sp());
        assert!(matches!(e.kind, HirExprKind::This));
        assert_eq!(e.ty, HirType::Unit);
    }
}
