//! HIR peephole optimisations.
//!
//! Catalogue of small, locally-checkable rewrites whose canonical
//! form is strictly cheaper. Each pattern runs in
//! `try_rewrite_in_place` on a single `HirExpr`; the visitor walks
//! children first so nested patterns get folded bottom-up in one
//! pass — `(x + 0) * 1` collapses to `x` because the inner `+0`
//! is rewritten before the outer `*1` is examined.
//!
//! Patterns recognised (integer-typed unless noted):
//!
//!   * `x + 0`, `0 + x`               → `x`
//!   * `x - 0`                        → `x`
//!   * `x * 1`, `1 * x`               → `x`
//!   * `x * 0`, `0 * x`               → `0`
//!   * `x / 1`                        → `x`
//!   * `x % 1`                        → `0`  (when `x` is pure)
//!   * `x | 0`, `x ^ 0`               → `x`
//!   * `x & 0`                        → `0`
//!   * `x << 0`, `x >> 0`             → `x`
//!   * `c ? x : x`                    → `x`  (when `c` is pure, branches equal)
//!   * `x ^ x`, `x - x`               → `0`  (when `x` is a pure leaf)
//!   * `x & x`, `x | x`               → `x`  (idem)
//!   * `x == x`                       → `true`  (non-float operands; idem)
//!   * `x != x`                       → `false` (non-float operands; idem)
//!   * `!!b`                          → `b`  (bool double-negation)
//!
//! Comparison folds (`x == x`, `x != x`, and the `!(x < y)` →
//! `x >= y` inversion) are gated to non-float operands: IEEE NaN makes
//! `x == x` false and `x != x` true, so float self-comparisons and
//! float `!(cmp)` are left for codegen to emit with the correct
//! ordered / unordered `fcmp` predicate.
//!
//! The catalogue intentionally stops at simplifications LLVM's
//! instcombine also performs at -O1+. The HIR-level rewrite matters for
//! -O0 IR clarity / bench parity: it catches identity shapes (`x * 1`,
//! `x + 0`) whose operand is a variable, which the const-folder leaves
//! alone because neither side is itself a literal.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{ArithOp, BitOp, CmpOp, HirExpr, HirExprKind, HirProgram, HirType, UnaryOp};

pub(super) fn run(program: &mut HirProgram) {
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
    // `c ? x : x` → `x`, regardless of result type — handled before the
    // type gates because a ternary carries its branches' type, not bool.
    // Sound only when the branches are the same pure leaf (the value is
    // unconditionally `x`) and the condition is side-effect-free (so
    // dropping its evaluation observes nothing).
    if let HirExprKind::Ternary(cond) = &expr.kind {
        if cond.then_expr.same_pure_leaf(&cond.else_expr) && is_droppable_arith(&cond.cond) {
            *expr = (*cond.then_expr).clone();
        }
        return;
    }
    // Bool-typed patterns first — `x == x` / `x != x` / `!!b` produce
    // booleans irrespective of operand type.
    if matches!(expr.ty, HirType::Bool) {
        try_rewrite_bool_pattern(expr);
        return;
    }
    if !expr.ty.is_integer() {
        return;
    }
    // `matches!` (not `match &expr.kind`) so the discriminant check
    // releases its borrow before the rewriter takes `&mut expr`.
    if matches!(expr.kind, HirExprKind::ArithBinary(_)) {
        rewrite_arith(expr);
    } else if matches!(expr.kind, HirExprKind::BitBinary(_)) {
        rewrite_bitwise(expr);
    }
}

