//! Pointer and concurrency single-operand expressions:
//! `&x`, `*p`, `spawn f`, plus the compiler-inserted
//! `RefcountInc` / `RefcountDec` wrappers.
//!
//! All of these recurse on a single operand and emit the matching
//! HIR variant. Their HIR types are derived structurally:
//!
//! - `&x`     → `HeapOwned(inner)` (MVP; pass 5 refines to HeapShared /
//!              ArenaRef / Borrow as needed).
//! - `*p`     → the pointee type peeled one level.
//! - `spawn e`→ `Future(inner)`.
//! - refcount ops preserve the operand type.

use super::super::ctx::SemaCtx;
use super::convert_expression;
use crate::error::SemanticError;
use axle_ast::Expression as AstExpression;
use axle_ast::ExpressionKind as AstKind;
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
                ctx.err(SemanticError::type_mismatch(
                    format!(
                        "Cannot dereference non-pointer type {}",
                        ctx.pretty_type(&inner.ty)
                    ),
                    span,
                ));
            }
            HirType::Error
        }
    };
    ctx.make_expr(span, ty, HirExprKind::Deref(Box::new(inner)))
}

pub fn spawn(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    // Audit D5 / BUG-SEMA-10: `spawn e` only makes sense when `e` is
    // a function call — `spawn 42` has no thread target. Diagnose
    // eagerly here rather than letting codegen's `concurrency.rs`
    // surface a later `Unsupported`.
    if !matches!(operand.kind, AstKind::FunctionCall { .. } | AstKind::MethodCall { .. }) {
        ctx.err(SemanticError::type_mismatch(
            "`spawn` requires a function or method call expression",
            span,
        ));
    }
    let inner = convert_expression(ctx, operand);
    let ty = HirType::Future(Box::new(inner.ty.clone()));
    ctx.make_expr(span, ty, HirExprKind::Spawn(Box::new(inner)))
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
    ctx.err(SemanticError::type_mismatch(
        format!(
            "Refcount operations require a `shared<T>` (HeapShared) operand, got {}",
            ctx.pretty_type(ty)
        ),
        span,
    ));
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

    // Regression for BUG-SEMA-10 — `spawn 42` must diagnose.
    #[test]
    fn spawn_non_call_errors() {
        let mut ctx = SemaCtx::new();
        let _ = spawn(&mut ctx, &int(42), sp());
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
