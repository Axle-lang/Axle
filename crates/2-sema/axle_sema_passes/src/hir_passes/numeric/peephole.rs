//! HIR peephole optimisations.
//!
//! A catalogue of small, locally-checkable rewrites whose canonical form is
//! strictly cheaper, applied in [`try_rewrite_in_place`] on one [`HirExpr`].
//! The visitor walks children first, so nested patterns fold bottom-up in a
//! single pass (`(x + 0) * 1` collapses to `x`). A rewrite that *drops* an
//! operand is purity-gated; the comparison and negation folds carry the
//! non-float gate.
//!
//! Each rewrite is local: it sees one node and its immediate children, never a
//! block or a dataflow fact, so the catalogue is safe to apply anywhere and its
//! cost is one bottom-up visit. That locality is also its limit — an identity
//! needing a dominance or availability argument belongs to a pass that carries
//! one, not here. The float gate is the one place a rewrite would be unsound on a
//! *value* rather than an effect: reassociating or reordering IEEE arithmetic
//! changes the result, so every arm that would is restricted to non-float
//! operands.
//!
//! # The catalogue
//!
//! - **Arithmetic identities** on integers: `x + 0`, `x - 0`, `x * 1`, `x / 1`,
//!   `0 - x` → `-x`; and, only when the erased side is a pure leaf, `x - x`,
//!   `x * 0`, `x % 1` → `0`.
//! - **Bitwise identities**: `x | 0`, `x ^ 0`, `x & -1`, `x << 0` / `x >> 0` →
//!   `x`; the idempotent `x & x` / `x | x` → `x`; and, purity-gated, `x & 0`,
//!   `x | -1`, `x ^ x`. `-1` is the all-ones mask at every gated width, since an
//!   `IntLiteral` is stored sign-extended.
//! - **Involutions**: `-(-x)` and `~(~x)` → `x`, both exact for wrapping integers
//!   and for IEEE floats (the sign bit flips twice, so NaN payloads and ±0.0
//!   survive bit-for-bit).
//! - **Bool patterns**: `!!b` → `b`, the reflexive comparison family, a comparison
//!   against a bool literal, the short-circuit identities, and `!(x < y)` →
//!   `x >= y` — integer comparisons only, since De Morgan is unsound under IEEE
//!   NaN ordering and a float `!(fcmp)` correctly falls through to `fcmp + xor`.
//! - **`c ? x : x` → `x`** when both branches are the same pure leaf and the
//!   condition is side-effect-free.
//! - **`x ?? c`** is marked `branchless` when the fallback `c` is droppable, so
//!   codegen may emit `select present, x, c` instead of a branch diamond; a
//!   fallback that could trap or observe state keeps the branch, where it runs
//!   only on the null path.
//!
//! Sub-catalogues: [`bool_literal`], [`narrow`] (casting folds), [`three_way`]
//! (`compare(a, b) <OP> 0`), [`vector`] (the `eq` / `movemask` pair).
//!
//! Tier `Optimise`: `-O0` drops it, and its purchase is the one canonical shape it
//! hands to `licm`, `cse` and `scalar_signedness` behind it.

