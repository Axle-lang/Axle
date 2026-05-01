//! AST expression → HIR expression conversion dispatcher.
//!
//! Every `ExpressionKind` variant routes to a dedicated thematic
//! module; any variant not yet implemented falls through to
//! [`error_placeholder`] which produces a `HirExpr::Error` so the
//! rest of the tree can still be walked.

pub mod access;
pub mod allocation;
pub mod arith_binary;
pub mod assignment;
pub mod bit_binary;
pub mod calls;
pub mod cmp_binary;
pub mod collections;
pub mod concurrency;
pub mod control;
pub mod identifier;
pub mod lambda;
pub mod literals;
pub mod logic_binary;
pub mod lvalue;
pub mod match_expr;
pub mod pointer_ops;
pub mod range_binary;
pub mod scoped_path;
pub mod string_concat;
pub mod this_expr;
pub mod type_ops;
pub mod unary;

use super::ctx::LowerCtx;
use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{ArithOp, BitOp, CmpOp, HirExpr, HirType, IncDecOp, LogicOp};

/// Convert an AST expression to its HIR counterpart.
pub fn convert_expression(ctx: &mut LowerCtx, expr: &AstExpression) -> HirExpr {
    match &expr.kind {
        ExpressionKind::IntLiteral(v) => literals::int_literal(ctx, *v, expr.span),
        ExpressionKind::FloatLiteral(v) => literals::float_literal(ctx, *v, expr.span),
        ExpressionKind::BoolLiteral(b) => literals::bool_literal(ctx, *b, expr.span),
        ExpressionKind::CharLiteral(c) => literals::char_literal(ctx, *c, expr.span),
        ExpressionKind::StringLiteral(s) => literals::string_literal(ctx, s, expr.span),
        ExpressionKind::NullLiteral => literals::null_literal(ctx, expr.span),

        ExpressionKind::Identifier(name) => identifier::check(ctx, name, expr.span),
        ExpressionKind::This => this_expr::check(ctx, expr.span),
        ExpressionKind::ScopedPath { namespace, name } => {
            scoped_path::check(ctx, namespace, name, expr.span)
        }

        ExpressionKind::Unary { op, operand } => unary::check(ctx, op, operand, expr.span),

        ExpressionKind::Binary { left, op, right } => {
            dispatch_binary(ctx, left, op, right, expr.span)
        }

        ExpressionKind::StringInterpolation(parts) => {
            string_concat::from_interpolation(ctx, parts, expr.span)
        }

        ExpressionKind::ArrayInit(elems) => collections::array_init(ctx, elems, expr.span),
        ExpressionKind::ArrayRepeat { value, count } => {
            collections::array_repeat(ctx, value, count, expr.span)
        }
        ExpressionKind::TupleInit(elems) => collections::tuple_init(ctx, elems, expr.span),
        ExpressionKind::IndexAccess { object, index } => {
            collections::index_access(ctx, object, index, expr.span)
        }

        ExpressionKind::AddressOf(inner) => pointer_ops::address_of(ctx, inner, expr.span),
        ExpressionKind::Dereference(inner) => pointer_ops::dereference(ctx, inner, expr.span),
        ExpressionKind::Spawn(inner) => concurrency::spawn(ctx, inner, expr.span),
        ExpressionKind::RefcountIncrement { object } => {
            pointer_ops::refcount_inc(ctx, object, expr.span)
        }
        ExpressionKind::RefcountDecrement { object } => {
            pointer_ops::refcount_dec(ctx, object, expr.span)
        }

        ExpressionKind::Block(b) => control::block_expr(ctx, b, expr.span),
        ExpressionKind::AsyncBlock(b) => control::async_block(ctx, b, expr.span),
        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => control::ternary(ctx, condition, then_expr, else_expr, expr.span),

        ExpressionKind::Cast {
            expr: inner,
            target_type,
        } => type_ops::cast(ctx, inner, target_type, expr.span),
        ExpressionKind::TypeCheck {
            expr: inner,
            check_type,
        } => type_ops::type_check(ctx, inner, check_type, false, expr.span),

        ExpressionKind::Assignment { target, value } => {
            assignment::assign(ctx, target, value, expr.span)
        }
        ExpressionKind::CompoundAssignment { target, op, value } => {
            assignment::compound(ctx, target, op, value, expr.span)
        }
        ExpressionKind::PostIncrement(inner) => {
            assignment::inc_dec(ctx, inner, IncDecOp::PostInc, expr.span)
        }
        ExpressionKind::PostDecrement(inner) => {
            assignment::inc_dec(ctx, inner, IncDecOp::PostDec, expr.span)
        }
        ExpressionKind::PreIncrement(inner) => {
            assignment::inc_dec(ctx, inner, IncDecOp::PreInc, expr.span)
        }
        ExpressionKind::PreDecrement(inner) => {
            assignment::inc_dec(ctx, inner, IncDecOp::PreDec, expr.span)
        }

        ExpressionKind::FieldAccess { object, field } => {
            access::field_access(ctx, object, field, expr.span)
        }
        ExpressionKind::SafeFieldAccess { object, field } => {
            access::safe_field_access(ctx, object, field, expr.span)
        }
        ExpressionKind::Await { future, timeout } => {
            concurrency::await_expr(ctx, future, timeout.as_deref(), expr.span)
        }

        ExpressionKind::FunctionCall { callee, args, .. } => {
            calls::function_call(ctx, callee, args, expr.span)
        }
        ExpressionKind::MethodCall {
            object,
            method,
            args,
            ..
        } => calls::method_call(ctx, object, method, args, expr.span),

        ExpressionKind::New {
            class_name, args, ..
        } => allocation::new_expr(ctx, class_name, args, expr.span),
        ExpressionKind::ArenaAllocate {
            class_name, args, ..
        } => allocation::arena_allocate(ctx, class_name, args, expr.span),
        ExpressionKind::Malloc { target_type, count } => {
            allocation::malloc(ctx, target_type, count, expr.span)
        }
        ExpressionKind::StructInit { name, fields } => {
            allocation::struct_init(ctx, name, fields, expr.span)
        }

        ExpressionKind::Match { value, arms } => match_expr::check(ctx, value, arms, expr.span),

        ExpressionKind::Lambda {
            params,
            body,
            is_async,
        } => lambda::check(ctx, params, body, *is_async, expr.span),

        ExpressionKind::Error => error_placeholder(ctx, expr),
    }
}

