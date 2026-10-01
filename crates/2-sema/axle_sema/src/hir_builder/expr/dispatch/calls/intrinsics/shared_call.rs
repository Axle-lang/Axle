//! `Shared::wrap(x)` / `Shared::try_unwrap(s)` / `Shared::downgrade(s)`
//! lowering — the `Shared` half of the `Shared` / `Weak` transition
//! intrinsics. Split out of `method` to keep that file under the size
//! cap; the `Weak::*` half lives in `weak_call`.

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, PointerNullability};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::mem::shared_array;

/// Compiler-intrinsic dispatch for `Shared::wrap(x)` and
/// `Shared::try_unwrap(s)`. On a class payload both move ownership across the
/// `own ↔ Shared<T>` boundary; `Shared::wrap(malloc<T>(n))` is no transition
/// but the allocation itself, typed as the handle ([`share_array_allocation`]).
/// Returns `Some(expr)` when the (method, args) shape matches; `None` when sema
/// should fall through to the regular static-method path — no user `Shared`
/// class exists, so a `None` surfaces as a `method_not_found` diagnostic rather
/// than a bogus shape recognised silently.
pub(crate) fn shared_transition_call(
    ctx: &mut LowerCtx,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    match method {
        "wrap" => {
            if args.len() != 1 {
                ctx.err(SemanticError::shared_wrap_arity(args.len(), span));
                ctx.walk_args_for_errors(args);
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let inner = convert_expression(ctx, &args[0]);
            if inner.ty.is_dynamic_array() {
                return Some(share_array_allocation(ctx, inner, span));
            }
            // The wrapped payload's element type is the operand's
            // type. The result type is `Shared<T>` = `HeapShared(T)`.
            let elem_ty = match &inner.ty {
                HirType::HeapOwned(inner_ty) => (**inner_ty).clone(),
                other => other.clone(),
            };
            // A handle class is an `i64` registry index, not an address: its
            // methods would be handed the shared block for the index they read.
            if let HirType::User(id) = &elem_ty {
                if ctx.program.stdlib_handle_classes.contains(id) {
                    let name = ctx.pretty_type(&elem_ty);
                    ctx.err(SemanticError::shared_wrap_handle_class(&name, span));
                    return Some(ctx.make_error(span, HirType::Unit));
                }
            }
            // The transition copies an object's fields behind a refcount
            // header, so a payload with no class beneath the pointer wrappers
            // is refused here rather than at codegen. `Error` is the
            // post-error placeholder upstream; skip the redundant message.
            if !matches!(elem_ty, HirType::Error) && elem_ty.peel_class_id().is_none() {
                let found = ctx.pretty_type(&elem_ty);
                ctx.err(SemanticError::shared_transition_non_class(
                    "wrap", &found, span,
                ));
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let result_ty = HirType::HeapShared(Box::new(elem_ty));
            Some(ctx.make_expr(span, result_ty, HirExprKind::ShareOwned(Box::new(inner))))
        }
        "try_unwrap" => {
            if args.len() != 1 {
                ctx.err(SemanticError::shared_try_unwrap_arity(args.len(), span));
                ctx.walk_args_for_errors(args);
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let inner = convert_expression(ctx, &args[0]);
            if matches!(&inner.ty, HirType::HeapShared(payload) if payload.is_dynamic_array()) {
                ctx.err(SemanticError::shared_array_try_unwrap(span));
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let owned_ty = match &inner.ty {
                HirType::HeapShared(inner_ty) => (**inner_ty).clone(),
                other => other.clone(),
            };
            // Same refusal as `wrap`, on the payload the recovery would copy
            // out of the shared block.
            if !matches!(owned_ty, HirType::Error) && owned_ty.peel_class_id().is_none() {
                let found = ctx.pretty_type(&owned_ty);
                ctx.err(SemanticError::shared_transition_non_class(
                    "try_unwrap",
                    &found,
                    span,
                ));
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let result_ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(owned_ty))));
            Some(ctx.make_expr(
                span,
                result_ty,
                HirExprKind::TryUnwrapShared(Box::new(axle_hir::HirTryUnwrap {
                    // Lowered before `local_nullability` has proved any
                    // binding, so a bare local reads as `MaybeNull`.
                    nullability: PointerNullability::of_operand_with(&inner, |_| None),
                    inner: Box::new(inner),
                })),
            ))
        }
        "downgrade" => {
            if args.len() != 1 {
                ctx.err(SemanticError::shared_downgrade_arity(args.len(), span));
                ctx.walk_args_for_errors(args);
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let inner = convert_expression(ctx, &args[0]);
            // `Shared.downgrade(s)` — operand is `Shared<T>`
            // (`HeapShared`); the result is `Weak<T>` (`HeapWeak`),
            // aliasing the same refcount block. `s` stays live.
            let elem_ty = match &inner.ty {
                HirType::HeapShared(inner_ty) => (**inner_ty).clone(),
                other => other.clone(),
            };
            let result_ty = HirType::HeapWeak(Box::new(elem_ty));
            Some(ctx.make_expr(span, result_ty, HirExprKind::Downgrade(Box::new(inner))))
        }
        _ => None,
    }
}

/// `Shared::wrap(malloc<T>(n))` — the allocation itself, typed as the shared
/// handle, which `alloc_routing` then places in the shared tier.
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
        return ctx.make_error(span, HirType::Unit);
    }
    if shared_array::element_over_aligned(&ctx.program, &elem) {
        let rendered = ctx.pretty_type(&elem);
        ctx.err(SemanticError::shared_array_element_over_aligned(
            &rendered, span,
        ));
        return ctx.make_error(span, HirType::Unit);
    }
    if !matches!(inner.kind, HirExprKind::MallocArray(_)) {
        ctx.err(SemanticError::shared_array_not_allocated_here(span));
        return ctx.make_error(span, HirType::Unit);
    }
    inner.ty = HirType::HeapShared(Box::new(inner.ty));
    inner
}
