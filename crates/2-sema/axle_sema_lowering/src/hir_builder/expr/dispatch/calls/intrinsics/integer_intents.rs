//! Integer intent methods — `a.wrappingAdd(b)`, `a.saturatingMul(b)`,
//! `a.checkedSub(b)`, `a.wrappingNeg()` — lowered to the arithmetic node that
//! states what an overflow means, never to a call.
//!
//! Entry: a method call on an integer receiver whose name is a row of
//! [`axle_hir_core::tables::integer_intents`]. Exit: an `ArithBinary` node carrying that
//! row's [`ArithOverflow`] (`wrappingNeg` is `0 wrappingSub x`), typed `T`, or
//! `T | null` for the `checked*` family. An operand that is not the receiver's own
//! integer type, and a wrong argument count, are refused here (E0810, E0811).
//!
//! The operands are never widened: an intent method is about one width, and a
//! silent promotion would change which result is out of range. An integer literal
//! operand is the one exception, taking the receiver's type when it fits it.

use axle_diagnostics::Span;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::tables::integer_intents::{IntegerIntent, IntentOperation};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ArithOverflow;

use axle_hir::expr::{HirExpr, HirExprKind};

use super::primitives::PrimitiveMethodCall;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::binary::arith;

/// Lowers `call` as the intent method `intent`; the caller has established that
/// the receiver is an integer.
pub(crate) fn lower(
    ctx: &mut LowerCtx,
    intent: IntegerIntent,
    call: PrimitiveMethodCall<'_>,
) -> HirExpr {
    let PrimitiveMethodCall {
        receiver,
        method,
        extra_args,
        span,
        ..
    } = call;
    let expected = intent.operation.argument_count();
    if extra_args.len() != expected {
        ctx.err(SemanticError::integer_intent_arity(
            method,
            expected,
            extra_args.len(),
            span,
        ));
        return ctx.make_error(span, HirType::Error);
    }
    let receiver_ty = receiver.ty.clone();
    let node = match intent.operation {
        IntentOperation::Binary(op) => {
            let operand = extra_args
                .into_iter()
                .next()
                .and_then(|operand| same_type_operand(ctx, method, &receiver_ty, operand, span));
            let Some(operand) = operand else {
                return ctx.make_error(span, receiver_ty);
            };
            arith::check_with(ctx, op, intent.overflow, receiver, operand, span)
        }
        IntentOperation::Negate => {
            let zero = ctx.make_expr(span, receiver_ty, HirExprKind::IntLiteral(0));
            arith::check_with(ctx, ArithOp::Sub, intent.overflow, zero, receiver, span)
        }
    };
    reported_as_nullable(node, intent)
}

/// `operand` as the receiver's own type: unchanged when it already is, an integer
/// literal retyped when its value fits, and otherwise E0810 with `None`.
fn same_type_operand(
    ctx: &mut LowerCtx,
    method: &str,
    receiver_ty: &HirType,
    mut operand: HirExpr,
    span: Span,
) -> Option<HirExpr> {
    if operand.ty == *receiver_ty || matches!(operand.ty, HirType::Error) {
        return Some(operand);
    }
    let fits = matches!(
        &operand.kind,
        HirExprKind::IntLiteral(value)
            if receiver_ty.int_kind().is_some_and(|kind| kind.contains(*value))
    );
    if fits {
        operand.ty = receiver_ty.clone();
        return Some(operand);
    }
    let receiver = ctx.pretty_type(receiver_ty);
    let found = ctx.pretty_type(&operand.ty);
    ctx.err(SemanticError::integer_intent_operand_mismatch(
        method, &receiver, &found, span,
    ));
    None
}

/// The `checked*` family answers `T | null`: the node keeps `T` as its operation
/// type (`unified_ty`) and wears the nullable as its own.
fn reported_as_nullable(mut node: HirExpr, intent: IntegerIntent) -> HirExpr {
    let reports = matches!(intent.overflow, ArithOverflow::Reported);
    if reports && matches!(node.kind, HirExprKind::ArithBinary(_)) {
        node.ty = HirType::Nullable(Box::new(node.ty));
    }
    node
}