/// Classify a binary operator and dispatch to its thematic module.
fn dispatch_binary(
    ctx: &mut LowerCtx,
    left: &AstExpression,
    op: &AstBinaryOp,
    right: &AstExpression,
    span: Span,
) -> HirExpr {
    let lhs = convert_expression(ctx, left);
    let rhs = convert_expression(ctx, right);

    match op {
        // `+` is overloaded: arith vs string concat. The decision lives in
        // a single helper so the dispatcher itself does *not* mix the two
        // themes (cf. AXLE_REARCHITECTURE.md §2.7 P-25 / F-25).
        AstBinaryOp::Add => route_add(ctx, lhs, rhs, span),

        AstBinaryOp::Sub => arith_binary::check(ctx, ArithOp::Sub, lhs, rhs, span),
        AstBinaryOp::Mul => arith_binary::check(ctx, ArithOp::Mul, lhs, rhs, span),
        AstBinaryOp::Div => arith_binary::check(ctx, ArithOp::Div, lhs, rhs, span),
        AstBinaryOp::Mod => arith_binary::check(ctx, ArithOp::Mod, lhs, rhs, span),

        AstBinaryOp::Eq => cmp_binary::equality(ctx, CmpOp::Eq, lhs, rhs, span),
        AstBinaryOp::NotEq => cmp_binary::equality(ctx, CmpOp::NotEq, lhs, rhs, span),
        AstBinaryOp::Less => cmp_binary::ordering(ctx, CmpOp::Less, lhs, rhs, span),
        AstBinaryOp::LessEq => cmp_binary::ordering(ctx, CmpOp::LessEq, lhs, rhs, span),
        AstBinaryOp::Greater => cmp_binary::ordering(ctx, CmpOp::Greater, lhs, rhs, span),
        AstBinaryOp::GreaterEq => cmp_binary::ordering(ctx, CmpOp::GreaterEq, lhs, rhs, span),

        AstBinaryOp::And => logic_binary::check(ctx, LogicOp::And, lhs, rhs, span),
        AstBinaryOp::Or => logic_binary::check(ctx, LogicOp::Or, lhs, rhs, span),

        AstBinaryOp::BitAnd => bit_binary::check(ctx, BitOp::And, lhs, rhs, span),
        AstBinaryOp::BitOr => bit_binary::check(ctx, BitOp::Or, lhs, rhs, span),
        AstBinaryOp::BitXor => bit_binary::check(ctx, BitOp::Xor, lhs, rhs, span),
        AstBinaryOp::ShiftLeft => bit_binary::check(ctx, BitOp::Shl, lhs, rhs, span),
        AstBinaryOp::ShiftRight => bit_binary::check(ctx, BitOp::Shr, lhs, rhs, span),

        AstBinaryOp::Range => range_binary::check(ctx, false, lhs, rhs, span),
        AstBinaryOp::RangeInclusive => range_binary::check(ctx, true, lhs, rhs, span),
    }
}

/// Emit a `HirExpr::Error` placeholder for a not-yet-converted
/// expression variant.
pub(super) fn error_placeholder(ctx: &mut LowerCtx, expr: &AstExpression) -> HirExpr {
    ctx.make_error(expr.span, HirType::Unit)
}

/// Route a `+` whose operands have already been lowered. Either
/// operand being a `String` selects [`string_concat::concat_two`];
/// otherwise the operands are numeric and the call lands on
/// [`arith_binary::check`] for an arith-add. Centralising this here
/// keeps thematic concerns out of the dispatcher's `match` arm —
/// adding a new "+" overload (BigInt, Vector, …) only edits this
/// single function (cf. F-25).
fn route_add(ctx: &mut LowerCtx, lhs: HirExpr, rhs: HirExpr, span: Span) -> HirExpr {
    if matches!(lhs.ty, HirType::String) || matches!(rhs.ty, HirType::String) {
        string_concat::concat_two(ctx, lhs, rhs, span)
    } else {
        arith_binary::check(ctx, ArithOp::Add, lhs, rhs, span)
    }
}

#[cfg(test)]
mod tests;
