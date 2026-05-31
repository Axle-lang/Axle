//! Pointer single-operand expressions:
//! `&x`, `*p`, plus the compiler-inserted `RefcountInc` /
//! `RefcountDec` wrappers.
//!
//! All of these recurse on a single operand and emit the matching
//! HIR variant. Their HIR types are derived structurally:
//!
//! - `&x` → `HeapOwned(inner)` (MVP; later refined to HeapShared /
//!   ArenaRef / Borrow by escape analysis).
//! - `*p` → the pointee type peeled one level.
//! - refcount ops preserve the operand type.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

pub(crate) fn address_of(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    let ty = HirType::HeapOwned(Box::new(inner.ty.clone()));
    ctx.make_expr(span, ty, HirExprKind::AddrOf(Box::new(inner)))
}

pub(crate) fn dereference(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    // A non-pointer operand must diagnose rather than silently
    // re-using the operand type. Skip when the operand has already
    // errored upstream.
    let ty = match inner.ty.peel_pointer() {
        Some(inner_ty) => inner_ty.clone(),
        None => {
            if !matches!(inner.ty, HirType::Unit | HirType::Error) {
                let inner_p = ctx.pretty_type(&inner.ty);
                ctx.err(SemanticError::deref_non_pointer(&inner_p, span));
            }
            HirType::Error
        }
    };
    ctx.make_expr(span, ty, HirExprKind::Deref(Box::new(inner)))
}

pub(crate) fn refcount_inc(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    // Refcount ops require HeapShared<T> (the refcount header lives
    // on the shared-alloc side only).
    check_heap_shared(ctx, &inner.ty, span);
    let ty = inner.ty.clone();
    let class_id = ty.peel_class_id();
    ctx.make_expr(
        span,
        ty,
        HirExprKind::RefcountInc {
            class_id,
            inner: Box::new(inner),
        },
    )
}

pub(crate) fn refcount_dec(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    check_heap_shared(ctx, &inner.ty, span);
    let ty = inner.ty.clone();
    let class_id = ty.peel_class_id();
    ctx.make_expr(
        span,
        ty,
        HirExprKind::RefcountDec {
            class_id,
            inner: Box::new(inner),
        },
    )
}

fn check_heap_shared(ctx: &mut LowerCtx, ty: &HirType, span: Span) {
    if matches!(ty, HirType::HeapShared(_) | HirType::Unit | HirType::Error) {
        return;
    }
    let ty_p = ctx.pretty_type(ty);
    ctx.err(SemanticError::refcount_non_shared(&ty_p, span));
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn address_of_i32_is_heap_owned_i32() {
        let mut ctx = LowerCtx::new();
        let e = address_of(&mut ctx, &int(1), sp());
        assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::I32)));
    }

    #[test]
    fn dereference_peels_one_level() {
        let mut ctx = LowerCtx::new();
        let addr = address_of(&mut ctx, &int(1), sp());
        let peeled = addr.ty.peel_pointer().cloned().unwrap();
        let e = ctx.make_expr(sp(), peeled, HirExprKind::Deref(Box::new(addr)));
        assert_eq!(e.ty, HirType::I32);
    }

    // Regression: `*42` must diagnose rather than propagate the
    // integer type.
    #[test]
    fn dereference_non_pointer_errors() {
        let mut ctx = LowerCtx::new();
        let e = dereference(&mut ctx, &int(42), sp());
        assert_eq!(e.ty, HirType::Error);
        assert!(!ctx.errors.is_empty());
    }

    // Regression: refcount ops require HeapShared.
    #[test]
    fn refcount_on_int_errors() {
        let mut ctx = LowerCtx::new();
        let _ = refcount_inc(&mut ctx, &int(0), sp());
        assert!(!ctx.errors.is_empty());
    }
}
