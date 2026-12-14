//! AST unary expression → HIR `Unary`.
//!
//! The operand is converted first (recurses through the dispatcher),
//! then the AST's `UnaryOp` is translated to its HIR counterpart.
//!
//! Operator / operand-type compatibility:
//! - `Neg`        — accepts any numeric type.
//! - `LogicalNot` — accepts `Bool` only. `!42` is rejected.
//! - `BitNot`     — accepts integer types and integer-lane vectors.
//!
//! `Unit` / `Error` operands skip the check so already-errored
//! subtrees don't produce duplicate diagnostics.

use axle_diagnostics::Span;
use axle_hir_core::ops::UnaryOp;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorShape;
use axle_hir_core::verdict::{ArithOverflow, OverflowSafety};

use axle_ast::expression::UnaryOp as AstUnaryOp;
use axle_ast::expression::{Expression as AstExpression, ExpressionKind as AstExprKind};
use axle_hir::expr::{HirExpr, HirExprKind, HirUnaryExpr};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use crate::hir_builder::expr::leaves::literals;

/// The value of `-<int literal>` when `op` is a negation over a bare integer
/// literal, or `None` for every other shape.
///
/// Only a *bare* literal: `-(x)` and `-f()` are genuine negations, and folding
/// them would be wrong for an unsigned operand, which E0038 refuses.
pub(crate) fn negated_literal(op: &AstUnaryOp, operand: &AstExpression) -> Option<i128> {
    if !matches!(op, AstUnaryOp::Negate) {
        return None;
    }

    match operand.kind {
        AstExprKind::IntLiteral(v) => Some(-v),
        _ => None,
    }
}

/// The value of `-<float literal>`, on the same rule.
pub(crate) fn negated_float_literal(op: &AstUnaryOp, operand: &AstExpression) -> Option<f64> {
    if !matches!(op, AstUnaryOp::Negate) {
        return None;
    }

    match operand.kind {
        AstExprKind::FloatLiteral(v) => Some(-v),
        _ => None,
    }
}

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: &AstUnaryOp,
    operand: &AstExpression,
    span: Span,
) -> HirExpr {
    // `-85` is a negative literal, not a negation of `85`: the parser has no
    // negative-literal token, so the sign is reattached before the operand is
    // lowered. It must happen before — a literal `85` picks its type from its
    // magnitude and is range-checked against it, so `-9223372036854775808`
    // would first lower `9223372036854775808` (not an `i64`) and leave `i64::MIN`
    // unwritable; and a declared type reaches a literal but not a negation, so
    // `let x : i8 = -85;` typed `85` as `i32` and failed to narrow.
    if let Some(negated) = negated_literal(op, operand) {
        return literals::int_literal(ctx, negated, span);
    }

    if let Some(negated) = negated_float_literal(op, operand) {
        return literals::float_literal_with_target(ctx, negated, None, span);
    }

    let hir_operand = expr::convert_expression(ctx, operand);
    apply(ctx, op, hir_operand, span)
}

/// The operator applied to an operand that is already lowered.
///
/// Split from [`check`] because the operand is not always lowered the same
/// way: a constant integer expression flowing into a declared slot lowers it
/// with that slot's type ([`super::const_int`]), and the check and the result
/// type must be the same either way.
pub(crate) fn apply(
    ctx: &mut LowerCtx,
    op: &AstUnaryOp,
    hir_operand: HirExpr,
    span: Span,
) -> HirExpr {
    let hir_op = translate_op(op);

    if !hir_operand.is_recovery_placeholder() {
        check_operand_ty(ctx, hir_op, &hir_operand.ty, span);
    }

    // `LogicalNot` always yields `Bool`, even on an invalid operand
    // (`!42`): the diagnostic is already emitted, and a `Bool` recovery
    // type keeps the surrounding boolean context from cascading on the
    // operand's `i32`. `Neg` / `BitNot` preserve the operand's type.
    let ty = match hir_op {
        UnaryOp::LogicalNot => HirType::Bool,
        UnaryOp::Neg | UnaryOp::BitNot => hir_operand.ty.clone(),
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Unary(HirUnaryExpr {
            op: hir_op,
            operand: Box::new(hir_operand),
            exactness: OverflowSafety::of(ArithOverflow::Exact),
        }),
    )
}

