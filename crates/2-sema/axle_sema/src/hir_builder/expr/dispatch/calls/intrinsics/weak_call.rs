//! `Weak::upgrade(w)` lowering — the weak half of the `Shared` /
//! `Weak` transition intrinsics. Split out of `method` to keep that
//! file under the size cap; the `Shared::*` half stays there.

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;

/// `Weak::upgrade(w)` — recover a `Shared<T>` if the payload is still
/// alive, else `null`. The operand is a `Weak<T>` (`HeapWeak`); the
/// result is `Nullable<Shared<T>>`. Mirrors
/// `shared_call::shared_transition_call`.
pub(crate) fn weak_transition_call(
    ctx: &mut LowerCtx,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    match method {
        "upgrade" => {
            if args.len() != 1 {
                ctx.err(SemanticError::weak_upgrade_arity(args.len(), span));
                ctx.walk_args_for_errors(args);
                return Some(ctx.make_error(span, HirType::Unit));
            }
            let inner = convert_expression(ctx, &args[0]);
            let shared_ty = match &inner.ty {
                HirType::HeapWeak(inner_ty) => (**inner_ty).clone(),
                other => other.clone(),
            };
            let result_ty = HirType::Nullable(Box::new(HirType::HeapShared(Box::new(shared_ty))));
            Some(ctx.make_expr(span, result_ty, HirExprKind::UpgradeWeak(Box::new(inner))))
        }
        _ => None,
    }
}
