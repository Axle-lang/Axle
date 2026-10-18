//! `return;` / `return expr;` — converts the optional expression, else emits a
//! bare `HirStmtKind::Return(None)`. Return-type compatibility against the
//! enclosing signature is checked in a later pass, since this caller does not
//! track enclosing-function state.

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirStmt, HirStmtKind, HirType};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::into_slot::{self, SlotKind};
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::expr::thin_fn::{self, Adoption};

pub(crate) fn check(ctx: &mut LowerCtx, value: Option<&AstExpression>, span: Span) -> HirStmt {
    let ret_ty = ctx.fn_ctx.current_return_type.clone();
    // A returned value meets the declared return type as an initialiser meets
    // its slot, so the same door lowers it — against a **place**, the return
    // slot being storage this function does not own.
    let mut hir =
        value.map(|e| into_slot::lower_into_slot(ctx, e, ret_ty.as_ref(), SlotKind::Place));
    // Primitive→trait coercion: a primitive `return` value flowing
    // into a trait-typed return slot is boxed so it carries the `__type_id`
    // RTTI header trait dispatch needs. The declared return type is pinned by
    // `HirFunctionBuilder::build`; the late return-type check is box-aware.
    if let (Some(ret_expr), Some(ret_ty)) = (hir.as_mut(), ret_ty) {
        // A named function returned into a thin `extern "C"` slot takes that
        // shape, as at the other three boundaries — a declaration, a call
        // argument, a store. The two types differ by exactly the ABI, so without
        // this the late return check reports a mismatch rather than the reason a
        // degradation was refused. A refusal has already pushed the reason and
        // the node keeps its fat type: marking it `Error` stops the late check
        // from stacking a second, vaguer diagnostic on the same span.
        match thin_fn::adopt_thin_fn_type(ctx, ret_expr, &ret_ty) {
            Adoption::Adopted => {}
            Adoption::Refused => {
                ret_expr.ty = HirType::Error;
            }
            Adoption::NotApplicable => {
                calls::try_box_coercion(ctx, ret_expr, &ret_ty);
            }
        }
    }
    HirStmt::new(HirStmtKind::Return(hir), span)
}

#[cfg(test)]
mod tests {
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::NodeId;
    use axle_hir::HirExprKind;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn return_with_value() {
        let mut ctx = LowerCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(3), sp(), NodeId::new(0));
        let stmt = check(&mut ctx, Some(&v), sp());
        let HirStmtKind::Return(Some(e)) = stmt.kind else {
            panic!();
        };
        assert!(matches!(e.kind, HirExprKind::IntLiteral(3)));
    }

    #[test]
    fn bare_return() {
        let mut ctx = LowerCtx::new();
        let stmt = check(&mut ctx, None, sp());
        assert!(matches!(stmt.kind, HirStmtKind::Return(None)));
    }

    /// An operand that fails to lower (here, an undefined identifier)
    /// produces a `HirExpr::Error` sub-expression. `return` must still
    /// wrap it as `Return(Some(_))` without panicking, so the one
    /// compile surfaces the underlying diagnostic rather than aborting.
    #[test]
    fn return_of_error_expr_yields_return_some_without_panic() {
        let mut ctx = LowerCtx::new();
        let undefined = Expression::new(
            ExpressionKind::Identifier("nope".into()),
            sp(),
            NodeId::new(0),
        );
        let stmt = check(&mut ctx, Some(&undefined), sp());
        let HirStmtKind::Return(Some(e)) = stmt.kind else {
            panic!("expected Return(Some(_)) even for an error operand");
        };
        assert!(matches!(e.kind, HirExprKind::Error));
        assert!(
            !ctx.errors.is_empty(),
            "an undefined identifier must record a diagnostic"
        );
    }
}
