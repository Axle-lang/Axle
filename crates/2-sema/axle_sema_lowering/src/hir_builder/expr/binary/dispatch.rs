//! Which checker each binary spelling routes to.
//!
//! One table, reached two ways: [`lower`] lowers both operands and routes,
//! [`apply`] routes operands a caller already lowered — a constant integer
//! expression lowers each of them against the slot's type
//! ([`crate::hir_builder::expr::coerce::const_int`]), and the two spellings of
//! `1 + 1` must not admit different programs.
//!
//! Sits beside the thematic checkers rather than in the expression
//! dispatcher: `+` alone chooses between three of them by operand type, and
//! that choice is about the operators, not about expression kinds.

use axle_diagnostics::Span;
use axle_hir_core::ops::{ArithOp, BitOp, CmpOp, LogicOp};
use axle_hir_core::ty::HirType;

use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::{HirArraySegment, HirExpr};

use super::{arith, bit, cmp, logic, range};
use crate::error::SemanticError;
use crate::hir_builder::ctx::{Guard, LowerCtx};
use crate::hir_builder::expr::coerce::string_concat;
use crate::hir_builder::expr::{check_null_coalesce, convert_expression, mem};

/// Lower `left <op> right` and route it to the checker `op` names.
pub(crate) fn lower(
    ctx: &mut LowerCtx,
    left: &AstExpression,
    op: &AstBinaryOp,
    right: &AstExpression,
    span: Span,
) -> HirExpr {
    let lhs = convert_expression(ctx, left);
    let rhs = lower_right_operand(ctx, op, &lhs, right);
    apply(ctx, op, lhs, rhs, span)
}

/// The operator table itself: which checker each spelling routes to, over
/// operands that are already lowered.
///
/// Split from [`lower`] because the operands are not always lowered the
/// same way — a constant integer expression flowing into a declared slot
/// lowers each of them with that slot's type
/// ([`coerce::const_int`]) — and the routing must be the same table either
/// way, or the two spellings of `1 + 1` would admit different programs.
pub(crate) fn apply(
    ctx: &mut LowerCtx,
    op: &AstBinaryOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    match op {
        // `+` is overloaded: arith vs string concat. The decision lives in
        // a single helper so the dispatcher itself does *not* mix the two
        // themes.
        AstBinaryOp::Add => route_add(ctx, lhs, rhs, span),

        AstBinaryOp::Sub => arith::check(ctx, ArithOp::Sub, lhs, rhs, span),
        AstBinaryOp::Mul => arith::check(ctx, ArithOp::Mul, lhs, rhs, span),
        AstBinaryOp::Div => arith::check(ctx, ArithOp::Div, lhs, rhs, span),
        AstBinaryOp::Mod => arith::check(ctx, ArithOp::Mod, lhs, rhs, span),

        AstBinaryOp::Eq => cmp::equality(ctx, CmpOp::Eq, lhs, rhs, span),
        AstBinaryOp::NotEq => cmp::equality(ctx, CmpOp::NotEq, lhs, rhs, span),
        AstBinaryOp::StrictEq => cmp::identity(ctx, CmpOp::Eq, lhs, rhs, span),
        AstBinaryOp::StrictNotEq => cmp::identity(ctx, CmpOp::NotEq, lhs, rhs, span),
        AstBinaryOp::Less => cmp::ordering(ctx, CmpOp::Less, lhs, rhs, span),
        AstBinaryOp::LessEq => cmp::ordering(ctx, CmpOp::LessEq, lhs, rhs, span),
        AstBinaryOp::Greater => cmp::ordering(ctx, CmpOp::Greater, lhs, rhs, span),
        AstBinaryOp::GreaterEq => cmp::ordering(ctx, CmpOp::GreaterEq, lhs, rhs, span),

        AstBinaryOp::And => logic::check(ctx, LogicOp::And, lhs, rhs, span),
        AstBinaryOp::Or => logic::check(ctx, LogicOp::Or, lhs, rhs, span),

        AstBinaryOp::BitAnd => bit::check(ctx, BitOp::And, lhs, rhs, span),
        AstBinaryOp::BitOr => bit::check(ctx, BitOp::Or, lhs, rhs, span),
        AstBinaryOp::BitXor => bit::check(ctx, BitOp::Xor, lhs, rhs, span),
        AstBinaryOp::ShiftLeft => bit::check(ctx, BitOp::Shl, lhs, rhs, span),
        AstBinaryOp::ShiftRight => bit::check(ctx, BitOp::Shr, lhs, rhs, span),
        AstBinaryOp::UShiftRight => bit::check(ctx, BitOp::Ushr, lhs, rhs, span),

        AstBinaryOp::Range => range::check(ctx, false, lhs, rhs, span),
        AstBinaryOp::RangeInclusive => range::check(ctx, true, lhs, rhs, span),

        AstBinaryOp::NullCoalesce => check_null_coalesce(ctx, lhs, rhs, span),
    }
}

/// Lower the right operand of `left <op> right`, under what reaching it proves.
///
/// `&&` reaches its right operand only where the left held, `||` only where it
/// did not — the same fact an `if` gives its branches, so it is recorded the
/// same way. Every analysis riding `with_narrowed_guard` gets it at once: the
/// interval that bounds an index, the nullable already peeled, the class an
/// `is` test settled. Every other operator evaluates both sides and narrows
/// nothing.
fn lower_right_operand(
    ctx: &mut LowerCtx,
    op: &AstBinaryOp,
    lhs: &HirExpr,
    right: &AstExpression,
) -> HirExpr {
    match op {
        AstBinaryOp::And => {
            ctx.with_narrowed_guard(lhs, Guard::Holds, |c| convert_expression(c, right))
        }
        AstBinaryOp::Or => {
            ctx.with_narrowed_guard(lhs, Guard::Fails, |c| convert_expression(c, right))
        }
        _ => convert_expression(ctx, right),
    }
}

/// Route a `+` whose operands have already been lowered. A `String`
/// operand selects [`string_concat::concat_two`]; an array operand
/// selects array concatenation ([`collections::build_array_concat`], the
/// same lowering as `[ ...lhs, ...rhs ]`); otherwise the operands are
/// numeric and the call lands on [`arith::check`] for an arith-add.
/// Centralising this here keeps thematic concerns out of the dispatcher's
/// `match` arm — adding a new "+" overload only edits this single function.
fn route_add(ctx: &mut LowerCtx, lhs: HirExpr, rhs: HirExpr, span: Span) -> HirExpr {
    if matches!(lhs.ty, HirType::String) || matches!(rhs.ty, HirType::String) {
        return string_concat::concat_two(ctx, lhs, rhs, span);
    }
    let lhs_arr = mem::array_concat::array_source_elem(&lhs.ty).is_some();
    let rhs_arr = mem::array_concat::array_source_elem(&rhs.ty).is_some();
    if lhs_arr || rhs_arr {
        // `T[] + T[]` is `[ ...lhs, ...rhs ]`. Exactly one array operand is
        // a type error (E0736 on the non-array side) — `+` is not defined
        // between an array and a scalar.
        if lhs_arr && rhs_arr {
            return mem::array_concat::build_array_concat(
                ctx,
                vec![HirArraySegment::Spread(lhs), HirArraySegment::Spread(rhs)],
                span,
            );
        }
        let non_array = if lhs_arr { &rhs.ty } else { &lhs.ty };
        let found = ctx.pretty_type(non_array);
        ctx.err(SemanticError::spread_operand_not_array(&found, span));
        return ctx.make_error(span, HirType::Error);
    }
    arith::check(ctx, ArithOp::Add, lhs, rhs, span)
}
