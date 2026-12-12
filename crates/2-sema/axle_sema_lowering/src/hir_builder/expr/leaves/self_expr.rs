//! `self` — receiver of the enclosing method.
//!
//! Maps the AST's `SelfExpr` directly to `HirExprKind::SelfExpr`. The
//! expression type is the enclosing class's `HeapOwned<User(id)>`
//! — picked up from `ctx.fn_ctx.current_class`, which
//! `function::convert_method` and `function::convert_constructor`
//! pin around the body walk.
//!
//! Two shapes are rejected here with E0001, each typing the `SelfExpr`
//! node as `HirType::Error` (the `kind` stays `SelfExpr` — this is not a
//! `HirExprKind::Error` node). Downstream passes short-circuit on the
//! **type** `Error`, not on the kind, so they treat the value as
//! already-diagnosed instead of propagating an untyped receiver.
//!
//! 1. `self` outside a class body — no receiver exists at all.
//! 2. `self` inside a class function that declared **no receiver**. Axle
//!    spells the receiver explicitly (`fn area(self)`); written
//!    `fn area()`, the function is an associated function and
//!    `convert_method` injects no `self` parameter. Codegen would then
//!    reach `SelfExpr` with no `current_self` and abort with an internal
//!    error, so `current_self_param` — the same fact that decides the
//!    injection — gates the node here instead.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

pub(crate) fn check(ctx: &mut LowerCtx, span: Span) -> HirExpr {
    // A value-self receiver (a primitive impl-block body) has no class
    // `TypeId` and no object pointer: `self` is just the leading by-value
    // parameter, so it lowers to a `Param` read of the receiver type
    // rather than the object `SelfExpr` node codegen would try to dereference.
    if ctx.fn_ctx.current_class.is_none() {
        if let Some((param, ty)) = ctx.fn_ctx.current_value_self.clone() {
            return ctx.make_expr(span, ty, HirExprKind::Param(param));
        }
    }
    let ty = match ctx.fn_ctx.current_class {
        // A class-scoped function binds `self` only when it declared a
        // receiver; `current_self_param` is `Some` exactly then.
        Some(class_id) if ctx.fn_ctx.current_self_param.is_some() => {
            HirType::HeapOwned(Box::new(HirType::User(class_id)))
        }
        Some(_) => {
            ctx.err(SemanticError::self_in_receiverless_method(span));
            HirType::Error
        }
        None => {
            ctx.err(SemanticError::self_outside_class(span));
            HirType::Error
        }
    };
    ctx.make_expr(span, ty, HirExprKind::SelfExpr)
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{ParamId, TypeId};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    // Regression: `self` outside a class must error.
    #[test]
    fn self_outside_class_emits_diagnostic_and_error_type() {
        let mut ctx = LowerCtx::new();
        let e = check(&mut ctx, sp());
        assert!(matches!(e.kind, HirExprKind::SelfExpr));
        assert_eq!(e.ty, HirType::Error);
        assert!(!ctx.errors.is_empty());
        assert!(ctx.errors[0].message.contains("self"));
    }

    #[test]
    fn self_inside_class_carries_heap_owned_user_type() {
        let mut ctx = LowerCtx::new();
        let class_id = TypeId::new(3);
        ctx.fn_ctx.current_class = Some(class_id);
        ctx.fn_ctx.current_self_param = Some(ParamId::new(0));
        let e = check(&mut ctx, sp());
        assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::User(class_id))));
        assert!(ctx.errors.is_empty());
    }

    /// A class function that declared no receiver has no `self` to bind.
    /// Left un-diagnosed, the `SelfExpr` reaches codegen and aborts with
    /// an internal error.
    #[test]
    fn self_in_receiverless_method_emits_diagnostic_and_error_type() {
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.current_class = Some(TypeId::new(3));
        ctx.fn_ctx.current_self_param = None;
        let e = check(&mut ctx, sp());
        assert!(matches!(e.kind, HirExprKind::SelfExpr));
        assert_eq!(e.ty, HirType::Error);
        assert_eq!(ctx.errors.len(), 1);
        assert!(ctx.errors[0].hint.is_some(), "every diagnostic has a hint");
    }
}
