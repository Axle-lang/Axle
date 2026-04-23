//! Pointer single-operand expressions:
//! `&x`, `*p`, plus the compiler-inserted `RefcountInc` /
//! `RefcountDec` wrappers.
//!
//! All of these recurse on a single operand and emit the matching
//! HIR variant. Their HIR types are derived structurally:
//!
//! - `&x` → `HeapOwned(inner)` (MVP; pass 5 refines to HeapShared /
//!          ArenaRef / Borrow as needed).
//! - `*p` → the pointee type peeled one level.
//! - refcount ops preserve the operand type.
//!
//! Coherence P-05 / F-05 moved `spawn` to `access.rs` so it lives
//! next to its `await_expr` sibling; this file now covers only
//! genuine pointer / memory operations.

use super::super::ctx::SemaCtx;
use super::convert_expression;
use crate::error::SemanticError;
use axle_ast::Expression as AstExpression;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

pub fn address_of(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    let ty = HirType::HeapOwned(Box::new(inner.ty.clone()));
    ctx.make_expr(span, ty, HirExprKind::AddrOf(Box::new(inner)))
}

pub fn dereference(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    // Audit D5 / BUG-SEMA-09: a non-pointer operand must diagnose
    // rather than silently re-using the operand type. Skip when the
    // operand has already errored upstream.
    let ty = match peel_pointer_strict(&inner.ty) {
        Some(inner_ty) => inner_ty,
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

pub fn refcount_inc(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    // Audit D5 / BUG-SEMA-16: refcount ops require HeapShared<T>
    // (the refcount header lives on the shared-alloc side only).
    check_heap_shared(ctx, &inner.ty, span);
    let ty = inner.ty.clone();
    ctx.make_expr(span, ty, HirExprKind::RefcountInc(Box::new(inner)))
}

pub fn refcount_dec(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    check_heap_shared(ctx, &inner.ty, span);
    let ty = inner.ty.clone();
    ctx.make_expr(span, ty, HirExprKind::RefcountDec(Box::new(inner)))
}

fn check_heap_shared(ctx: &mut SemaCtx, ty: &HirType, span: Span) {
    if matches!(
        ty,
        HirType::HeapShared(_) | HirType::Unit | HirType::Error
    ) {
        return;
    }
    let ty_p = ctx.pretty_type(ty);
    ctx.err(SemanticError::refcount_non_shared(&ty_p, span));
}

/// Peel one level of pointer wrapping. `None` when the operand isn't
/// a known pointer shape — the caller decides whether to diagnose.
fn peel_pointer_strict(ty: &HirType) -> Option<HirType> {
    match ty {
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::ArenaRef(inner, _)
        | HirType::Borrow(inner) => Some((**inner).clone()),
        _ => None,
    }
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
        let mut ctx = SemaCtx::new();
        let e = address_of(&mut ctx, &int(1), sp());
        assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::I32)));
    }

    #[test]
    fn dereference_peels_one_level() {
        let mut ctx = SemaCtx::new();
        let addr = address_of(&mut ctx, &int(1), sp());
        let peeled = peel_pointer_strict(&addr.ty).unwrap();
        let e = ctx.make_expr(sp(), peeled, HirExprKind::Deref(Box::new(addr)));
        assert_eq!(e.ty, HirType::I32);
    }

    // Regression for BUG-SEMA-09 — `*42` must diagnose, not silently
    // propagate the integer type.
    #[test]
    fn dereference_non_pointer_errors() {
        let mut ctx = SemaCtx::new();
        let e = dereference(&mut ctx, &int(42), sp());
        assert_eq!(e.ty, HirType::Error);
        assert!(!ctx.errors.is_empty());
    }

    // Regression for BUG-SEMA-16 — refcount ops require HeapShared.
    #[test]
    fn refcount_on_int_errors() {
        let mut ctx = SemaCtx::new();
        let _ = refcount_inc(&mut ctx, &int(0), sp());
        assert!(!ctx.errors.is_empty());
    }
}
