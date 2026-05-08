//! Strength-reduction HIR transform.
//!
//! Audit item 3.3.5. Rewrites a small set of arithmetic shapes
//! whose canonical bit-level equivalent costs strictly less:
//!
//! * `Mul(x, 2^n)` → `Shl(x, n)` (signed widths only — Axle has no
//!   unsigned integers today).
//! * `Div(x, 2^n)` is intentionally **NOT** applied: signed
//!   integer division rounds toward zero, while `ashr` rounds
//!   toward negative infinity. LLVM's instcombine handles the safe
//!   sub-cases at -O1+.
//! * `Mod(x, 2^n)` is also NOT applied for signed types — same
//!   rounding asymmetry. The existing `srem_abs_peephole` covers
//!   the `(x % k).abs()` shape post-codegen.
//!
//! At -O0 LLVM does not run instcombine, so the HIR-level rewrite
//! is the only path that surfaces the cheaper instruction. At -O1+
//! the pass is a no-op for the optimiser's benefit — the rewrite
//! ends up identical to what instcombine would emit.

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    ArithOp, BitOp, HirBitBinary, HirExpr, HirExprKind, HirNodeId, HirProgram, HirType,
};

/// Public entry: apply strength reduction across every function in
/// `program`.
pub fn run(program: &mut HirProgram) {
    let mut sr = StrengthReducer;
    sr.visit_program(program);
}

struct StrengthReducer;

impl HirVisitMut for StrengthReducer {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        try_rewrite_in_place(expr);
    }
}

fn try_rewrite_in_place(expr: &mut HirExpr) {
    let HirExprKind::ArithBinary(ab) = &expr.kind else {
        return;
    };
    if !matches!(ab.op, ArithOp::Mul) {
        return;
    }
    if !matches!(
        expr.ty,
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64
    ) {
        return;
    }
    // Pick the literal side. Multiplication is commutative for the
    // primitives we reach here, so try `rhs` first then `lhs`.
    let (var_side, lit_value) = match (literal_int(&ab.rhs), literal_int(&ab.lhs)) {
        (Some(v), _) => (ab.lhs.clone(), v),
        (None, Some(v)) => (ab.rhs.clone(), v),
        _ => return,
    };
    if lit_value <= 0 {
        return;
    }
    let value = lit_value as u64;
    if !value.is_power_of_two() {
        return;
    }
    let shift = value.trailing_zeros() as i64;
    let lit_ty = expr.ty.clone();
    let shift_span = Span::Inherited {
        from: expr.span.primary(),
        reason: SyntheticReason::StrengthReduce,
    };
    let shift_lit = HirExpr::new(
        HirNodeId::new(0),
        shift_span,
        lit_ty,
        HirExprKind::IntLiteral(shift),
    );
    let bit = HirBitBinary {
        op: BitOp::Shl,
        lhs: var_side,
        rhs: Box::new(shift_lit),
    };
    expr.kind = HirExprKind::BitBinary(bit);
}

fn literal_int(expr: &HirExpr) -> Option<i64> {
    if let HirExprKind::IntLiteral(v) = &expr.kind {
        Some(*v)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::{HirArithBinary, HirNodeId, LocalId};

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

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::ArithBinary(HirArithBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    #[test]
    fn mul_by_power_of_two_becomes_shl() {
        let mut e = arith(ArithOp::Mul, var(), lit(8), HirType::I32);
        try_rewrite_in_place(&mut e);
        match &e.kind {
            HirExprKind::BitBinary(bb) => {
                assert!(matches!(bb.op, BitOp::Shl));
                assert!(matches!(bb.rhs.kind, HirExprKind::IntLiteral(3)));
            }
            _ => panic!("expected BitBinary"),
        }
    }

    #[test]
    fn mul_by_three_stays_unchanged() {
        let mut e = arith(ArithOp::Mul, var(), lit(3), HirType::I32);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn add_is_never_rewritten() {
        let mut e = arith(ArithOp::Add, var(), lit(8), HirType::I32);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn float_mul_is_left_alone() {
        let mut e = arith(ArithOp::Mul, var(), lit(8), HirType::F32);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }
}
