//! Control-flow expressions: block / ternary / async block /
//! match / lambda. The match + lambda lowerings live in
//! dedicated sub-modules below ; the block / ternary /
//! async-block triple stays inline because all three share the
//! `HirConditional` / block-expression machinery.
//!
//! Both `c ? a : b` and a value-position `if` lower here to
//! `HirExprKind::Ternary`; there is no expression-level `If` variant.
//! Every conditional value is a `Ternary`, so each downstream walker
//! handles one shape, not two.

pub mod catch_expr;
pub mod lambda;
mod lambda_capture;
pub mod match_expr;
pub mod match_type;

use axle_ast::statement::Block as AstBlock;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::build::NodeBuilder;
use axle_hir::{HirConditional, HirExpr, HirExprKind, HirType};

use super::{binary, convert_expression};
use crate::assignability::{join_branch_types, AssignContext};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::wrap_implicit_widening;
use crate::hir_builder::stmt::block;

pub(crate) fn block_expr(ctx: &mut LowerCtx, body: &AstBlock, span: Span) -> HirExpr {
    let hb = block::convert(ctx, body);
    // If the block lifted a trailing expression into `hb.result`,
    // the whole block-expression inherits that type. Empty /
    // statement-only blocks stay `Unit`.
    let ty = hb
        .result
        .as_ref()
        .map(|r| r.ty.clone())
        .unwrap_or(HirType::Unit);
    ctx.make_expr(span, ty, HirExprKind::Block(Box::new(hb)))
}

pub(crate) fn async_block(ctx: &mut LowerCtx, body: &AstBlock, span: Span) -> HirExpr {
    let hb = block::convert(ctx, body);
    // Type the handle on the block's actual result expression so
    // `async { 42 }` resolves to `Future<i32>`; statement-only blocks fall
    // back to `Future<Unit>`.
    let inner_ty = hb
        .result
        .as_ref()
        .map(|r| r.ty.clone())
        .unwrap_or(HirType::Unit);
    ctx.make_expr(
        span,
        HirType::Future(Box::new(inner_ty)),
        HirExprKind::AsyncBlock(Box::new(hb)),
    )
}

pub(crate) fn ternary(
    ctx: &mut LowerCtx,
    condition: &AstExpression,
    then_expr: &AstExpression,
    else_expr: &AstExpression,
    span: Span,
) -> HirExpr {
    let cond = convert_expression(ctx, condition);
    // The condition must be a bool, and both branches must produce
    // compatible types.
    if !matches!(cond.ty, HirType::Bool) {
        let found = ctx.pretty_type(&cond.ty);
        ctx.err(SemanticError::ternary_cond_not_bool(&found, cond.span));
    }
    let mut t = convert_expression(ctx, then_expr);
    let mut e = convert_expression(ctx, else_expr);
    // A constant branch takes the width of the typed one, as an operand does,
    // so `c ? 0.5 : x` with `x : f32` stays an `f32`.
    binary::adopt_literal_widths(&mut t, &mut e);
    // Two numeric branches meet on the type both reach without loss, so the
    // result never narrows either; every other pair keeps the flow rule, and the
    // then-arm's type stands.
    let ty = match (t.ty.is_numeric(), e.ty.is_numeric()) {
        (true, true) => join_branch_types(&t.ty, &e.ty),
        (false, _) | (_, false) => ctx
            .is_assignable_in(&t.ty, &e.ty, AssignContext::TernaryBranch)
            .then(|| t.ty.clone()),
    };
    let ty = match ty {
        Some(ty) => ty,
        None => {
            let then_ty = ctx.pretty_type(&t.ty);
            let else_ty = ctx.pretty_type(&e.ty);
            ctx.err(SemanticError::ternary_branch_mismatch(
                &then_ty, &else_ty, span,
            ));
            t.ty.clone()
        }
    };
    // Each arm is brought to the result type in the tree, so the two reach the
    // join at one width without the emitter converting either.
    wrap_implicit_widening(ctx.node_ids(), &mut t, &ty);
    wrap_implicit_widening(ctx.node_ids(), &mut e, &ty);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Ternary(HirConditional {
            cond: Box::new(cond),
            then_expr: Box::new(t),
            else_expr: Box::new(e),
        }),
    )
}

#[cfg(test)]
mod tests {
    use axle_ast::{Expression, ExpressionKind, NodeId};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    fn bool_ast(b: bool) -> Expression {
        Expression::new(ExpressionKind::BoolLiteral(b), sp(), NodeId::new(0))
    }