fn check_operand_ty(ctx: &mut LowerCtx, op: UnaryOp, ty: &HirType, span: Span) {
    if matches!(ty, HirType::Error) {
        // Already-errored upstream; don't cascade.
        return;
    }

    // `-x` on an unsigned type reads as "minus five" but computes four billion.
    // It is well-defined (Axle's integer ops wrap) — exactly why it is refused
    // rather than left alone: the answer is not wrong, the spelling is, and no
    // downstream diagnostic would mention it. `~x` stays legal on unsigned.
    let unsigned_lanes = VectorShape::from_vec_type(ty)
        .is_some_and(|shape| shape.elem.is_integer() && !shape.elem.is_signed());
    let unsigned = ty.int_kind().is_some_and(|k| !k.is_signed()) || unsigned_lanes;

    if matches!(op, UnaryOp::Neg) && unsigned {
        let ty_p = ctx.pretty_type(ty);
        ctx.err(SemanticError::negate_unsigned(&ty_p, span));
        return;
    }

    let ok = match op {
        UnaryOp::Neg => ty.is_numeric() || VectorShape::from_vec_type(ty).is_some(),
        UnaryOp::LogicalNot => matches!(ty, HirType::Bool),
        UnaryOp::BitNot => ty.is_integer() || is_integer_lane_vector(ty),
    };

    if !ok {
        let ty_p = ctx.pretty_type(ty);
        ctx.err(SemanticError::unary_invalid_operand(
            op_symbol(op),
            &ty_p,
            span,
        ));
    }
}

/// `~` complements every lane, which is a bit operation only on integer lanes:
/// a float lane has no complement LLVM can express.
fn is_integer_lane_vector(ty: &HirType) -> bool {
    VectorShape::from_vec_type(ty).is_some_and(|shape| shape.elem.is_integer())
}

fn op_symbol(op: UnaryOp) -> &'static str {
    match op {
        UnaryOp::Neg => "-",
        UnaryOp::LogicalNot => "!",
        UnaryOp::BitNot => "~",
    }
}

