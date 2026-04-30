//! HIR constant-folding pass.
//!
//! Walks every `HirExpr` after lowering and replaces pure literal
//! arithmetic trees with their evaluated `IntLiteral`. The work is
//! delegated to [`int_eval::try_eval`] so the same overflow /
//! div-by-zero rules that drive the let-binding overflow check
//! also gate which expressions are folded — anything `try_eval`
//! refuses to evaluate stays in the HIR untouched.
//!
//! Audit `axle_unfinished_audit.md` §13.1: at -O0 LLVM doesn't run
//! the SimplifyCFG / InstCombine passes that would normally erase
//! `add i32 2, 3` early, so the HIR-level fold visibly shrinks
//! the emitted IR for debug builds. At -O1+ the pass is a no-op
//! on the optimiser's behalf — it just keeps the `--emit=hir`
//! output readable.

use super::int_eval;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind, HirProgram, HirType};

/// Public entry point: fold every literal arithmetic tree in
/// `program` to a single `IntLiteral`.
pub fn fold_program(program: &mut HirProgram) {
    let mut folder = ConstFolder;
    folder.visit_program(program);
}

struct ConstFolder;

impl HirVisitMut for ConstFolder {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Walk children first — `try_eval` is recursive itself, but
        // folding bottom-up means inner sub-trees are simplified
        // before outer evaluation, so a partially-foldable tree like
        // `(2 + 3) + dynamic` still benefits from the inner fold
        // even when the outer add can't collapse.
        walk_hir_expr_mut(self, expr);
        try_fold_in_place(expr);
    }
}

/// Replace `expr` with a single `IntLiteral` when [`int_eval::try_eval`]
/// can produce a value AND the expression's HIR type is one of the
/// integer types we trust the literal-with-target lowerer to widen
/// later. Float / non-numeric branches fall through unchanged.
fn try_fold_in_place(expr: &mut HirExpr) {
    if !is_foldable_target(&expr.ty) {
        return;
    }
    if matches!(expr.kind, HirExprKind::IntLiteral(_)) {
        return;
    }
    let Some(value) = int_eval::try_eval(expr) else {
        return;
    };
    if !int_eval::limits::fits(value, &expr.ty) {
        // Out-of-range fold would silently change semantics; leave
        // the original tree so the let-binding overflow check
        // (or codegen) reports the issue at the right span.
        return;
    }
    expr.kind = HirExprKind::IntLiteral(value);
}

/// Folding is only safe when the expression's declared type is a
/// signed integer we can store as `IntLiteral` without losing
/// information. Booleans, floats, and user types stay untouched.
fn is_foldable_target(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{ArithOp, HirArithBinary, HirNodeId};

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    #[test]
    fn literal_arith_collapses() {
        let mut e = add(lit(2), lit(3));
        try_fold_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(5)));
    }

    #[test]
    fn nested_literal_arith_collapses() {
        // (2 + 3) + 4 → walk_mut folds (2+3) → 5, then 5+4 → 9.
        let mut e = add(add(lit(2), lit(3)), lit(4));
        ConstFolder.visit_expr(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(9)));
    }

    #[test]
    fn overflow_skips_fold() {
        // i8::MAX + 1 = 128 doesn't fit i8 — leave the tree alone.
        let mut e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I8,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I8,
                    HirExprKind::IntLiteral(127),
                )),
                rhs: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I8,
                    HirExprKind::IntLiteral(1),
                )),
            }),
        );
        try_fold_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn already_a_literal_is_left_alone() {
        let mut e = lit(42);
        try_fold_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(42)));
    }
}
