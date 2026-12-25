//! The `Shared` half of the ownership verbs: `share x`, `unshare s` and
//! `downgrade s`.
//!
//! Each lowers an already-parsed operand to the HIR node its transition names
//! (`ShareOwned`, `TryUnwrapShared`, `Downgrade`); the operand checks — the tier
//! the operand sits in, a class payload, a handle class, an array born shared —
//! live here, once.
//! The `Weak` half is [`weak_call`](super::weak_call); the verbs themselves are
//! chosen in `hir_builder::expr::mem::ownership_verbs`.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::{HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::mem::shared_array;

/// `share operand` of a value that already exists: an owned object moves into a
/// counted block and the source is consumed. An array operand is no transition
/// but the allocation itself, typed as the handle ([`share_array_allocation`]).
pub(crate) fn share(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    if inner.ty.is_dynamic_array() {
        return share_array_allocation(ctx, inner, span);
    }
    if inner.ty.is_strong_refcounted() || inner.ty.is_weak_handle() {
        return refuse_operand_tier(ctx, "share", "an owned object", &inner.ty, span);
    }
    // The payload's element type is the operand's type; the result is
    // `Shared<T>` = `HeapShared(T)`.
    let elem_ty = match &inner.ty {
        HirType::HeapOwned(inner_ty) => (**inner_ty).clone(),
        other => other.clone(),
    };
    // A handle class is an `i64` registry index, not an address: its methods
    // would be handed the shared block for the index they read.
    if let HirType::User(id) = &elem_ty {
        if ctx.program.stdlib_handle_classes.contains(id) {
            let name = ctx.pretty_type(&elem_ty);
            ctx.err(SemanticError::shared_wrap_handle_class(&name, span));
            return ctx.make_error(span, HirType::Error);
        }
    }
    // The transition copies an object's fields behind a refcount header, so a
    // payload with no class beneath the pointer wrappers is refused here rather
    // than at codegen. `Error` is the post-error placeholder upstream.
    if !matches!(elem_ty, HirType::Error) && elem_ty.peel_class_id().is_none() {
        let found = ctx.pretty_type(&elem_ty);
        ctx.err(SemanticError::shared_transition_non_class(
            "share", &found, span,
        ));
        return ctx.make_error(span, HirType::Error);
    }
    let result_ty = HirType::HeapShared(Box::new(elem_ty));
    ctx.make_expr(span, result_ty, HirExprKind::ShareOwned(Box::new(inner)))
}

/// `unshare operand` — sole ownership of a `Shared<T>` back, `T | null`, and the
/// handle is consumed whichever way it goes.
pub(crate) fn unshare(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    if matches!(&inner.ty, HirType::HeapShared(payload) if payload.is_dynamic_array()) {
        ctx.err(SemanticError::shared_array_try_unwrap(span));
        return ctx.make_error(span, HirType::Error);
    }
    if !matches!(inner.ty, HirType::Error) && !inner.ty.is_strong_refcounted() {
        return refuse_operand_tier(ctx, "unshare", "a `Shared<T>`", &inner.ty, span);
    }
    let owned_ty = match inner.ty.peel_nullable() {
        HirType::HeapShared(inner_ty) => (**inner_ty).clone(),
        other => other.clone(),
    };
    // Same refusal as `share`, on the payload the recovery would copy out of the
    // shared block.
    if !matches!(owned_ty, HirType::Error) && owned_ty.peel_class_id().is_none() {
        let found = ctx.pretty_type(&owned_ty);
        ctx.err(SemanticError::shared_transition_non_class(
            "unshare", &found, span,
        ));
        return ctx.make_error(span, HirType::Error);
    }
    let result_ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(owned_ty))));
    ctx.make_expr(
        span,
        result_ty,
        HirExprKind::TryUnwrapShared(Box::new(axle_hir::expr::HirTryUnwrap {
            // Lowered before `local_nullability` has proved any binding, so a
            // bare local reads as `MaybeNull`.
            nullability: inner.operand_nullability_with(|_| None),
            inner: Box::new(inner),
        })),
    )
}

/// `downgrade operand` — a `Weak<T>` (`HeapWeak`) aliasing the same refcount
/// block as the `Shared<T>` operand, which stays live.
pub(crate) fn downgrade(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let inner = convert_expression(ctx, operand);
    if !matches!(inner.ty, HirType::Error) && !inner.ty.is_strong_refcounted() {
        return refuse_operand_tier(ctx, "downgrade", "a `Shared<T>`", &inner.ty, span);
    }
    let elem_ty = match inner.ty.peel_nullable() {
        HirType::HeapShared(inner_ty) => (**inner_ty).clone(),
        other => other.clone(),
    };
    let result_ty = HirType::HeapWeak(Box::new(elem_ty));
    ctx.make_expr(span, result_ty, HirExprKind::Downgrade(Box::new(inner)))
}

/// Refuse a verb whose operand sits in the wrong ownership tier, which the
/// transition would otherwise carry out on memory that is not shaped for it.
pub(super) fn refuse_operand_tier(
    ctx: &mut LowerCtx,
    verb: &str,
    takes: &str,
    found: &HirType,
    span: Span,
) -> HirExpr {
    let rendered = ctx.pretty_type(found);
    ctx.err(SemanticError::ownership_verb_wrong_tier(
        verb, &rendered, takes, span,
    ));
    ctx.make_error(span, HirType::Error)
}

/// `share new T[n]` — the allocation itself, typed as the shared handle, which
/// `alloc_routing` then places in the shared tier.
///
/// Only an allocation written inside the call can be shared this way: the
/// array's block must come from the shared allocator for the count to sit in
/// front of it, and an array allocated elsewhere belongs to a tier with its
/// own deallocator. Its elements must own nothing, since the last owner frees
/// the buffer and nothing inside it.
fn share_array_allocation(ctx: &mut LowerCtx, mut inner: HirExpr, span: Span) -> HirExpr {
    let elem = inner.ty.peel_indexable().cloned().unwrap_or(HirType::Error);
    if !(elem.is_value_primitive() || ctx.program.is_inert_value_ty(&elem)) {
        let rendered = ctx.pretty_type(&elem);
        ctx.err(SemanticError::shared_array_element_owns(&rendered, span));
        return ctx.make_error(span, HirType::Error);
    }
    if shared_array::element_over_aligned(&ctx.program, &elem) {
        let rendered = ctx.pretty_type(&elem);
        ctx.err(SemanticError::shared_array_element_over_aligned(
            &rendered, span,
        ));
        return ctx.make_error(span, HirType::Error);
    }
    if !matches!(inner.kind, HirExprKind::NewArray(_)) {
        ctx.err(SemanticError::shared_array_not_allocated_here(span));
        return ctx.make_error(span, HirType::Error);
    }
    inner.ty = HirType::HeapShared(Box::new(inner.ty));
    inner
}