/// Integer arithmetic identities — `x+0`, `x-0`, `x*1`, and (only when
/// the erased side is pure) `x*0` / `x-x`. Mutates `expr` in place;
/// no-op when no identity matches. Caller guarantees `ArithBinary`.
fn rewrite_arith(expr: &mut HirExpr) {
    let HirExprKind::ArithBinary(ab) = &expr.kind else {
        return;
    };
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
        // x - x → 0  (when `x` is a pure leaf — otherwise the shared
        // subtree may have a side effect we'd evaluate twice or never)
        ArithOp::Sub if ab.lhs.same_pure_leaf(&ab.rhs) => {
            expr.kind = HirExprKind::IntLiteral(0);
        }
        // x * 1 / 1 * x → x
        ArithOp::Mul if rhs_one => *expr = (*ab.lhs).clone(),
        ArithOp::Mul if lhs_one => *expr = (*ab.rhs).clone(),
        // x / 1 → x  (a divisor of 1 never traps)
        ArithOp::Div if rhs_one => *expr = (*ab.lhs).clone(),
        // x % 1 → 0  (only when the dividend is pure — else its
        // evaluation, e.g. a bound check, must be preserved)
        ArithOp::Mod if rhs_one && is_droppable_arith(&ab.lhs) => {
            expr.kind = HirExprKind::IntLiteral(0);
        }
        // x * 0 / 0 * x → 0  (only when the surviving side is pure —
        // otherwise we'd erase a side effect)
        ArithOp::Mul if rhs_zero && is_droppable_arith(&ab.lhs) => {
            expr.kind = HirExprKind::IntLiteral(0);
        }
        ArithOp::Mul if lhs_zero && is_droppable_arith(&ab.rhs) => {
            expr.kind = HirExprKind::IntLiteral(0);
        }
        _ => {}
    }
}

/// Integer bitwise identities — `x|0`, `x^0`, `x<<0`, `x>>0`, idempotent
/// `x&x` / `x|x`, and (only when the erased side is pure) `x&0` / `x^x`.
/// Mutates `expr` in place; no-op otherwise. Caller guarantees `BitBinary`.
fn rewrite_bitwise(expr: &mut HirExpr) {
    let HirExprKind::BitBinary(bb) = &expr.kind else {
        return;
    };
    let op = bb.op;
    let rhs_zero = literal_eq(&bb.rhs, 0);
    let lhs_zero = literal_eq(&bb.lhs, 0);
    match op {
        // x | 0 / 0 | x → x ; x ^ 0 / 0 ^ x → x
        BitOp::Or | BitOp::Xor if rhs_zero => *expr = (*bb.lhs).clone(),
        BitOp::Or | BitOp::Xor if lhs_zero => *expr = (*bb.rhs).clone(),
        // x & 0 → 0 (when LHS pure); 0 & x → 0 (when RHS pure)
        BitOp::And if rhs_zero && is_droppable_arith(&bb.lhs) => {
            expr.kind = HirExprKind::IntLiteral(0);
        }
        BitOp::And if lhs_zero && is_droppable_arith(&bb.rhs) => {
            expr.kind = HirExprKind::IntLiteral(0);
        }
        // x << 0 / x >> 0 / x >>> 0 → x  (shifts by 0 are identity)
        BitOp::Shl | BitOp::Shr | BitOp::Ushr if rhs_zero => *expr = (*bb.lhs).clone(),
        // x ^ x → 0  (when `x` is a pure leaf)
        BitOp::Xor if bb.lhs.same_pure_leaf(&bb.rhs) => {
            expr.kind = HirExprKind::IntLiteral(0);
        }
        // x & x → x , x | x → x  (idem)
        BitOp::And | BitOp::Or if bb.lhs.same_pure_leaf(&bb.rhs) => {
            *expr = (*bb.lhs).clone();
        }
        _ => {}
    }
}

