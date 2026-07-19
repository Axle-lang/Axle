//! Short-circuit logical operators: `&& ||`.
//!
//! Kept separate from `BitBinary` because codegen must emit a
//! branching pattern, not a bitwise op.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirLogicBinary, HirType, LogicOp};

pub(crate) fn check(
    ctx: &mut LowerCtx,
    op: LogicOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    // Both operands of `&&` / `||` must be bool — short-circuit lowering
    // assumes a bool condition on each side. An already-errored subtree
    // (`Unit` / `Error`) is treated as "already diagnosed" so a single
    // upstream fault doesn't spawn a parasitic `logic_non_bool` on
    // `<error>` — same discipline as `arith` / `bit`.
    if !is_bool_or_deferred(&lhs.ty) {
        let found = ctx.pretty_type(&lhs.ty);
        ctx.err(SemanticError::logic_non_bool("left", &found, lhs.span));
    }
    if !is_bool_or_deferred(&rhs.ty) {
        let found = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::logic_non_bool("right", &found, rhs.span));
    }
    ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::LogicBinary(HirLogicBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

/// Accept `Bool` and the already-diagnosed placeholders (`Unit` /
/// `Error`) so a failed subtree doesn't trigger a second, parasitic
/// `logic_non_bool` diagnostic.
fn is_bool_or_deferred(ty: &HirType) -> bool {
    matches!(ty, HirType::Bool | HirType::Unit | HirType::Error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_builder::expr::leaves::literals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn and_returns_bool() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::bool_literal(&mut ctx, true, sp());
        let rhs = literals::bool_literal(&mut ctx, false, sp());
        let e = check(&mut ctx, LogicOp::And, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert!(matches!(
            e.kind,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                ..
            })
        ));
    }

    /// `1 && true` — a non-bool operand must surface `logic_non_bool`.
    #[test]
    fn test_logic_and_non_bool_operand_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::bool_literal(&mut ctx, true, sp());
        let _ = check(&mut ctx, LogicOp::And, lhs, rhs, sp());
        assert_eq!(
            ctx.errors.len(),
            1,
            "exactly one logic_non_bool for the int LHS, got {:?}",
            ctx.errors
        );
    }

    /// An already-errored operand (`HirType::Error`) must NOT spawn a
    /// second parasitic `logic_non_bool` diagnostic.
    #[test]
    fn test_logic_and_errored_operand_does_not_cascade() {
        let mut ctx = LowerCtx::new();
        let lhs = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::Error,
            HirExprKind::Error,
        );
        let rhs = literals::bool_literal(&mut ctx, true, sp());
        let _ = check(&mut ctx, LogicOp::And, lhs, rhs, sp());
        assert!(
            ctx.errors.is_empty(),
            "errored operand must not cascade a logic_non_bool, got {:?}",
            ctx.errors
        );
    }
}
