//! A constant integer expression takes the type of the slot it flows into.
//!
//! A literal already does (`let x : u8 = 250`), by way of
//! [`literals::int_literal_with_target`]. The rule stopped at the first
//! operator: `1 + 1` typed each operand on its own default ladder, joined them
//! to `i32`, and the assignment to an `i8` was a type error about a `2` that
//! fits — while `2147483647 + 1` was refused for overflowing an `i32` the
//! program never asked for.
//!
//! The slot's type flows down **only into an expression whose every leaf is an
//! integer literal**. A typed value among them keeps the promotion rule
//! instead: `a + 100` on an `i8` promotes to `i32` and yields 200, where typing
//! the literal `i8` would silently make it -56. Making literals usable must not
//! re-answer arithmetic that already works — [`super::super::binary`] draws the
//! same line for a comparison.
//!
//! The consequence is intended: a constant expression that does not fit its
//! slot is refused (`let x : i8 = 100 + 100;`), while the same `+` over two
//! `i8` *values* wraps at run time. A declared type is a claim about every
//! value reaching the slot, and a value the compiler computes itself is one it
//! can hold to that claim.

use axle_hir_core::ty::HirType;

use axle_ast::expression::UnaryOp as AstUnaryOp;
use axle_ast::expression::{Expression as AstExpression, ExpressionKind as AstExprKind};
use axle_hir::expr::HirExpr;

use super::unary;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::binary::dispatch;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::leaves::literals;

/// Lower `e` with `slot`'s type in every literal, or `None` when `slot` is not
/// an integer type or `e` is not a constant integer expression.
pub(crate) fn lower(ctx: &mut LowerCtx, e: &AstExpression, slot: &HirType) -> Option<HirExpr> {
    (slot.is_integer() && is_const_int(e)).then(|| lower_typed(ctx, e, slot))
}

/// Is every leaf of `e` an integer literal, under operators that keep the
/// operand's type?
fn is_const_int(e: &AstExpression) -> bool {
    match &e.kind {
        AstExprKind::IntLiteral(_) => true,
        AstExprKind::Unary { op, operand } => {
            matches!(op, AstUnaryOp::Negate | AstUnaryOp::BitNot) && is_const_int(operand)
        }
        AstExprKind::Binary { left, op, right } => {
            op.keeps_operand_type() && is_const_int(left) && is_const_int(right)
        }
        _ => false,
    }
}

/// The recursion behind [`lower`], over a shape [`is_const_int`] admitted.
fn lower_typed(ctx: &mut LowerCtx, e: &AstExpression, slot: &HirType) -> HirExpr {
    match &e.kind {
        AstExprKind::IntLiteral(v) => {
            literals::int_literal_with_target(ctx, *v, Some(slot), e.span)
        }
        // `-85` is a negative literal, not a negation over `85`, and it is
        // folded before the recursion for the reason [`unary::check`] folds
        // it: `85` on its own does not fit an `i8`.
        AstExprKind::Unary { op, operand } => match unary::negated_literal(op, operand) {
            Some(v) => literals::int_literal_with_target(ctx, v, Some(slot), e.span),
            None => {
                let inner = lower_typed(ctx, operand, slot);
                unary::apply(ctx, op, inner, e.span)
            }
        },
        AstExprKind::Binary { left, op, right } => {
            let lhs = lower_typed(ctx, left, slot);
            // A shift's right operand is a count: the slot types what is
            // shifted, never by how much.
            let rhs = if op.is_shift() {
                convert_expression(ctx, right)
            } else {
                lower_typed(ctx, right, slot)
            };
            dispatch::apply(ctx, op, lhs, rhs, e.span)
        }
        // Unreachable: `is_const_int` admitted the shape. Its own lowering is
        // still the right answer, and a diagnostic here would not be.
        _ => convert_expression(ctx, e),
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use axle_ast::expression::BinaryOp as AstBinaryOp;
    use axle_ast::NodeId;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> AstExpression {
        AstExpression::new(AstExprKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    fn binary(left: AstExpression, op: AstBinaryOp, right: AstExpression) -> AstExpression {
        AstExpression::new(
            AstExprKind::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
            },
            sp(),
            NodeId::new(0),
        )
    }

    fn ident(name: &str) -> AstExpression {
        AstExpression::new(
            AstExprKind::Identifier(name.to_string()),
            sp(),
            NodeId::new(0),
        )
    }

    #[test]
    fn test_lower_of_two_literals_takes_the_slot_type() {
        let mut ctx = LowerCtx::new();
        let e = binary(int(1), AstBinaryOp::Add, int(1));
        let lowered = lower(&mut ctx, &e, &HirType::I8).expect("two literals are a constant");
        assert_eq!(lowered.ty, HirType::I8);
        assert!(ctx.errors.is_empty(), "got {:?}", ctx.errors);
    }

    /// A value among the literals is not a constant expression, so the
    /// promotion rule keeps `g + 100` answering 200 through `i32`.
    #[test]
    fn test_lower_declines_an_expression_holding_a_value() {
        let mut ctx = LowerCtx::new();
        let e = binary(ident("g"), AstBinaryOp::Add, int(100));
        assert!(lower(&mut ctx, &e, &HirType::I8).is_none());
    }

    /// A comparison's result is not its operand type, so the slot's integer
    /// type describes neither operand.
    #[test]
    fn test_lower_declines_a_comparison() {
        let mut ctx = LowerCtx::new();
        let e = binary(int(1), AstBinaryOp::Less, int(2));
        assert!(lower(&mut ctx, &e, &HirType::I8).is_none());
    }

    /// A non-integer slot types nothing here — a float slot has its own
    /// literal path.
    #[test]
    fn test_lower_declines_a_non_integer_slot() {
        let mut ctx = LowerCtx::new();
        let e = binary(int(1), AstBinaryOp::Add, int(1));
        assert!(lower(&mut ctx, &e, &HirType::F64).is_none());
    }

    /// The fold is checked against the slot, so a constant expression past it
    /// is refused rather than wrapped.
    #[test]
    fn test_lower_of_a_fold_past_the_slot_reports_the_constant_expression() {
        let mut ctx = LowerCtx::new();
        let e = binary(int(100), AstBinaryOp::Add, int(100));
        let _ = lower(&mut ctx, &e, &HirType::I8).expect("two literals are a constant");
        assert!(
            format!("{:?}", ctx.errors).contains("Constant expression"),
            "got {:?}",
            ctx.errors
        );
    }

    /// The count keeps its own type: the slot types the shifted value.
    #[test]
    fn test_lower_of_a_shift_types_the_value_and_not_the_count() {
        let mut ctx = LowerCtx::new();
        let e = binary(int(1), AstBinaryOp::ShiftLeft, int(40));
        let lowered = lower(&mut ctx, &e, &HirType::I64).expect("two literals are a constant");
        assert_eq!(lowered.ty, HirType::I64);
        assert!(ctx.errors.is_empty(), "got {:?}", ctx.errors);
    }
}
