//! `this` / `self` — receiver of the enclosing method.
//!
//! Audit §5.1 maps the AST's `This` directly to `HirExprKind::This`.
//! The expression type is the enclosing class's
//! `HeapOwned<User(id)>` — picked up from `ctx.current_class`, which
//! `function::convert_method` and `function::convert_constructor`
//! pin around the body walk.
//!
//! Audit D5 / BUG-SEMA-14: when used outside a class body we now
//! emit E0281 ("`this` used outside of a class method") and produce
//! an `HirType::Error` placeholder so downstream checks short-circuit
//! instead of silently propagating an untyped value.

use super::super::ctx::SemaCtx;
use crate::error::{ErrorCode, SemanticError};
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

pub fn check(ctx: &mut SemaCtx, span: Span) -> HirExpr {
    let ty = match ctx.current_class {
        Some(class_id) => HirType::HeapOwned(Box::new(HirType::User(class_id))),
        None => {
            ctx.err(SemanticError::new(
                ErrorCode::E0001,
                "`this` used outside of a class method",
                span,
            ));
            HirType::Error
        }
    };
    ctx.make_expr(span, ty, HirExprKind::This)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    // Regression for BUG-SEMA-14 — `this` outside a class must error.
    #[test]
    fn this_outside_class_emits_diagnostic_and_error_type() {
        let mut ctx = SemaCtx::new();
        let e = check(&mut ctx, sp());
        assert!(matches!(e.kind, HirExprKind::This));
        assert_eq!(e.ty, HirType::Error);
        assert!(!ctx.errors.is_empty());
        assert!(ctx.errors[0].message.contains("this"));
    }

    #[test]
    fn this_inside_class_carries_heap_owned_user_type() {
        let mut ctx = SemaCtx::new();
        let class_id = axle_hir::TypeId::new(3);
        ctx.current_class = Some(class_id);
        let e = check(&mut ctx, sp());
        assert_eq!(
            e.ty,
            HirType::HeapOwned(Box::new(HirType::User(class_id)))
        );
    }
}
