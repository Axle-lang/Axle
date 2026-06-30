//! `this` / `self` — receiver of the enclosing method.
//!
//! Maps the AST's `This` directly to `HirExprKind::This`. The
//! expression type is the enclosing class's `HeapOwned<User(id)>`
//! — picked up from `ctx.fn_ctx.current_class`, which
//! `function::convert_method` and `function::convert_constructor`
//! pin around the body walk.
//!
//! Used outside a class body: emit E0281 and type the `This` node as
//! `HirType::Error` (the `kind` stays `This` — this is not a
//! `HirExprKind::Error` node). Downstream passes short-circuit on the
//! **type** `Error`, not on the kind, so they treat the value as
//! already-diagnosed instead of propagating an untyped receiver.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

pub(crate) fn check(ctx: &mut LowerCtx, span: Span) -> HirExpr {
    // A value-self receiver (a primitive `impl Self` body) has no class
    // `TypeId` and no object pointer: `this` is just the leading by-value
    // parameter, so it lowers to a `Param` read of the receiver type
    // rather than the object `This` node codegen would try to dereference.
    if ctx.fn_ctx.current_class.is_none() {
        if let Some((param, ty)) = ctx.fn_ctx.current_value_self.clone() {
            return ctx.make_expr(span, ty, HirExprKind::Param(param));
        }
    }
    let ty = match ctx.fn_ctx.current_class {
        Some(class_id) => HirType::HeapOwned(Box::new(HirType::User(class_id))),
        None => {
            ctx.err(SemanticError::this_outside_class(span));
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

    // Regression: `this` outside a class must error.
    #[test]
    fn this_outside_class_emits_diagnostic_and_error_type() {
        let mut ctx = LowerCtx::new();
        let e = check(&mut ctx, sp());
        assert!(matches!(e.kind, HirExprKind::This));
        assert_eq!(e.ty, HirType::Error);
        assert!(!ctx.errors.is_empty());
        assert!(ctx.errors[0].message.contains("this"));
    }

    #[test]
    fn this_inside_class_carries_heap_owned_user_type() {
        let mut ctx = LowerCtx::new();
        let class_id = axle_hir::TypeId::new(3);
        ctx.fn_ctx.current_class = Some(class_id);
        let e = check(&mut ctx, sp());
        assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::User(class_id))));
    }
}
