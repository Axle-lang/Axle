//! HIR peephole optimisations.
//!
//! Audit item 3.3.6. Catalogue of small, locally-checkable rewrites
//! whose canonical form is strictly cheaper. Each pattern runs in
//! `try_rewrite_in_place` on a single `HirExpr`; the visitor walks
//! children first so nested patterns get folded bottom-up in one
//! pass — `(x + 0) * 1` collapses to `x` because the inner `+0`
//! is rewritten before the outer `*1` is examined.
//!
//! Patterns implemented today (integer-typed unless noted):
//!
//!   * `x + 0`, `0 + x`               → `x`
//!   * `x - 0`                        → `x`
//!   * `x * 1`, `1 * x`               → `x`
//!   * `x * 0`, `0 * x`               → `0`
//!   * `x | 0`, `x ^ 0`               → `x`
//!   * `x & 0`                        → `0`
//!   * `x << 0`, `x >> 0`             → `x`
//!   * `!!b`                          → `b` (covered by const_fold today;
//!                                       kept as a comment for the
//!                                       future double-negation walker)
//!
//! The catalogue intentionally stops at simplifications LLVM's
//! instcombine also performs at -O1+. The HIR-level rewrite matters
//! for -O0 IR clarity / bench parity (the `fewer-permission-prompts`
//! sample in particular ships with a lot of `* 1` shapes that the
//! const-folder rejects because the operand isn't itself a literal).

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{ArithOp, BitOp, HirExpr, HirExprKind, HirProgram, HirType};

pub fn run(program: &mut HirProgram) {
    let mut p = Peephole;
    p.visit_program(program);
}

struct Peephole;

impl HirVisitMut for Peephole {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Walk children first so nested patterns fold bottom-up.
        walk_hir_expr_mut(self, expr);
        try_rewrite_in_place(expr);
    }
}

fn try_rewrite_in_place(expr: &mut HirExpr) {
    if !is_integer_ty(&expr.ty) {
        return;
    }
    match &expr.kind {
        HirExprKind::ArithBinary(ab) => {
            let op = ab.op;
            let lhs_zero = literal_eq(&ab.lhs, 0);
            let rhs_zero = literal_eq(&ab.rhs, 0);
            let lhs_one = literal_eq(&ab.lhs, 1);
            let rhs_one = literal_eq(&ab.rhs, 1);
            match op {
                // x + 0 / 0 + x → x
                ArithOp::Add if rhs_zero => *expr = (*ab.lhs).clone(),
                ArithOp::Add if lhs_zero => *expr = (*ab.rhs).clone(),
                // x - 0 → x  (but not 0 - x — that's negation)
                ArithOp::Sub if rhs_zero => *expr = (*ab.lhs).clone(),
                // x * 1 / 1 * x → x
                ArithOp::Mul if rhs_one => *expr = (*ab.lhs).clone(),
                ArithOp::Mul if lhs_one => *expr = (*ab.rhs).clone(),
                // x * 0 / 0 * x → 0  (only when the surviving side is
                // pure — otherwise we'd erase a side effect)
                ArithOp::Mul if rhs_zero && is_side_effect_free(&ab.lhs) => {
                    expr.kind = HirExprKind::IntLiteral(0);
                }
                ArithOp::Mul if lhs_zero && is_side_effect_free(&ab.rhs) => {
                    expr.kind = HirExprKind::IntLiteral(0);
                }
                _ => {}
            }
        }
        HirExprKind::BitBinary(bb) => {
            let op = bb.op;
            let rhs_zero = literal_eq(&bb.rhs, 0);
            let lhs_zero = literal_eq(&bb.lhs, 0);
            match op {
                // x | 0 / 0 | x → x ; x ^ 0 / 0 ^ x → x
                BitOp::Or | BitOp::Xor if rhs_zero => *expr = (*bb.lhs).clone(),
                BitOp::Or | BitOp::Xor if lhs_zero => *expr = (*bb.rhs).clone(),
                // x & 0 → 0 (when LHS pure); 0 & x → 0 (when RHS pure)
                BitOp::And if rhs_zero && is_side_effect_free(&bb.lhs) => {
                    expr.kind = HirExprKind::IntLiteral(0);
                }
                BitOp::And if lhs_zero && is_side_effect_free(&bb.rhs) => {
                    expr.kind = HirExprKind::IntLiteral(0);
                }
                // x << 0 / x >> 0 → x  (shifts by 0 are identity)
                BitOp::Shl | BitOp::Shr if rhs_zero => *expr = (*bb.lhs).clone(),
                _ => {}
            }
        }
        _ => {}
    }
}

fn is_integer_ty(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64 | HirType::Bool | HirType::Char
    )
}

fn literal_eq(expr: &HirExpr, target: i64) -> bool {
    matches!(&expr.kind, HirExprKind::IntLiteral(v) if *v == target)
}

/// Conservative purity check: only literals / locals / params / `this`
/// qualify. We deliberately reject `Field` / `Index` / `Call` /
/// `Unary` because dropping them on the floor inside `x * 0` would
/// erase a possibly-side-effecting evaluation (a `Call`, a bound
/// check, …). Pure arith / bit subtrees over those leaves do
/// qualify recursively.
fn is_side_effect_free(expr: &HirExpr) -> bool {
    expr.is_pure_arith_leaf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirBitBinary, HirNodeId, LocalId};

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn var() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    fn bit(op: BitOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::BitBinary(HirBitBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    #[test]
    fn add_zero_is_identity() {
        let mut e = arith(ArithOp::Add, var(), lit(0));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn mul_one_is_identity() {
        let mut e = arith(ArithOp::Mul, lit(1), var());
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn mul_zero_collapses_when_other_is_pure() {
        let mut e = arith(ArithOp::Mul, var(), lit(0));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(0)));
    }

    #[test]
    fn shl_zero_is_identity() {
        let mut e = bit(BitOp::Shl, var(), lit(0));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn or_zero_is_identity() {
        let mut e = bit(BitOp::Or, var(), lit(0));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn and_zero_is_zero_when_other_pure() {
        let mut e = bit(BitOp::And, var(), lit(0));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(0)));
    }

    #[test]
    fn add_three_is_left_alone() {
        let mut e = arith(ArithOp::Add, var(), lit(3));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }
}