/// Bool-typed peepholes: `!!b` → `b`, `x == x` → `true`,
/// `x != x` → `false`. Kept separate from the integer dispatch so
/// the `expr.ty` gate up front documents which arm is reachable.
fn try_rewrite_bool_pattern(expr: &mut HirExpr) {
    // `!CmpBinary(op, x, y)` → `CmpBinary(invert(op), x, y)` — cheaper
    // than emitting `xor i1 ..., true` after the cmp. Done before the
    // `!!b` collapse so a `!(!cmp)` shape (rare but possible) folds
    // in two bottom-up visits.
    if let HirExprKind::Unary(outer) = &expr.kind {
        if matches!(outer.op, UnaryOp::LogicalNot) {
            // Float operands are excluded: De Morgan inversion is unsound
            // under IEEE NaN ordering — `!(x < y)` is true when `x` is NaN,
            // but the inverted `x >= y` (ordered) is false. A `!(floatcmp)`
            // falls through and codegen emits `fcmp + xor i1`, which is
            // correct. Integer comparisons invert freely.
            if let HirExprKind::CmpBinary(inner) = &outer.operand.kind {
                if !inner.unified_ty.is_float() {
                    let inverted = invert_cmp(inner.op);
                    let lhs = inner.lhs.clone();
                    let rhs = inner.rhs.clone();
                    let unified_ty = inner.unified_ty.clone();
                    expr.kind = HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
                        signedness: axle_hir::ScalarSignedness::default(),
                        op: inverted,
                        lhs,
                        rhs,
                        unified_ty,
                    });
                    return;
                }
            }
        }
    }
    match &expr.kind {
        // !!b — `Unary { op: Not, operand: Unary { op: Not, .. } }`
        HirExprKind::Unary(outer) if matches!(outer.op, UnaryOp::LogicalNot) => {
            if let HirExprKind::Unary(inner) = &outer.operand.kind {
                if matches!(inner.op, UnaryOp::LogicalNot) {
                    *expr = (*inner.operand).clone();
                }
            }
        }
        // Reflexive fold is sound only for non-float operands: when `x`
        // is NaN, `x == x` is false and `x != x` is true, so folding to
        // `true` / `false` would be wrong. Float self-comparisons fall
        // through to codegen's `fcmp oeq` / `fcmp une`.
        HirExprKind::CmpBinary(cb)
            if cb.lhs.same_pure_leaf(&cb.rhs) && !cb.unified_ty.is_float() =>
        {
            match cb.op {
                CmpOp::Eq => expr.kind = HirExprKind::BoolLiteral(true),
                CmpOp::NotEq => expr.kind = HirExprKind::BoolLiteral(false),
                // `x < x` / `x <= x` / etc. left to const_fold or instcombine.
                _ => {}
            }
        }
        _ => {}
    }
}

/// Invert a comparison operator. `<` → `>=`, `==` → `!=`, etc. Used
/// to fold `!(x < y)` into `x >= y` so codegen emits a single `icmp
/// sge` instead of `icmp slt + xor i1 1`.
fn invert_cmp(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Eq => CmpOp::NotEq,
        CmpOp::NotEq => CmpOp::Eq,
        CmpOp::Less => CmpOp::GreaterEq,
        CmpOp::LessEq => CmpOp::Greater,
        CmpOp::Greater => CmpOp::LessEq,
        CmpOp::GreaterEq => CmpOp::Less,
    }
}

fn literal_eq(expr: &HirExpr, target: i64) -> bool {
    expr.as_int_literal() == Some(target)
}