use axle_hir_core::ops::{ArithOp, BitOp, CmpOp, UnaryOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{ArithOverflow, PlainOverflow};

use axle_hir::expr::{HirExpr, HirExprKind, HirUnaryExpr};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

mod bool_literal;
mod narrow;
mod three_way;
mod vector;

pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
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
    // The one lane-wise fold, ahead of every type gate below: it matches a
    // `Call` node whose type is `i32`, which none of the scalar arms would
    // look at.
    if vector::fold(expr) {
        return;
    }

    // The width-narrowing folds run ahead of the type gates: a cast node is
    // typed by its target, and a comparison stays bool-typed after narrowing, so
    // neither changes the node's type and both fall through to the catalogue
    // below — a narrowed comparison is still a `CmpBinary` the patterns read.
    narrow::fold(expr);

    // `c ? x : x` → `x`, before the type gates because a ternary carries its
    // branches' type, not bool. Sound only when the branches are the same pure
    // leaf (the value is unconditionally `x`) and the condition is
    // side-effect-free.
    if let HirExprKind::Ternary(cond) = &expr.kind {
        if cond.then_expr.same_pure_leaf(&cond.else_expr) && is_droppable_arith(&cond.cond) {
            *expr = (*cond.then_expr).clone();
        }
        return;
    }

    // `x ?? c` → branchless `select present, x, c`, which evaluates `c`
    // unconditionally, so it needs a droppable fallback (pure, non-trapping —
    // the same guard the erasing rewrites use). A trap (`Div`/`Mod`) or a state
    // read (`Call`) keeps the branch, where it runs only on the null path.
    if let HirExprKind::NullCoalesce(nc) = &mut expr.kind {
        if is_droppable_arith(&nc.rhs) {
            nc.branchless = true;
        }
        return;
    }

    // Bool-typed patterns first — `x == x` / `x != x` / `!!b` produce
    // booleans irrespective of operand type.
    if matches!(expr.ty, HirType::Bool) {
        try_rewrite_bool_pattern(expr);
        return;
    }

    // `-(-x)` before the integer gate: double negation is an involution
    // on IEEE floats too (it flips the sign bit twice, so NaN payloads
    // and ±0.0 survive bit-for-bit).
    if matches!(expr.kind, HirExprKind::Unary(_)) {
        collapse_involution(expr);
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

        // 0 - x → -x  (one instruction, no materialised zero). Reached
        // only for integers: at `x = +0.0` the float `0.0 - x` is `+0.0`
        // while `-x` is `-0.0`, a difference IEEE observes. Only an exact
        // subtraction: a unary negation is checked and traps on the minimum
        // exactly where `0 - x` does, while a wrapping `0 - x` must not trap.
        ArithOp::Sub if lhs_zero && ab.exactness.meaning == ArithOverflow::Exact => {
            expr.kind = HirExprKind::Unary(HirUnaryExpr {
                exactness: ab.exactness,
                op: UnaryOp::Neg,
                operand: ab.rhs.clone(),
            });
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

/// Integer bitwise identities — `x|0`, `x^0`, `x&-1`, `x<<0`, `x>>0`,
/// idempotent `x&x` / `x|x`, and (only when the erased side is pure)
/// `x&0` / `x|-1` / `x^x`.
/// Mutates `expr` in place; no-op otherwise. Caller guarantees `BitBinary`.
fn rewrite_bitwise(expr: &mut HirExpr) {
    let HirExprKind::BitBinary(bb) = &expr.kind else {
        return;
    };
    let op = bb.op;
    let rhs_zero = literal_eq(&bb.rhs, 0);
    let lhs_zero = literal_eq(&bb.lhs, 0);

    // `-1` is the all-ones mask at every gated width: an `IntLiteral` is
    // stored sign-extended, so the same `-1` matches `i8` … `i64`.
    let rhs_ones = literal_eq(&bb.rhs, -1);
    let lhs_ones = literal_eq(&bb.lhs, -1);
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

        // x & -1 / -1 & x → x  (masking with all ones keeps every bit)
        BitOp::And if rhs_ones => *expr = (*bb.lhs).clone(),
        BitOp::And if lhs_ones => *expr = (*bb.rhs).clone(),

        // x | -1 → -1  (only when the erased side is pure)
        BitOp::Or if rhs_ones && is_droppable_arith(&bb.lhs) => {
            expr.kind = HirExprKind::IntLiteral(-1);
        }
        BitOp::Or if lhs_ones && is_droppable_arith(&bb.rhs) => {
            expr.kind = HirExprKind::IntLiteral(-1);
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

/// `-(-x)` → `x` for a float and `~(~x)` → `x`. Both are involutions: float
/// negation flips the sign bit (the bit pattern comes back even for NaN and
/// ±0.0) and bitwise complement flips every bit. An integer negation is not
/// collapsed: the inner one traps on the minimum. Caller guarantees `Unary`.
fn collapse_involution(expr: &mut HirExpr) {
    let HirExprKind::Unary(outer) = &expr.kind else {
        return;
    };
    let HirExprKind::Unary(inner) = &outer.operand.kind else {
        return;
    };
    // An integer negation traps on the minimum, so dropping the inner one
    // would erase a trap: only a float negation collapses.
    let involutive = match (outer.op, inner.op) {
        (UnaryOp::Neg, UnaryOp::Neg) => !expr.ty.is_integer(),
        (UnaryOp::BitNot, UnaryOp::BitNot) => true,
        (UnaryOp::Neg | UnaryOp::BitNot | UnaryOp::LogicalNot, _) => false,
    };
    if involutive {
        *expr = (*inner.operand).clone();
    }
}

/// Bool-typed peepholes: `!!b` → `b`, the reflexive comparison family,
/// comparison against a bool literal, and the short-circuit identities.
/// Kept separate from the integer dispatch so the `expr.ty` gate up
/// front documents which arm is reachable.
fn try_rewrite_bool_pattern(expr: &mut HirExpr) {
    // `!CmpBinary(op, x, y)` → `CmpBinary(invert(op), x, y)` — cheaper
    // than emitting `xor i1 ..., true` after the cmp. Done before the
    // `!!b` collapse so a `!(!cmp)` shape (rare but possible) folds
    // in two bottom-up visits.
    if let HirExprKind::Unary(outer) = &expr.kind {
        if matches!(outer.op, UnaryOp::LogicalNot) {
            // Float operands are excluded: De Morgan inversion is unsound under
            // IEEE NaN ordering — `!(x < y)` is true when `x` is NaN, but the
            // inverted `x >= y` (ordered) is false. A `!(floatcmp)` falls through
            // to `fcmp + xor i1`, which is correct. Integer comparisons invert
            // freely.
            if let HirExprKind::CmpBinary(inner) = &outer.operand.kind {
                if !inner.unified_ty.is_float() {
                    let inverted = invert_cmp(inner.op);
                    let lhs = inner.lhs.clone();
                    let rhs = inner.rhs.clone();
                    let unified_ty = inner.unified_ty.clone();
                    expr.kind = HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
                        signedness: ScalarSignedness::default(),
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
    if three_way::fold(expr)
        || bool_literal::fold_compare(expr)
        || bool_literal::fold_short_circuit(expr)
    {
        return;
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
        // is NaN, `x == x` is false, `x != x` is true, and every ordered
        // predicate is false. Float self-comparisons fall through to
        // codegen's `fcmp oeq` / `fcmp une`.
        HirExprKind::CmpBinary(cb)
            if cb.lhs.same_pure_leaf(&cb.rhs) && !cb.unified_ty.is_float() =>
        {
            let folded = match cb.op {
                CmpOp::Eq | CmpOp::LessEq | CmpOp::GreaterEq => true,
                CmpOp::NotEq | CmpOp::Less | CmpOp::Greater => false,
            };
            expr.kind = HirExprKind::BoolLiteral(folded);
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

fn literal_eq(expr: &HirExpr, target: i128) -> bool {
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
/// kept even when its arithmetic value is provably unused.
///
/// The refusal does not read the division's `DivGuard` stamp, unlike
/// [`HirExpr::can_be_discarded`]. The guard is written only by the analyses,
/// which run after both peephole rows (`ProgramRun` runs the pre-check and
/// post-check tables before `run_all`), so every division reaching this check
/// is still `Checked` and the two answer alike. Refusing every division keeps
/// the rewrite sound if a stamp ever arrives earlier; the price is keeping a
/// proven-harmless division. Moving the analyses ahead of peephole means
/// revisiting this refusal.
///
/// The identity rewrites that *keep* their operand (`x + 0`, `x * 1`, …) stay
/// on the weaker `is_pure_arith_leaf`, which the inliner also shares.
fn is_droppable_arith(expr: &HirExpr) -> bool {
    is_droppable_arith_under(expr, ArithOverflow::PLAIN_OPERATOR)
}

/// [`is_droppable_arith`] under an explicit overflow `policy`, so each policy's
/// answer can be asked whatever the language chose.
fn is_droppable_arith_under(expr: &HirExpr, policy: PlainOverflow) -> bool {
    match &expr.kind {
        // A `Div` / `Mod` can trap; refuse it regardless of operands. So can an
        // exact `+` / `-` / `*` that no pass proved to stay in its window.
        HirExprKind::ArithBinary(ab)
            if matches!(ab.op, ArithOp::Div | ArithOp::Mod)
                || ab.can_trap_on_overflow_under(policy) =>
        {
            false
        }
        // Otherwise a droppable node is a trivial-leaf shape whose
        // operands are themselves droppable (so a nested `Div` / `Mod`
        // deeper in the tree is still caught). A shape outside the
        // trivial-leaf whitelist (`Call`, `Index`, …) is `None` → refused.
        _ => expr.trivial_leaf_children().is_some_and(|children| {
            children
                .into_iter()
                .all(|child| is_droppable_arith_under(child, policy))
        }),
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ops::LogicOp;
    use axle_hir_core::tables::builtins;
    use axle_hir_core::verdict::OverflowSafety;

    use axle_hir::expr::{CallEffect, HirArithBinary, HirBitBinary, HirCallTarget};

    use super::*;

    fn lit(v: i128) -> HirExpr {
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
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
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
            HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(local_of(unified_ty.clone())),
                rhs: Box::new(local_of(unified_ty.clone())),
                unified_ty,
            }),
        )
    }

    /// An unproven plain sum may be dropped with the product it feeds only when
    /// the plain operator wraps; both policies are asked directly.
    #[test]
    fn test_is_droppable_arith_unproven_plain_sum_follows_the_overflow_policy() {
        let sum = arith(ArithOp::Add, var(), var());
        assert!(is_droppable_arith_under(&sum, PlainOverflow::Wraps));
        assert!(!is_droppable_arith_under(&sum, PlainOverflow::Traps));
    }

    #[test]
    fn test_peephole_mul_by_zero_follows_the_plain_operator_policy_for_a_surviving_sum() {
        let mut product = arith(ArithOp::Mul, arith(ArithOp::Add, var(), var()), lit(0));
        try_rewrite_in_place(&mut product);
        let erased = matches!(product.kind, HirExprKind::IntLiteral(0));
        assert_eq!(
            erased,
            ArithOverflow::PLAIN_OPERATOR == PlainOverflow::Wraps
        );
    }

    #[test]
    fn test_peephole_mul_by_zero_erases_a_wrapping_sum() {
        let mut sum = arith(ArithOp::Add, var(), var());
        if let HirExprKind::ArithBinary(ab) = &mut sum.kind {
            ab.exactness = OverflowSafety::of(ArithOverflow::Wrapping);
        }
        let mut product = arith(ArithOp::Mul, sum, lit(0));
        try_rewrite_in_place(&mut product);
        assert!(matches!(product.kind, HirExprKind::IntLiteral(0)));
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

    #[test]
    fn int_self_less_folds_to_false() {
        let mut e = cmp_expr(CmpOp::Less, HirType::I32);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BoolLiteral(false)));
    }

    #[test]
    fn int_self_greater_folds_to_false() {
        let mut e = cmp_expr(CmpOp::Greater, HirType::I32);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BoolLiteral(false)));
    }

    #[test]
    fn int_self_less_eq_folds_to_true() {
        let mut e = cmp_expr(CmpOp::LessEq, HirType::I32);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BoolLiteral(true)));
    }

    #[test]
    fn int_self_greater_eq_folds_to_true() {
        let mut e = cmp_expr(CmpOp::GreaterEq, HirType::I32);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BoolLiteral(true)));
    }

    /// NaN leaves every ordered predicate false, so `x <= x` is not `true`.
    #[test]
    fn float_self_less_eq_is_not_folded() {
        let mut e = cmp_expr(CmpOp::LessEq, HirType::F64);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::CmpBinary(_)));
    }

    fn unary(op: UnaryOp, ty: HirType, operand: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op,
                operand: Box::new(operand),
            }),
        )
    }

    /// The inner negation of `-(-x)` traps on `i32::MIN`; collapsing it
    /// would erase that trap.
    #[test]
    fn double_negation_keeps_its_trap_for_integers() {
        let inner = unary(UnaryOp::Neg, HirType::I32, var());
        let mut e = unary(UnaryOp::Neg, HirType::I32, inner);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Unary(_)));
    }

    /// Unlike every other float fold, `-(-x)` is exact: negation only
    /// flips the sign bit, so NaN payloads and ±0.0 come back unchanged.
    #[test]
    fn double_negation_collapses_for_floats() {
        let inner = unary(UnaryOp::Neg, HirType::F64, local_of(HirType::F64));
        let mut e = unary(UnaryOp::Neg, HirType::F64, inner);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn double_bit_complement_collapses() {
        let inner = unary(UnaryOp::BitNot, HirType::I32, var());
        let mut e = unary(UnaryOp::BitNot, HirType::I32, inner);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    /// `-(~x)` is not an involution — the two operators must match.
    #[test]
    fn mixed_unary_pair_does_not_collapse() {
        let inner = unary(UnaryOp::BitNot, HirType::I32, var());
        let mut e = unary(UnaryOp::Neg, HirType::I32, inner);
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Unary(_)));
    }

    /// A wrapping `0 - x` does not trap on the minimum, and a negation does:
    /// the rewrite would add a trap the source never wrote.
    #[test]
    fn wrapping_zero_minus_x_stays_a_subtraction() {
        let mut e = arith(ArithOp::Sub, lit(0), var());
        if let HirExprKind::ArithBinary(ab) = &mut e.kind {
            ab.exactness = OverflowSafety::of(ArithOverflow::Wrapping);
        }
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn zero_minus_x_becomes_negation() {
        let mut e = arith(ArithOp::Sub, lit(0), var());
        try_rewrite_in_place(&mut e);
        match &e.kind {
            HirExprKind::Unary(u) => {
                assert!(matches!(u.op, UnaryOp::Neg));
                assert!(matches!(u.operand.kind, HirExprKind::Local(_)));
            }
            _ => panic!("expected `-x`, got {:?}", e.kind),
        }
    }

    fn bool_lit(v: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(v),
        )
    }

    fn bool_cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::Bool,
            }),
        )
    }

    #[test]
    fn bool_eq_true_yields_the_operand() {
        let mut e = bool_cmp(CmpOp::Eq, local_of(HirType::Bool), bool_lit(true));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn bool_eq_false_yields_the_negated_operand() {
        let mut e = bool_cmp(CmpOp::Eq, local_of(HirType::Bool), bool_lit(false));
        try_rewrite_in_place(&mut e);
        match &e.kind {
            HirExprKind::Unary(u) => assert!(matches!(u.op, UnaryOp::LogicalNot)),
            _ => panic!("expected `!b`, got {:?}", e.kind),
        }
    }

    #[test]
    fn bool_neq_true_yields_the_negated_operand() {
        let mut e = bool_cmp(CmpOp::NotEq, bool_lit(true), local_of(HirType::Bool));
        try_rewrite_in_place(&mut e);
        match &e.kind {
            HirExprKind::Unary(u) => assert!(matches!(u.op, UnaryOp::LogicalNot)),
            _ => panic!("expected `!b`, got {:?}", e.kind),
        }
    }

    fn logic(op: LogicOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(axle_hir::expr::HirLogicBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    #[test]
    fn and_true_is_identity() {
        let mut e = logic(LogicOp::And, local_of(HirType::Bool), bool_lit(true));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn or_false_is_identity() {
        let mut e = logic(LogicOp::Or, local_of(HirType::Bool), bool_lit(false));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn and_false_absorbs_a_pure_left_operand() {
        let mut e = logic(LogicOp::And, local_of(HirType::Bool), bool_lit(false));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BoolLiteral(false)));
    }

    /// `f() && false` must keep the call: `&&` short-circuits on its
    /// right operand, never on its left, so `f()` always runs.
    #[test]
    fn and_false_keeps_an_impure_left_operand() {
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: axle_hir::expr::HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        let mut e = logic(LogicOp::And, call, bool_lit(false));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::LogicBinary(_)));
    }

    fn bit(op: BitOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::BitBinary(HirBitBinary {
                signedness: Default::default(),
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
    fn and_all_ones_is_identity() {
        let mut e = bit(BitOp::And, var(), lit(-1));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn or_all_ones_is_all_ones_when_other_pure() {
        let mut e = bit(BitOp::Or, var(), lit(-1));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::IntLiteral(-1)));
    }

    /// `(a / b) | -1` must keep the divide: it aborts on `b == 0`.
    #[test]
    fn or_all_ones_does_not_erase_div_trap() {
        let b = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        );
        let div = arith(ArithOp::Div, var(), b);
        let mut e = bit(BitOp::Or, div, lit(-1));
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::BitBinary(_)));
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
            HirExprKind::Ternary(axle_hir::expr::HirConditional {
                cond: Box::new(cond),
                then_expr: Box::new(var()),
                else_expr: Box::new(var()),
            }),
        );
        try_rewrite_in_place(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)));
    }

    fn null_coalesce(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::NullCoalesce(axle_hir::expr::HirNullCoalesce {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                branchless: false,
            }),
        )
    }

    #[test]
    fn null_coalesce_pure_default_is_marked_branchless() {
        // `x ?? 0` — the fallback is a literal, so codegen may emit a
        // branchless `select`.
        let mut e = null_coalesce(var(), lit(0));
        try_rewrite_in_place(&mut e);
        let HirExprKind::NullCoalesce(nc) = &e.kind else {
            panic!("expected NullCoalesce");
        };
        assert!(nc.branchless);
    }

    #[test]
    fn null_coalesce_trapping_default_stays_branching() {
        // `x ?? (a / b)` — the fallback can trap (zero divisor), so it must
        // NOT run unconditionally: the branch is preserved.
        let b = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        );
        let div = arith(ArithOp::Div, var(), b);
        let mut e = null_coalesce(var(), div);
        try_rewrite_in_place(&mut e);
        let HirExprKind::NullCoalesce(nc) = &e.kind else {
            panic!("expected NullCoalesce");
        };
        assert!(!nc.branchless);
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

    /// `compare(a, b)` where `a` / `b` are locals of `ty`, wrapped so the
    /// three-way fold can match it against a literal `0`.
    fn compare_call(ty: HirType) -> HirExpr {
        let id = builtins::id_for(fn_name::COMPARE).expect("compare builtin is registered");
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: HirCallTarget::Builtin(id),
                args: vec![local_of(ty.clone()), local_of(ty)],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    fn bool_cmp_i32(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(axle_hir::expr::HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
            }),
        )
    }

    /// `compare(a, b) < 0` (numeric operands) folds to the direct
    /// comparison `a < b` — a `CmpBinary` whose left side is now the
    /// operand local, not the three-way `Call`.
    #[test]
    fn three_way_compare_lt_zero_folds_to_direct_compare() {
        let mut e = bool_cmp_i32(CmpOp::Less, compare_call(HirType::I32), lit(0));
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(matches!(cb.op, CmpOp::Less));
        assert!(
            matches!(cb.lhs.kind, HirExprKind::Local(_)),
            "lhs must be the operand local, not the compare Call: {:?}",
            cb.lhs.kind
        );
        assert!(matches!(cb.rhs.kind, HirExprKind::Local(_)));
        assert_eq!(cb.unified_ty, HirType::I32);
    }

    /// The mirror `0 < compare(a, b)` flips the predicate: `a > b`.
    #[test]
    fn three_way_compare_zero_lt_folds_with_flipped_op() {
        let mut e = bool_cmp_i32(CmpOp::Less, lit(0), compare_call(HirType::I32));
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(matches!(cb.op, CmpOp::Greater), "0 < compare ≡ a > b");
        assert!(matches!(cb.lhs.kind, HirExprKind::Local(_)));
    }

    /// `compare(x, y) < 0` on `f64` operands must NOT fold: the `compare`
    /// builtin imposes a NaN-last total order (`compare(NaN, NaN) == 0`)
    /// that IEEE `fcmp` does not honour, so replacing it with `x < y`
    /// would silently change NaN behaviour. The left side stays a `Call`.
    #[test]
    fn three_way_compare_float_operands_is_not_folded() {
        let mut e = bool_cmp_i32(CmpOp::Less, compare_call(HirType::F64), lit(0));
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(
            matches!(cb.lhs.kind, HirExprKind::Call(_)),
            "float compare must stay a Call, got {:?}",
            cb.lhs.kind
        );
    }

    /// The fold is keyed on the builtin's identity, not on its shape: a
    /// two-argument call to another builtin compared against `0` stays a
    /// `Call`, so the -1/0/1 assumption is applied to `compare` alone.
    #[test]
    fn test_three_way_non_compare_builtin_is_not_folded() {
        let id = builtins::id_for(fn_name::HASH_KEY).expect("hash_key is registered");
        let other = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: HirCallTarget::Builtin(id),
                args: vec![local_of(HirType::I32), local_of(HirType::I32)],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        let mut e = bool_cmp_i32(CmpOp::Less, other, lit(0));
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(
            matches!(cb.lhs.kind, HirExprKind::Call(_)),
            "a non-compare builtin must stay a Call, got {:?}",
            cb.lhs.kind
        );
    }

    /// `compare(a, b)` over an arbitrary argument list, for the arity and
    /// operand-type refusals.
    fn compare_with_args(args: Vec<HirExpr>) -> HirExpr {
        let id = builtins::id_for(fn_name::COMPARE).expect("compare builtin is registered");
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: HirCallTarget::Builtin(id),
                args,
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// `char` is orderable, but `compare` orders it unsigned while a
    /// synthesised `<` is re-stamped signed, so the fold would change the
    /// answer for code points above the signed range. The call survives.
    #[test]
    fn test_three_way_char_operands_is_not_folded() {
        let mut e = bool_cmp_i32(CmpOp::Less, compare_call(HirType::Char), lit(0));
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(
            matches!(cb.lhs.kind, HirExprKind::Call(_)),
            "char compare must stay a Call, got {:?}",
            cb.lhs.kind
        );
    }

    /// Operands of two widths are refused: the synthesised comparison would
    /// need an implicit widening the fold does not express.
    #[test]
    fn test_three_way_mixed_width_operands_is_not_folded() {
        let call = compare_with_args(vec![local_of(HirType::I32), local_of(HirType::I64)]);
        let mut e = bool_cmp_i32(CmpOp::Less, call, lit(0));
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(
            matches!(cb.lhs.kind, HirExprKind::Call(_)),
            "mixed-width compare must stay a Call, got {:?}",
            cb.lhs.kind
        );
    }

    /// `compare(a, b) < 1` is not the sign test: only the literal `0` names
    /// the -1/0/1 contract, so any other constant keeps the call.
    #[test]
    fn test_three_way_non_zero_literal_rhs_is_not_folded() {
        let mut e = bool_cmp_i32(CmpOp::Less, compare_call(HirType::I32), lit(1));
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(
            matches!(cb.lhs.kind, HirExprKind::Call(_)),
            "a comparison against 1 is not the sign test, got {:?}",
            cb.lhs.kind
        );
    }

    /// A local on the right is not known to be zero, so the call is kept.
    #[test]
    fn test_three_way_non_literal_rhs_is_not_folded() {
        let mut e = bool_cmp_i32(
            CmpOp::Less,
            compare_call(HirType::I32),
            local_of(HirType::I32),
        );
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(
            matches!(cb.lhs.kind, HirExprKind::Call(_)),
            "a non-literal right side keeps the call, got {:?}",
            cb.lhs.kind
        );
    }

    /// `compare` takes exactly two operands; a three-argument call is not the
    /// builtin the fold was written against.
    #[test]
    fn test_three_way_three_argument_compare_is_not_folded() {
        let call = compare_with_args(vec![
            local_of(HirType::I32),
            local_of(HirType::I32),
            local_of(HirType::I32),
        ]);
        let mut e = bool_cmp_i32(CmpOp::Less, call, lit(0));
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(
            matches!(cb.lhs.kind, HirExprKind::Call(_)),
            "a three-argument compare must stay a Call, got {:?}",
            cb.lhs.kind
        );
    }

    /// `0 OP compare(a, b)` moves the call to the right, so every predicate is
    /// mirrored: `0 < c` reads `a > b`, `0 <= c` reads `a >= b`, and so on.
    #[test]
    fn test_three_way_mirror_flips_every_predicate() {
        let cases = [
            (CmpOp::Eq, CmpOp::Eq),
            (CmpOp::NotEq, CmpOp::NotEq),
            (CmpOp::Less, CmpOp::Greater),
            (CmpOp::LessEq, CmpOp::GreaterEq),
            (CmpOp::Greater, CmpOp::Less),
            (CmpOp::GreaterEq, CmpOp::LessEq),
        ];
        for (op, flipped) in cases {
            let mut e = bool_cmp_i32(op, lit(0), compare_call(HirType::I32));
            try_rewrite_in_place(&mut e);
            let HirExprKind::CmpBinary(cb) = &e.kind else {
                panic!("expected a CmpBinary for {op:?}, got {:?}", e.kind);
            };
            assert_eq!(
                cb.op, flipped,
                "`0 {op:?} compare(a, b)` must read `a {flipped:?} b`"
            );
        }
    }

    /// `compare(s1, s2) < 0` on `string` operands must NOT fold: sema
    /// rejects `<` on a string, so the `compare` (→ `__stringCompare`)
    /// call has to survive — the left side stays a `Call`.
    #[test]
    fn three_way_compare_string_operands_is_not_folded() {
        let mut e = bool_cmp_i32(CmpOp::Less, compare_call(HirType::String), lit(0));
        try_rewrite_in_place(&mut e);
        let HirExprKind::CmpBinary(cb) = &e.kind else {
            panic!("expected a CmpBinary, got {:?}", e.kind);
        };
        assert!(
            matches!(cb.lhs.kind, HirExprKind::Call(_)),
            "string compare must stay a Call, got {:?}",
            cb.lhs.kind
        );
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