fn translate_op(op: &AstUnaryOp) -> UnaryOp {
    match op {
        AstUnaryOp::Negate => UnaryOp::Neg,
        AstUnaryOp::LogicalNot => UnaryOp::LogicalNot,
        AstUnaryOp::BitNot => UnaryOp::BitNot,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ty::HirType;

    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    /// `-5` is the literal -5, not a negation applied to 5.
    ///
    /// The parser has no negative-literal token, so the sign arrives as a
    /// prefix operator and is reattached here. Leaving it as a negation makes
    /// the two forms differ where it matters: a literal picks its type and is
    /// range-checked against it, and both happen to the operand rather than to
    /// the value the program wrote.
    #[test]
    fn test_negate_int_literal_folds_into_the_literal() {
        let mut ctx = LowerCtx::new();
        let hir = check(&mut ctx, &AstUnaryOp::Negate, &int(5), sp());
        assert_eq!(hir.ty, HirType::I32);
        assert!(
            matches!(hir.kind, HirExprKind::IntLiteral(-5)),
            "expected the literal -5, got {:?}",
            hir.kind
        );
        assert!(ctx.errors.is_empty());
    }

    /// `i64::MIN` is only writable because of the fold.
    ///
    /// Its magnitude, `9223372036854775808`, is not an `i64`. Lowering the
    /// operand first range-checks *that* value and reports it out of range, so
    /// without the fold the smallest `i64` has no spelling.
    #[test]
    fn test_negate_folds_before_the_operand_is_range_checked() {
        let mut ctx = LowerCtx::new();
        let hir = check(
            &mut ctx,
            &AstUnaryOp::Negate,
            &int(9_223_372_036_854_775_808),
            sp(),
        );
        assert!(
            matches!(hir.kind, HirExprKind::IntLiteral(v) if v == i128::from(i64::MIN)),
            "expected i64::MIN, got {:?}",
            hir.kind
        );
        assert_eq!(hir.ty, HirType::I64);
        assert!(
            ctx.errors.is_empty(),
            "i64::MIN is representable; the operand's magnitude is not, and is \
             never the value being typed: {:?}",
            ctx.errors
        );
    }

    /// Only a **bare** literal folds. `-x` stays a negation, which is what
    /// E0038 refuses on an unsigned operand — folding it would erase the
    /// operator the refusal is about.
    #[test]
    fn test_negate_non_literal_stays_a_negation() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::Identifier("x".into()), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::Negate, &operand, sp());
        assert!(
            matches!(&hir.kind, HirExprKind::Unary(u) if u.op == UnaryOp::Neg),
            "got {:?}",
            hir.kind
        );
    }

    /// `~5` is not a negation and must not fold — the fold keys on the
    /// operator, and a bit-complement over a literal is a real operation.
    #[test]
    fn test_bitnot_over_a_literal_does_not_fold() {
        let mut ctx = LowerCtx::new();
        let hir = check(&mut ctx, &AstUnaryOp::BitNot, &int(5), sp());
        assert!(
            matches!(&hir.kind, HirExprKind::Unary(u) if u.op == UnaryOp::BitNot),
            "got {:?}",
            hir.kind
        );
    }

    /// A doubled sign is a negation over a folded literal, not a literal.
    /// `--5` is unusual source, and it must still mean 5 rather than parse
    /// into something the fold quietly reinterprets.
    #[test]
    fn test_double_negation_leaves_one_operator_over_a_folded_literal() {
        let mut ctx = LowerCtx::new();
        let inner = Expression::new(
            ExpressionKind::Unary {
                op: AstUnaryOp::Negate,
                operand: Box::new(int(5)),
            },
            sp(),
            NodeId::new(0),
        );
        let hir = check(&mut ctx, &AstUnaryOp::Negate, &inner, sp());
        match &hir.kind {
            HirExprKind::Unary(u) => {
                assert_eq!(u.op, UnaryOp::Neg);
                assert!(
                    matches!(u.operand.kind, HirExprKind::IntLiteral(-5)),
                    "the inner `-5` folds, the outer `-` stays: {:?}",
                    u.operand.kind
                );
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    /// The float half of the same rule.
    #[test]
    fn test_negate_float_literal_folds_into_the_literal() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::FloatLiteral(1.5), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::Negate, &operand, sp());
        assert_eq!(hir.ty, HirType::F64);
        assert!(
            matches!(hir.kind, HirExprKind::FloatLiteral(v) if v == -1.5),
            "got {:?}",
            hir.kind
        );
    }

    #[test]
    fn logical_not_preserves_bool() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::LogicalNot, &operand, sp());
        assert_eq!(hir.ty, HirType::Bool);
        assert!(matches!(
            hir.kind,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::LogicalNot,
                ..
            })
        ));
    }

    // Regression: `!42` must diagnose.
    #[test]
    fn logical_not_on_int_errors() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::IntLiteral(42), sp(), NodeId::new(0));
        let _ = check(&mut ctx, &AstUnaryOp::LogicalNot, &operand, sp());
        assert!(!ctx.errors.is_empty());
    }

    #[test]
    fn negate_on_bool_errors() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let _ = check(&mut ctx, &AstUnaryOp::Negate, &operand, sp());
        assert!(!ctx.errors.is_empty());
    }

    #[test]
    fn bit_not_on_bool_errors() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let _ = check(&mut ctx, &AstUnaryOp::BitNot, &operand, sp());
        assert!(!ctx.errors.is_empty());
    }

    /// `~` complements every lane of an integer-lane vector.
    #[test]
    fn test_bit_not_on_integer_lane_vector_is_accepted() {
        let mut ctx = LowerCtx::new();
        let ty = HirType::Vec {
            elem: Box::new(HirType::I16),
            lanes: 16,
        };
        check_operand_ty(&mut ctx, UnaryOp::BitNot, &ty, sp());
        assert!(ctx.errors.is_empty(), "got {:?}", ctx.errors);
    }

    #[test]
    fn test_bit_not_on_float_lane_vector_errors() {
        let mut ctx = LowerCtx::new();
        let ty = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 8,
        };
        check_operand_ty(&mut ctx, UnaryOp::BitNot, &ty, sp());
        assert!(!ctx.errors.is_empty());
    }

    #[test]
    fn test_apply_neg_on_void_value_errors_but_recovery_placeholder_stays_silent() {
        let mut ctx = LowerCtx::new();
        let void_value = ctx.make_expr(sp(), HirType::Unit, HirExprKind::IntLiteral(0));
        let _ = apply(&mut ctx, &AstUnaryOp::Negate, void_value, sp());
        assert!(!ctx.errors.is_empty());

        let mut quiet = LowerCtx::new();
        let placeholder = quiet.make_error(sp(), HirType::Unit);
        let _ = apply(&mut quiet, &AstUnaryOp::Negate, placeholder, sp());
        assert!(quiet.errors.is_empty(), "got {:?}", quiet.errors);
    }

    #[test]
    fn bit_not_preserves_operand_type() {
        let mut ctx = LowerCtx::new();
        let operand = Expression::new(ExpressionKind::IntLiteral(0xff), sp(), NodeId::new(0));
        let hir = check(&mut ctx, &AstUnaryOp::BitNot, &operand, sp());
        assert_eq!(hir.ty, HirType::I32);
        assert!(matches!(
            hir.kind,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::BitNot,
                ..
            })
        ));
    }
}
