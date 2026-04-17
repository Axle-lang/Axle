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
use axle_ast::Expression as AstExpression;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

pub fn address_of(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    let ty = HirType::HeapOwned(Box::new(inner.ty.clone()));
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::AddrOf(Box::new(inner)),
    )
}

pub fn dereference(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    let ty = peel_pointer(&inner.ty);
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::Deref(Box::new(inner)),
    )
}

pub fn spawn(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    let ty = HirType::Future(Box::new(inner.ty.clone()));
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::Spawn(Box::new(inner)),
    )
}

pub fn refcount_inc(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    let ty = inner.ty.clone();
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::RefcountInc(Box::new(inner)),
    )
}

pub fn refcount_dec(ctx: &mut SemaCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    let ty = inner.ty.clone();
    HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ty,
        HirExprKind::RefcountDec(Box::new(inner)),
    )
}

/// Peel one level of pointer wrapping. Keeps the type unchanged
/// when the operand isn't a known pointer shape — a later pass can
/// push a diagnostic.
fn peel_pointer(ty: &HirType) -> HirType {
    match ty {
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::ArenaRef(inner, _)
        | HirType::Borrow(inner) => (**inner).clone(),
        other => other.clone(),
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
        // &1 then *(&1)
        let addr = address_of(&mut ctx, &int(1), sp());
        let inner_ty = addr.ty.clone();
        let e = HirExpr::new(
            ctx.alloc_hir_node_id(),
            sp(),
            peel_pointer(&inner_ty),
            HirExprKind::Deref(Box::new(addr)),
        );
        assert_eq!(e.ty, HirType::I32);
    }

    #[test]
    fn spawn_wraps_in_future() {
        let mut ctx = SemaCtx::new();
        let e = spawn(&mut ctx, &int(0), sp());
        assert_eq!(e.ty, HirType::Future(Box::new(HirType::I32)));
    }

    #[test]
    fn refcount_ops_preserve_type() {
        let mut ctx = SemaCtx::new();
        let inc = refcount_inc(&mut ctx, &int(0), sp());
        let dec = refcount_dec(&mut ctx, &int(0), sp());
        assert_eq!(inc.ty, HirType::I32);
        assert_eq!(dec.ty, HirType::I32);
    }
}
