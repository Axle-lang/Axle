//! String concatenation — `"a" + "b"` and `f"hello ${name}"`.
//!
//! Both shapes lower to the first-class `StringConcat` HIR variant
//! so codegen can emit a single runtime call rather than walking a
//! left-leaning `Binary(Add)` chain.

use super::super::super::ctx::LowerCtx;
use super::super::leaves::literals;
use axle_ast::expression::StringPart;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

/// Build a `StringConcat` from a `Binary(Add, _, _)` whose left or
/// right operand is of `HirType::String`.
pub fn concat_two(ctx: &mut LowerCtx, lhs: HirExpr, rhs: HirExpr, span: Span) -> HirExpr {
    ctx.make_expr(
        span,
        HirType::String,
        HirExprKind::StringConcat {
            parts: vec![lhs, rhs],
        },
    )
}

/// Lower a template string (`StringInterpolation`) into a
/// `StringConcat` of its parts. Literal segments become
/// interned `StringLiteral`s; embedded expressions are converted
/// recursively.
pub fn from_interpolation(ctx: &mut LowerCtx, parts: &[StringPart], span: Span) -> HirExpr {
    let hir_parts: Vec<HirExpr> = parts
        .iter()
        .map(|part| match part {
            StringPart::Literal(s) => literals::string_literal(ctx, s, span),
            StringPart::Expression(expr) => super::super::convert_expression(ctx, expr),
        })
        .collect();
    ctx.make_expr(
        span,
        HirType::String,
        HirExprKind::StringConcat { parts: hir_parts },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn concat_two_strings() {
        let mut ctx = LowerCtx::new();
        let a = literals::string_literal(&mut ctx, "a", sp());
        let b = literals::string_literal(&mut ctx, "b", sp());
        let e = concat_two(&mut ctx, a, b, sp());
        assert_eq!(e.ty, HirType::String);
        let HirExprKind::StringConcat { parts } = e.kind else {
            panic!("expected StringConcat");
        };
        assert_eq!(parts.len(), 2);
    }

    #[test]
    fn from_interpolation_lowers_literal_and_expression() {
        use axle_ast::{Expression, ExpressionKind, NodeId};
        let mut ctx = LowerCtx::new();
        let parts = vec![
            StringPart::Literal("hello ".to_string()),
            StringPart::Expression(Box::new(Expression::new(
                ExpressionKind::IntLiteral(1),
                sp(),
                NodeId::new(0),
            ))),
        ];
        let e = from_interpolation(&mut ctx, &parts, sp());
        assert_eq!(e.ty, HirType::String);
        let HirExprKind::StringConcat { parts } = e.kind else {
            panic!("expected StringConcat");
        };
        assert_eq!(parts.len(), 2);
        assert!(matches!(parts[0].kind, HirExprKind::StringLiteral(_)));
        assert!(matches!(parts[1].kind, HirExprKind::IntLiteral(1)));
    }
}
