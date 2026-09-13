//! Bool-literal folds — the arms of the parent [`super`] catalogue where
//! one operand is a `true` / `false` literal and the other survives it.
//! A sibling of the peephole catalogue, extracted to keep each file
//! single-responsibility.
//!
//! Entry: any bool-typed `HirExpr` the parent dispatcher hands to
//! [`fold_compare`] / [`fold_short_circuit`]. Exit: the node is the
//! surviving operand, its negation, or the absorbing literal when the
//! pattern matched; otherwise untouched.

use axle_hir::{CmpOp, HirExpr, HirExprKind, HirType, HirUnaryExpr, LogicOp, UnaryOp};

use crate::hir_passes::peephole::is_droppable_arith;

/// `b == true` / `b != false` → `b`; `b == false` / `b != true` → `!b`.
/// Bool operands are exactly `{0, 1}`, so no NaN gate applies. Only the
/// literal side is erased, so no purity gate applies either. Returns
/// whether the rewrite fired.
pub(super) fn fold_compare(expr: &mut HirExpr) -> bool {
    let HirExprKind::CmpBinary(cb) = &expr.kind else {
        return false;
    };
    if !matches!(cb.unified_ty, HirType::Bool) {
        return false;
    }
    // Two literals is `const_fold`'s business, not ours.
    let (literal, other) = match (value_of(&cb.lhs), value_of(&cb.rhs)) {
        (Some(_), Some(_)) => return false,
        (Some(v), None) => (v, &cb.rhs),
        (None, Some(v)) => (v, &cb.lhs),
        (None, None) => return false,
    };
    // `== true` and `!= false` keep the operand; the other two negate it.
    let keeps_operand = match cb.op {
        CmpOp::Eq => literal,
        CmpOp::NotEq => !literal,
        // Ordered comparison of bools is never lowered by sema.
        _ => return false,
    };
    let other = (**other).clone();
    expr.kind = if keeps_operand {
        other.kind
    } else {
        HirExprKind::Unary(HirUnaryExpr {
            op: UnaryOp::LogicalNot,
            operand: Box::new(other),
        })
    };
    true
}

/// `b && true` / `b || false` → `b`, and `b && false` / `b || true` →
/// the absorbing literal. The absorbing direction erases `b` unevaluated,
/// so it is gated on `b` being droppable — `&&` / `||` short-circuit, but
/// the *left* operand always runs. Returns whether the rewrite fired.
pub(super) fn fold_short_circuit(expr: &mut HirExpr) -> bool {
    let HirExprKind::LogicBinary(lb) = &expr.kind else {
        return false;
    };
    // Fold on the right operand only: the left one is always evaluated,
    // so `true && b` keeps `b` but must not drop the (already-run) left.
    let Some(rhs) = value_of(&lb.rhs) else {
        return false;
    };
    let identity = match lb.op {
        LogicOp::And => true,
        LogicOp::Or => false,
    };
    if rhs == identity {
        // `b && true` / `b || false` → `b`
        *expr = (*lb.lhs).clone();
        return true;
    }
    // `b && false` → `false` / `b || true` → `true`, only when dropping
    // `b`'s evaluation observes nothing.
    if is_droppable_arith(&lb.lhs) {
        expr.kind = HirExprKind::BoolLiteral(rhs);
        return true;
    }
    false
}

/// The literal value of a `BoolLiteral` node, or `None` for anything else.
fn value_of(expr: &HirExpr) -> Option<bool> {
    match expr.kind {
        HirExprKind::BoolLiteral(v) => Some(v),
        _ => None,
    }
}
