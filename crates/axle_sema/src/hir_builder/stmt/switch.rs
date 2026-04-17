//! `switch value { case V: body ... default: body }`
//!
//! AST emits one `SwitchCase` per case label. HIR groups them as
//! `HirSwitchCase { values: Vec<_>, body: HirBlock }` so codegen
//! can fold adjacent cases that share a body. For MVP we emit one
//! `HirSwitchCase` per AST case with a single-element `values` vec;
//! grouping is a later optimisation.

use super::super::ctx::SemaCtx;
use super::super::expr;
use super::block;
use axle_ast::statement::SwitchCase;
use axle_ast::{statement::Block as AstBlock, Expression as AstExpression};
use axle_common::Span;
use axle_hir::{HirStmt, HirStmtKind, HirSwitchCase};

pub fn check(
    ctx: &mut SemaCtx,
    value: &AstExpression,
    cases: &[SwitchCase],
    default: Option<&AstBlock>,
    span: Span,
) -> HirStmt {
    let value_hir = expr::convert_expression(ctx, value);
    let hir_cases = cases
        .iter()
        .map(|c| HirSwitchCase {
            values: vec![expr::convert_expression(ctx, &c.value)],
            body: block::convert(ctx, &c.body),
            span: c.span,
        })
        .collect();
    let default_hir = default.map(|b| block::convert(ctx, b));
    HirStmt::new(
        HirStmtKind::Switch {
            value: value_hir,
            cases: hir_cases,
            default: default_hir,
        },
        span,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_common::NodeId;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn empty_switch_with_default() {
        let mut ctx = SemaCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0));
        let def = AstBlock::empty(sp());
        let stmt = check(&mut ctx, &v, &[], Some(&def), sp());
        let HirStmtKind::Switch {
            cases, default, ..
        } = stmt.kind
        else {
            panic!();
        };
        assert!(cases.is_empty());
        assert!(default.is_some());
    }

    #[test]
    fn one_case_one_default() {
        let mut ctx = SemaCtx::new();
        let v = Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0));
        let case = SwitchCase {
            value: Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0)),
            body: AstBlock::empty(sp()),
            span: sp(),
        };
        let stmt = check(&mut ctx, &v, &[case], None, sp());
        let HirStmtKind::Switch { cases, .. } = stmt.kind else {
            panic!();
        };
        assert_eq!(cases.len(), 1);
        assert_eq!(cases[0].values.len(), 1);
    }
}
