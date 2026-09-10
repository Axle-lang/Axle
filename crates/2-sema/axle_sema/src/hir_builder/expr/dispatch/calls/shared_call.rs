//! `Shared::wrap(x)` / `Shared::try_unwrap(s)` / `Shared::downgrade(s)`
//! lowering — the `Shared` half of the `Shared` / `Weak` transition
//! intrinsics. Split out of `method` to keep that file under the size
//! cap; the `Weak::*` half lives in `weak_call`.

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::PointerNullability;
use axle_hir::{HirExpr, HirExprKind, HirType};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;

/// Compiler-intrinsic dispatch for `Shared::wrap(x)` and
/// `Shared::try_unwrap(s)`. Both move ownership across the `own
/// ↔ Shared<T>` boundary. Returns `Some(expr)` when the
/// (method, args) shape matches ; `None` when sema should fall
/// through to the regular static-method path (no `Shared` class
/// exists in the user table today, so a `None` would surface as
/// a `method_not_found` diagnostic — letting that happen rather
/// than recognising a bogus shape silently).
pub(super) fn shared_transition_call(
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
            // The wrapped payload's element type is the operand's
            // type — sema validates that the operand is actually
            // `own T` (i.e. `HeapOwned(T)`) further down the
            // ownership walker. The result type is `Shared<T>` =
            // `HeapShared(T)`.
            let elem_ty = match &inner.ty {
                HirType::HeapOwned(inner_ty) => (**inner_ty).clone(),
                // The walker will surface a typed diagnostic ; for
                // the HIR we still produce a Shared<T> wrapper
                // around the operand's surface type so downstream
                // typechecks see a coherent shape.
                other => other.clone(),
            };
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
            let owned_ty = match &inner.ty {
                HirType::HeapShared(inner_ty) => (**inner_ty).clone(),
                other => other.clone(),
            };
            let result_ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(owned_ty))));
            Some(ctx.make_expr(
                span,
                result_ty,
                HirExprKind::TryUnwrapShared(Box::new(axle_hir::HirTryUnwrap {
                    nullability: PointerNullability::of_operand(&inner),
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