/// `true` iff `expr` may be discarded unevaluated by an erasing rewrite
/// (`x * 0`, `x & 0`, `x % 1`, `c ? x : x`).
///
/// It is the `is_pure_arith_leaf` whitelist (literals / locals / params /
/// `self`, recursive over `Unary` / `ArithBinary` / `CmpBinary` /
/// `BitBinary`) with one extra refusal: any integer `Div` / `Mod`. Those
/// abort the program on a zero divisor (or the `INT_MIN / -1` overflow
/// pair) — a defined, observable effect — so a tree carrying one must be
/// kept even when its arithmetic value is provably unused. The identity
/// rewrites that *keep* their operand (`x + 0`, `x * 1`, …) stay on the
/// weaker `is_pure_arith_leaf`, which the inliner also shares.
fn is_droppable_arith(expr: &HirExpr) -> bool {
    match &expr.kind {
        // A `Div` / `Mod` can trap; refuse it regardless of operands.
        HirExprKind::ArithBinary(ab) if matches!(ab.op, ArithOp::Div | ArithOp::Mod) => false,
        // Otherwise a droppable node is a trivial-leaf shape whose
        // operands are themselves droppable (so a nested `Div` / `Mod`
        // deeper in the tree is still caught). A shape outside the
        // trivial-leaf whitelist (`Call`, `Index`, …) is `None` → refused.
        _ => expr
            .trivial_leaf_children()
            .is_some_and(|children| children.into_iter().all(is_droppable_arith)),
    }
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
                signedness: axle_hir::ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
            }),
        )
    }

    fn local_of(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn cmp_expr(op: CmpOp, unified_ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
                signedness: axle_hir::ScalarSignedness::default(),
                op,
                lhs: Box::new(local_of(unified_ty.clone())),
                rhs: Box::new(local_of(unified_ty.clone())),
                unified_ty,
            }),
        )
    }

    #[test]
    fn int_self_eq_folds_to_true() {
        let mut e = cmp_expr(CmpOp::Eq, HirType::I32);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BoolLiteral(true)));
    }

    #[test]
    fn int_self_neq_folds_to_false() {
        let mut e = cmp_expr(CmpOp::NotEq, HirType::I32);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BoolLiteral(false)));
    }

    // `x == x` / `x != x` must NOT fold for floats: NaN makes the
    // reflexive identities false / true respectively.
    #[test]
    fn float_self_eq_is_not_folded() {
        let mut e = cmp_expr(CmpOp::Eq, HirType::F64);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::CmpBinary(_)));
    }

    #[test]
    fn float_self_neq_is_not_folded() {
        let mut e = cmp_expr(CmpOp::NotEq, HirType::F64);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::CmpBinary(_)));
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
    fn mul_zero_does_not_erase_div_trap() {
        // `(a / b) * 0` must NOT fold to 0: the divide aborts on `b == 0`
        // (a defined effect), so dropping the dividend would erase it.
        let b = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        );
        let div = arith(ArithOp::Div, var(), b);
        let mut e = arith(ArithOp::Mul, div, lit(0));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn and_zero_does_not_erase_mod_trap() {
        // `(a % b) & 0` must NOT fold to 0 for the same reason.
        let b = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        );
        let rem = arith(ArithOp::Mod, var(), b);
        let mut e = bit(BitOp::And, rem, lit(0));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BitBinary(_)));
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
    fn div_by_one_is_identity() {
        let mut e = arith(ArithOp::Div, var(), lit(1));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn mod_by_one_is_zero_when_dividend_pure() {
        let mut e = arith(ArithOp::Mod, var(), lit(1));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(0)));
    }

    #[test]
    fn div_by_two_is_left_alone() {
        let mut e = arith(ArithOp::Div, var(), lit(2));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn ternary_equal_pure_branches_collapses() {
        // `c ? r0 : r0` (c a pure leaf) → `r0`.
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::Local(LocalId::new(9)),
        );
        let mut e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Ternary(axle_hir::HirConditional {
                cond: Box::new(cond),
                then_expr: Box::new(var()),
                else_expr: Box::new(var()),
            }),
        );
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn add_three_is_left_alone() {
        let mut e = arith(ArithOp::Add, var(), lit(3));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn xor_self_collapses_to_zero() {
        let mut e = bit(BitOp::Xor, var(), var());
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(0)));
    }

    #[test]
    fn sub_self_collapses_to_zero() {
        let mut e = arith(ArithOp::Sub, var(), var());
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(0)));
    }

    #[test]
    fn and_self_is_identity() {
        let mut e = bit(BitOp::And, var(), var());
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn or_self_is_identity() {
        let mut e = bit(BitOp::Or, var(), var());
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn distinct_locals_do_not_collapse() {
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        );
        let mut e = bit(BitOp::Xor, lhs, rhs);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BitBinary(_)));
    }
}