    #[test]
    fn block_expression_types_as_unit() {
        let mut ctx = LowerCtx::new();
        let e = block_expr(&mut ctx, &AstBlock::empty(sp()), sp());
        assert_eq!(e.ty, HirType::Unit);
        assert!(matches!(e.kind, HirExprKind::Block(_)));
    }

    /// A bare block expression whose last statement is an expression
    /// inherits that trailing expression's type — the lifted `result`
    /// drives the block's type instead of collapsing to `Unit`.
    #[test]
    fn test_block_expr_inherits_trailing_result_type() {
        use axle_ast::statement::{Statement, StatementKind};
        let mut ctx = LowerCtx::new();
        let trailing = Statement::new(StatementKind::Expression(int(42)), sp(), NodeId::new(0));
        let body = AstBlock::new(vec![trailing], sp());
        let e = block_expr(&mut ctx, &body, sp());
        assert_eq!(e.ty, HirType::I32);
        let HirExprKind::Block(hb) = &e.kind else {
            panic!("expected Block, got {:?}", e.kind);
        };
        assert!(
            hb.result.is_some(),
            "the trailing expression must be lifted into the block result"
        );
        assert!(ctx.take_errors().is_empty());
    }

    #[test]
    fn async_block_wraps_in_future() {
        let mut ctx = LowerCtx::new();
        let e = async_block(&mut ctx, &AstBlock::empty(sp()), sp());
        let HirType::Future(_) = e.ty else {
            panic!("expected Future");
        };
        assert!(matches!(e.kind, HirExprKind::AsyncBlock(_)));
    }

    /// `async { 42 }` must surface the trailing expression's type
    /// as the future's resolution type, not `Unit`.
    #[test]
    fn async_block_inner_type_matches_block_result() {
        use axle_ast::statement::{Statement, StatementKind};
        let mut ctx = LowerCtx::new();
        let trailing = Statement::new(StatementKind::Expression(int(42)), sp(), NodeId::new(0));
        let body = AstBlock::new(vec![trailing], sp());
        let e = async_block(&mut ctx, &body, sp());
        let HirType::Future(inner) = &e.ty else {
            panic!("expected Future, got {:?}", e.ty);
        };
        assert_eq!(**inner, HirType::I32);
    }

    /// Empty async block stays `Future<Unit>`.
    #[test]
    fn async_block_empty_stays_unit() {
        let mut ctx = LowerCtx::new();
        let e = async_block(&mut ctx, &AstBlock::empty(sp()), sp());
        let HirType::Future(inner) = &e.ty else {
            panic!("expected Future");
        };
        assert_eq!(**inner, HirType::Unit);
    }

    #[test]
    fn ternary_takes_then_branch_type() {
        let mut ctx = LowerCtx::new();
        let e = ternary(&mut ctx, &bool_ast(true), &int(1), &int(2), sp());
        assert_eq!(e.ty, HirType::I32);
        assert!(matches!(e.kind, HirExprKind::Ternary(_)));
    }

    /// A value-position conditional always lowers to `Ternary`; the HIR
    /// carries no expression-level `If` variant, so this is the sole
    /// shape every downstream walker has to handle.
    #[test]
    fn test_ternary_lowers_to_ternary_variant_not_if() {
        let mut ctx = LowerCtx::new();
        let e = ternary(&mut ctx, &bool_ast(false), &int(1), &int(2), sp());
        assert!(matches!(e.kind, HirExprKind::Ternary(_)));
    }

    /// The condition must be `bool`; a non-bool condition is reported and
    /// the lowering still produces a `Ternary` node (no cascade).
    #[test]
    fn test_ternary_non_bool_condition_errors() {
        let mut ctx = LowerCtx::new();
        let e = ternary(&mut ctx, &int(1), &int(1), &int(2), sp());
        assert!(matches!(e.kind, HirExprKind::Ternary(_)));
        assert_eq!(ctx.take_errors().len(), 1);
    }

    /// Both branches must be assignment-compatible; mismatched branch
    /// types are reported once.
    #[test]
    fn test_ternary_branch_type_mismatch_errors() {
        let mut ctx = LowerCtx::new();
        let e = ternary(&mut ctx, &bool_ast(true), &int(1), &bool_ast(true), sp());
        assert!(matches!(e.kind, HirExprKind::Ternary(_)));
        assert_eq!(ctx.take_errors().len(), 1);
    }
}
