//! Strength-reduction HIR transform.
//!
//! Rewrites a small set of arithmetic shapes to a cheaper bit-level equivalent:
//! `Mul(x, 2^n)` → `Shl(x, n)` (and the negative forms → `Neg(Shl(..))`), exact
//! because Axle's `*` wraps in two's complement; `Div`/`Mod(x, 2^n)` →
//! `x >>> n` / `x & (2^n − 1)` **only** on a dividend proven ≥ 0 for every run
//! ([`proven_nonneg_locals`] under [`NonnegPremise::ValuesOnly`]), where the
//! round-toward-zero rule and the logical shift agree; and an identity-typed
//! `Cast{Reinterpret}` collapses to its operand.
//!
//! The bounds elisions also accept a loop counter's bounded-execution premise
//! ("no run steps it past its type's top"); this pass does not, because Axle's
//! `+` wraps and a wrapped counter is negative: the shift would then compute a
//! different quotient, where a bounds elision on the same premise only trusts a
//! check.
//!
//! # What is deliberately left alone
//!
//! A `Div` / `Mod` whose dividend may be negative keeps its division: an
//! arithmetic right shift rounds toward −∞ while truncating division rounds
//! toward zero, and masking a negative value does not produce its remainder, so
//! only the non-negativity proof lets the logical form stand in. A constant
//! non-power-of-two divisor is not touched either — codegen's `ops::const_div`
//! already lowers it to an exact magic-multiply at every opt level. The
//! `Mul` → `Shl` arm keeps the operand order (shift and multiply are both
//! commutative), while the `Div` / `Mod` arms require the proof precisely because
//! they are not.
//!
//! Tier `Optimise`: `-O0` drops it. The shift family is then redundant with
//! instcombine and kept so the cheaper shape is in the HIR the later sema
//! passes read; the `Div` / `Mod` family is not — its proof reaches LLVM only as the
//! rewrite, so dropping the pass costs the proof, and nothing else, since the
//! `Div` / `Mod` left standing is the shape codegen lowers on every other path.

use std::collections::HashSet;
use std::mem;

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir::visitor::{
    walk_hir_expr_mut, walk_hir_function_mut, walk_hir_lambda_mut, HirVisitMut,
};
use axle_hir::{
    ArithOp, BitOp, CastKind, HirBitBinary, HirExpr, HirExprKind, HirFunction, HirLambda,
    HirProgram, HirUnaryExpr, LocalId, NodeBuilder, NodeIdAllocator, ScalarSignedness, UnaryOp,
};

use crate::hir_analyses::relational::{proven_nonneg_locals, NonnegPremise};

/// Public entry: apply strength reduction across every function in
/// `program`.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    // Own the allocator so synthesised bit-shift / mul children get FRESH
    // node ids (a shared id would confuse later id-keyed analyses).
    let mut ids = program.take_node_id_allocator();
    let mut sr = StrengthReducer {
        ids: &mut ids,
        nonneg: HashSet::new(),
    };
    sr.visit_program(program);
    program.restore_node_id_allocator(ids);
}

struct StrengthReducer<'a> {
    ids: &'a mut NodeIdAllocator,
    /// Locals provably ≥ 0 on every run of the body currently being walked, recomputed
    /// per function / lambda by [`Self::visit_function`] /
    /// [`Self::visit_lambda`]. A `Div`/`Mod` by a power of two whose
    /// dividend is in this set drops to `>>>` / `&` (the round-toward-zero
    /// bias is unnecessary once the dividend is known non-negative). Empty
    /// outside any body.
    nonneg: HashSet<LocalId>,
}

impl NodeBuilder for StrengthReducer<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for StrengthReducer<'_> {
    fn visit_function(&mut self, function: &mut HirFunction) {
        // Recompute the non-negativity proof for this body before walking
        // it: local ids are body-scoped, so a stale set from a sibling body
        // could wrongly prove a same-numbered local ≥ 0.
        self.nonneg = proven_nonneg_locals(&function.body, NonnegPremise::ValuesOnly);
        walk_hir_function_mut(self, function);
    }

    fn visit_lambda(&mut self, lambda: &mut HirLambda) {
        self.nonneg = proven_nonneg_locals(&lambda.body, NonnegPremise::ValuesOnly);
        walk_hir_lambda_mut(self, lambda);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        self.try_rewrite_in_place(expr);
    }
}

impl StrengthReducer<'_> {
    fn try_rewrite_in_place(&mut self, expr: &mut HirExpr) {
        // A `Cast{Reinterpret}` whose source and target types match is a no-op
        // bitcast — collapse it to its operand. Checked ahead of the
        // integer-width gate below because an identity reinterpret can carry any
        // type (pointer or float, not just signed ints). The `matches!` guard
        // holds no borrow, so the in-place replace is free to reborrow `expr`.
        let is_reinterpret_identity = matches!(
            &expr.kind,
            HirExprKind::Cast(c) if c.kind == CastKind::Reinterpret && c.expr.ty == c.to
        );
        if is_reinterpret_identity {
            if let HirExprKind::Cast(c) = mem::replace(&mut expr.kind, HirExprKind::Error) {
                *expr = *c.expr;
            }
            return;
        }
        if matches!(expr.kind, HirExprKind::Cast(_)) {
            // A non-identity cast is never an arith rewrite target.
            return;
        }
        if !expr.ty.is_integer() {
            return;
        }

        // `x + x*c → x*(c+1)` / `x - x*c → x*(1-c)` runs before the
        // `mul -> shl` rewrite so the resulting `x*(c+1)` itself folds
        // into `x<<n` when `c+1` is a power of two — the dispatch
        // falls through to the Mul check unconditionally.
        self.try_rewrite_self_linear_combo(expr);
        let HirExprKind::ArithBinary(ab) = &expr.kind else {
            return;
        };
        match ab.op {
            ArithOp::Mul => self.try_rewrite_mul_to_shl(expr),
            ArithOp::Div | ArithOp::Mod => self.try_rewrite_nonneg_pow2(expr),
            ArithOp::Add | ArithOp::Sub => {}
        }
    }

    /// `x * 2^n` → `x << n`. Multiplication is commutative for the
    /// primitives reached here, so either operand may carry the literal.
    fn try_rewrite_mul_to_shl(&mut self, expr: &mut HirExpr) {
        let HirExprKind::ArithBinary(ab) = &expr.kind else {
            return;
        };

        // Pick the literal side. Multiplication is commutative for the
        // primitives we reach here, so try `rhs` first then `lhs`.
        let (var_side, lit_value) = match (ab.rhs.as_int_literal(), ab.lhs.as_int_literal()) {
            (Some(v), _) => (ab.lhs.clone(), v),
            (None, Some(v)) => (ab.rhs.clone(), v),
            _ => return,
        };

        // `x * 0` erases its operand — that is `peephole`'s call to make,
        // under its purity gate. Nothing to reduce here.
        if lit_value == 0 {
            return;
        }

        // A negative literal reduces through its magnitude: `x * -(2^k)` is
        // exactly `-(x << k)`. Axle's `*` wraps rather than trapping (a bare
        // `mul`, no `nsw`/`nuw`), and `x << k` already computes `x * 2^k` mod
        // 2^n, so negating the shift is exact for every input — `i64::MIN`
        // included. Widening to `i128` keeps `-(i64::MIN)` representable.
        let negate = lit_value < 0;
        let magnitude = lit_value.unsigned_abs();
        let Ok(magnitude) = u64::try_from(magnitude) else {
            return;
        };
        if !magnitude.is_power_of_two() {
            return;
        }
        let shift = magnitude.trailing_zeros() as i128;
        let ty = expr.ty.clone();
        let span = Span::inherited_from(expr.span, SyntheticReason::StrengthReduce);

        // `x * -1` is a plain negation — no shift by zero in between.
        let reduced = if shift == 0 {
            *var_side
        } else {
            let shift_lit = self.build_expr(span, ty.clone(), HirExprKind::IntLiteral(shift));
            let bit = HirBitBinary {
                signedness: ty.scalar_signedness(),
                op: BitOp::Shl,
                lhs: var_side,
                rhs: Box::new(shift_lit),
            };
            self.build_expr(span, ty.clone(), HirExprKind::BitBinary(bit))
        };
        expr.kind = if negate {
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(reduced),
            })
        } else {
            reduced.kind
        };
    }

    /// `x / 2^n` → `x >>> n` (logical shift) and `x % 2^n` → `x & (2^n − 1)`,
    /// applied **only** when the dividend `x` is provably ≥ 0.
    ///
    /// For a non-negative dividend the signed round-toward-zero rule and the
    /// round-toward-−∞ logical shift / mask agree, so the single bit op is
    /// exact; a possibly-negative dividend keeps its `Div`/`Mod` so codegen's
    /// biased sequence (or instcombine at -O1+) preserves the rounding.
    ///
    /// The divisor must be a positive power-of-two literal — a
    /// non-power-of-two constant divisor is lowered by codegen's
    /// `ops::const_div` magic-multiply, so it is left untouched here.
    fn try_rewrite_nonneg_pow2(&mut self, expr: &mut HirExpr) {
        let HirExprKind::ArithBinary(ab) = &expr.kind else {
            return;
        };
        let op = ab.op;
        let Some(divisor) = ab.rhs.as_int_literal() else {
            return;
        };
        if divisor <= 0 {
            return;
        }
        let value = divisor as u64;
        if !value.is_power_of_two() {
            return;
        }

        // Soundness gate: without a non-negativity proof the shift/mask
        // would diverge from signed division on a negative dividend.
        if !self.dividend_is_nonneg(&ab.lhs) {
            return;
        }
        let var_side = ab.lhs.clone();
        let ty = expr.ty.clone();
        let signedness = ty.scalar_signedness();
        let span = Span::inherited_from(expr.span, SyntheticReason::StrengthReduce);
        let bit = match op {
            ArithOp::Div => {
                // `x >>> n` (logical shift): exact `x / 2^n` for `x ≥ 0`.
                let shift = value.trailing_zeros() as i128;
                let shift_lit = self.build_expr(span, ty, HirExprKind::IntLiteral(shift));
                HirBitBinary {
                    signedness,
                    op: BitOp::Ushr,
                    lhs: var_side,
                    rhs: Box::new(shift_lit),
                }
            }
            ArithOp::Mod => {
                // `x & (2^n − 1)`: exact `x % 2^n` for `x ≥ 0`.
                let mask = (value - 1) as i128;
                let mask_lit = self.build_expr(span, ty, HirExprKind::IntLiteral(mask));
                HirBitBinary {
                    signedness,
                    op: BitOp::And,
                    lhs: var_side,
                    rhs: Box::new(mask_lit),
                }
            }

            // Only `Div`/`Mod` reach here — the caller dispatches the op.
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul => return,
        };
        expr.kind = HirExprKind::BitBinary(bit);
    }

    /// `true` when `x` is provably ≥ 0 — an unsigned type (where the
    /// question has one answer), a non-negative integer literal, or a local
    /// in the per-body non-negativity set (the same proof
    /// `hir_analyses::index_signedness` consumes for index widening). Every
    /// other shape stays unproven, so its `Div`/`Mod` is preserved.
    ///
    /// The type is asked first because it answers for *every* shape, not
    /// just the two the flow proof covers: an unsigned dividend needs no
    /// dataflow to be non-negative, so `u32 / 8` reduces to a shift even
    /// when it is a field read, a call result, or an arithmetic tree.
    fn dividend_is_nonneg(&self, x: &HirExpr) -> bool {
        if !x.ty.scalar_signedness().is_signed() {
            return true;
        }
        match &x.kind {
            HirExprKind::IntLiteral(n) => *n >= 0,
            HirExprKind::Local(id) => self.nonneg.contains(id),
            _ => false,
        }
    }

    /// `x + x*c` → `x*(c+1)` and `x*c + x` → `x*(c+1)`.
    /// `x - x*c` → `x*(1-c)` and `x*c - x` → `x*(c-1)`.
    ///
    /// The result is a `Mul`, which the caller then checks against the
    /// power-of-two shl path.
    ///
    /// Conservative shape: the variable side must be a pure leaf
    /// (`Local` / `Param` / `SelfExpr`) — otherwise duplicating or eliding it
    /// could re-order a side effect. The literal side must be a small
    /// `IntLiteral` whose `c+1` / `1-c` doesn't overflow `i64`.
    fn try_rewrite_self_linear_combo(&mut self, expr: &mut HirExpr) {
        let HirExprKind::ArithBinary(ab) = &expr.kind else {
            return;
        };
        let outer_op = ab.op;
        if !matches!(outer_op, ArithOp::Add | ArithOp::Sub) {
            return;
        }
        let lhs = &*ab.lhs;
        let rhs = &*ab.rhs;

        // Try shapes:
        //   Add: (x, Mul(x, c))  → c+1   ; (Mul(x, c), x) → c+1
        //   Sub: (x, Mul(x, c))  → 1-c   ; (Mul(x, c), x) → c-1
        let (var, fold) = if let Some((v, c)) = match_self_times_lit(lhs, rhs) {
            // shape: (x, Mul(x, c))
            let folded = match outer_op {
                ArithOp::Add => c.checked_add(1),
                ArithOp::Sub => 1i128.checked_sub(c),
                ArithOp::Mul | ArithOp::Div | ArithOp::Mod => None,
            };
            (v, folded)
        } else if let Some((v, c)) = match_self_times_lit(rhs, lhs) {
            // shape: (Mul(x, c), x)
            let folded = match outer_op {
                ArithOp::Add => c.checked_add(1),
                ArithOp::Sub => c.checked_sub(1),
                ArithOp::Mul | ArithOp::Div | ArithOp::Mod => None,
            };
            (v, folded)
        } else {
            return;
        };
        let Some(folded_c) = fold else {
            return;
        };

        // `x * c` wraps at the type's width, so the folded factor is only
        // meaningful modulo it: left unwrapped, `x + x*255` at `u8` would name
        // a factor of 256 that the shift rewrite turns into a shift by the
        // full width.
        let Some(kind) = expr.ty.int_kind() else {
            return;
        };
        let new_c = kind.wrap(folded_c);

        let lit_ty = expr.ty.clone();
        let span = Span::inherited_from(expr.span, SyntheticReason::StrengthReduce);
        let var_ty = var.ty.clone();
        let var_kind = var.kind.clone();
        let lit_node = self.build_expr(span, lit_ty.clone(), HirExprKind::IntLiteral(new_c));
        let var_node = self.build_expr(span, var_ty, var_kind);
        expr.kind = HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Mul,
            lhs: Box::new(var_node),
            rhs: Box::new(lit_node),
            unified_ty: lit_ty,
            exactness: Default::default(),
        });
    }
}

/// If `left` is a pure leaf `x` and `right` is `Mul(x, IntLit(c))` (or
/// the commuted `Mul(IntLit(c), x)`), return `(x, c)`.
fn match_self_times_lit<'a>(left: &'a HirExpr, right: &'a HirExpr) -> Option<(&'a HirExpr, i128)> {
    if !left.is_pure_leaf() {
        return None;
    }
    let HirExprKind::ArithBinary(rab) = &right.kind else {
        return None;
    };
    if !matches!(rab.op, ArithOp::Mul) {
        return None;
    }
    // Mul(x, c)
    if left.same_pure_leaf(&rab.lhs) {
        if let Some(c) = rab.rhs.as_int_literal() {
            return Some((left, c));
        }
    }
    // Mul(c, x)
    if left.same_pure_leaf(&rab.rhs) {
        if let Some(c) = rab.lhs.as_int_literal() {
            return Some((left, c));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use axle_hir::{
        HirArithBinary, HirBlock, HirNodeId, HirStmt, HirStmtKind, HirType, LocalId,
        NodeIdAllocator,
    };

    use super::*;

    /// Run the in-place rewrite with a throwaway allocator and no
    /// proven-non-negative local (the tests only assert node *shape*, not
    /// id values).
    fn reduce(e: &mut HirExpr) {
        reduce_with_nonneg(e, HashSet::new());
    }

    /// Run the in-place rewrite with an explicit proven-non-negative local
    /// set, exercising the `Div`/`Mod` power-of-two fast path.
    fn reduce_with_nonneg(e: &mut HirExpr, nonneg: HashSet<LocalId>) {
        let mut ids = NodeIdAllocator::new(1);
        StrengthReducer {
            ids: &mut ids,
            nonneg,
        }
        .try_rewrite_in_place(e);
    }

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

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                exactness: Default::default(),
            }),
        )
    }

    #[test]
    fn mul_by_power_of_two_becomes_shl() {
        let mut e = arith(ArithOp::Mul, var(), lit(8), HirType::I32);
        reduce(&mut e);
        match &e.kind {
            HirExprKind::BitBinary(bb) => {
                assert!(matches!(bb.op, BitOp::Shl));
                assert!(matches!(bb.rhs.kind, HirExprKind::IntLiteral(3)));
            }
            _ => panic!("expected BitBinary"),
        }
    }

    #[test]
    fn mul_by_negative_power_of_two_becomes_neg_shl() {
        let mut e = arith(ArithOp::Mul, var(), lit(-8), HirType::I32);
        reduce(&mut e);
        match &e.kind {
            HirExprKind::Unary(u) => {
                assert!(matches!(u.op, UnaryOp::Neg));
                let HirExprKind::BitBinary(bb) = &u.operand.kind else {
                    panic!("expected `-(x << 3)`, got {:?}", u.operand.kind);
                };
                assert!(matches!(bb.op, BitOp::Shl));
                assert!(matches!(bb.rhs.kind, HirExprKind::IntLiteral(3)));
            }
            _ => panic!("expected `-(x << 3)`, got {:?}", e.kind),
        }
    }

    #[test]
    fn mul_by_minus_one_becomes_a_bare_negation() {
        let mut e = arith(ArithOp::Mul, var(), lit(-1), HirType::I32);
        reduce(&mut e);
        match &e.kind {
            HirExprKind::Unary(u) => {
                assert!(matches!(u.op, UnaryOp::Neg));
                assert!(matches!(u.operand.kind, HirExprKind::Local(_)));
            }
            _ => panic!("expected `-x`, got {:?}", e.kind),
        }
    }

    /// `i64::MIN` is `-(2^63)`; its magnitude only fits once widened. The
    /// rewrite is still exact because both spellings wrap identically.
    #[test]
    fn mul_by_i64_min_reduces_to_neg_shl_63() {
        let mut e = arith(ArithOp::Mul, var(), lit(i128::from(i64::MIN)), HirType::I64);
        reduce(&mut e);
        match &e.kind {
            HirExprKind::Unary(u) => {
                let HirExprKind::BitBinary(bb) = &u.operand.kind else {
                    panic!("expected `-(x << 63)`, got {:?}", u.operand.kind);
                };
                assert!(matches!(bb.rhs.kind, HirExprKind::IntLiteral(63)));
            }
            _ => panic!("expected `-(x << 63)`, got {:?}", e.kind),
        }
    }

    /// `x * 1` collapses to `x`; the `mul -> shl` arm must never emit the
    /// degenerate `x << 0` that a naive `trailing_zeros()` would produce.
    #[test]
    fn mul_by_one_collapses_without_a_degenerate_shift() {
        let mut e = arith(ArithOp::Mul, var(), lit(1), HirType::I32);
        reduce(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)), "got {:?}", e.kind);
    }

    /// `x * 0` belongs to `peephole`, which owns the purity gate that
    /// decides whether `x` may be erased unevaluated.
    #[test]
    fn mul_by_zero_is_left_for_peephole() {
        let mut e = arith(ArithOp::Mul, var(), lit(0), HirType::I32);
        reduce(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn mul_by_negative_three_stays_unchanged() {
        let mut e = arith(ArithOp::Mul, var(), lit(-3), HirType::I32);
        reduce(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn mul_by_three_stays_unchanged() {
        let mut e = arith(ArithOp::Mul, var(), lit(3), HirType::I32);
        reduce(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    #[test]
    fn add_is_never_rewritten() {
        let mut e = arith(ArithOp::Add, var(), lit(8), HirType::I32);
        reduce(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    /// `x + x*c` → `x*(c+1)`.
    #[test]
    fn add_self_plus_self_times_c_becomes_mul_c_plus_one() {
        // x + x*5
        let inner = arith(ArithOp::Mul, var(), lit(5), HirType::I32);
        let mut e = arith(ArithOp::Add, var(), inner, HirType::I32);
        reduce(&mut e);
        match &e.kind {
            HirExprKind::ArithBinary(ab) => {
                assert!(matches!(ab.op, ArithOp::Mul));
                assert!(matches!(ab.lhs.kind, HirExprKind::Local(_)));
                assert!(matches!(ab.rhs.kind, HirExprKind::IntLiteral(6)));
            }
            _ => panic!("expected Mul(x, 6), got {:?}", e.kind),
        }
    }

    /// Commuted form: `x*c + x` → `x*(c+1)`.
    #[test]
    fn add_self_times_c_plus_self_becomes_mul_c_plus_one() {
        let inner = arith(ArithOp::Mul, var(), lit(5), HirType::I32);
        let mut e = arith(ArithOp::Add, inner, var(), HirType::I32);
        reduce(&mut e);
        match &e.kind {
            HirExprKind::ArithBinary(ab) => {
                assert!(matches!(ab.op, ArithOp::Mul));
                assert!(matches!(ab.rhs.kind, HirExprKind::IntLiteral(6)));
            }
            _ => panic!("expected Mul(x, 6)"),
        }
    }

    /// `x - x*5` → `x*(1-5)` = `x*(-4)`, and the same invocation then
    /// reaches the negative power-of-two arm → `-(x << 2)`.
    #[test]
    fn sub_self_minus_self_times_c_chains_into_neg_shl() {
        let inner = arith(ArithOp::Mul, var(), lit(5), HirType::I32);
        let mut e = arith(ArithOp::Sub, var(), inner, HirType::I32);
        reduce(&mut e);
        match &e.kind {
            HirExprKind::Unary(u) => {
                assert!(matches!(u.op, UnaryOp::Neg));
                let HirExprKind::BitBinary(bb) = &u.operand.kind else {
                    panic!("expected `-(x << 2)`, got {:?}", u.operand.kind);
                };
                assert!(matches!(bb.rhs.kind, HirExprKind::IntLiteral(2)));
            }
            _ => panic!("expected `-(x << 2)`, got {:?}", e.kind),
        }
    }

    /// `x*5 - x` → `x*(5-1)` = `x*4` → power of two → `x << 2`
    /// (the post-rewrite check feeds the existing shl pattern).
    #[test]
    fn sub_self_times_c_minus_self_chains_into_shl() {
        let inner = arith(ArithOp::Mul, var(), lit(5), HirType::I32);
        let mut e = arith(ArithOp::Sub, inner, var(), HirType::I32);
        reduce(&mut e);
        // After the linear-combo rewrite we get `x*4`; the same
        // `try_rewrite_in_place` invocation then reaches the
        // power-of-two arm and converts to `x << 2`.
        match &e.kind {
            HirExprKind::BitBinary(bb) => {
                assert!(matches!(bb.op, BitOp::Shl));
                assert!(matches!(bb.rhs.kind, HirExprKind::IntLiteral(2)));
            }
            _ => panic!("expected `x << 2`, got {:?}", e.kind),
        }
    }

    /// `x*2 - x`: the visitor rewrites the inner `x*2` to `x << 1` before
    /// the outer `Sub` is examined, so `match_self_times_lit` finds a
    /// `BitBinary` where it wants a `Mul` and the linear-combo arm never
    /// fires. The degenerate `x*(2-1)` = `x << 0` that arm would produce
    /// is therefore unreachable through the visitor — only a direct
    /// `try_rewrite_in_place` on an unwalked tree can reach it.
    #[test]
    fn sub_self_times_two_minus_self_stays_a_shift_and_a_sub() {
        let inner = arith(ArithOp::Mul, var(), lit(2), HirType::I32);
        let mut e = arith(ArithOp::Sub, inner, var(), HirType::I32);
        let mut ids = NodeIdAllocator::new(1);
        StrengthReducer {
            ids: &mut ids,
            nonneg: HashSet::new(),
        }
        .visit_expr(&mut e);
        match &e.kind {
            HirExprKind::ArithBinary(ab) => {
                assert!(matches!(ab.op, ArithOp::Sub));
                assert!(matches!(ab.lhs.kind, HirExprKind::BitBinary(_)));
            }
            _ => panic!("expected `(x << 1) - x`, got {:?}", e.kind),
        }
    }

    /// Negative case: `x + y*5` (distinct vars) — must not rewrite.
    #[test]
    fn distinct_vars_do_not_collapse() {
        let y = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        );
        let inner = arith(ArithOp::Mul, y, lit(5), HirType::I32);
        let mut e = arith(ArithOp::Add, var(), inner, HirType::I32);
        reduce(&mut e);
        // Still an Add — no rewrite.
        match &e.kind {
            HirExprKind::ArithBinary(ab) => assert!(matches!(ab.op, ArithOp::Add)),
            _ => panic!("should not have rewritten"),
        }
    }

    #[test]
    fn float_mul_is_left_alone() {
        let mut e = arith(ArithOp::Mul, var(), lit(8), HirType::F32);
        reduce(&mut e);
        assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
    }

    fn nonneg_set(id: u32) -> HashSet<LocalId> {
        let mut set = HashSet::new();
        set.insert(LocalId::new(id));
        set
    }

    /// `x / 8` with `x` proven non-negative → `x >>> 3` (logical shift).
    #[test]
    fn div_by_pow2_nonneg_local_becomes_ushr() {
        let mut e = arith(ArithOp::Div, var(), lit(8), HirType::I32);
        reduce_with_nonneg(&mut e, nonneg_set(0));
        match &e.kind {
            HirExprKind::BitBinary(bb) => {
                assert!(matches!(bb.op, BitOp::Ushr));
                assert!(matches!(bb.rhs.kind, HirExprKind::IntLiteral(3)));
            }
            _ => panic!("expected `x >>> 3`, got {:?}", e.kind),
        }
    }

    /// `x % 8` with `x` proven non-negative → `x & 7`.
    #[test]
    fn mod_by_pow2_nonneg_local_becomes_and_mask() {
        let mut e = arith(ArithOp::Mod, var(), lit(8), HirType::I32);
        reduce_with_nonneg(&mut e, nonneg_set(0));
        match &e.kind {
            HirExprKind::BitBinary(bb) => {
                assert!(matches!(bb.op, BitOp::And));
                assert!(matches!(bb.rhs.kind, HirExprKind::IntLiteral(7)));
            }
            _ => panic!("expected `x & 7`, got {:?}", e.kind),
        }
    }

    /// `4 / 2` — a non-negative literal dividend also qualifies → `4 >>> 1`.
    #[test]
    fn div_by_pow2_nonneg_literal_dividend_becomes_ushr() {
        let mut e = arith(ArithOp::Div, lit(4), lit(2), HirType::I32);
        reduce(&mut e);
        match &e.kind {
            HirExprKind::BitBinary(bb) => {
                assert!(matches!(bb.op, BitOp::Ushr));
                assert!(matches!(bb.rhs.kind, HirExprKind::IntLiteral(1)));
            }
            _ => panic!("expected `4 >>> 1`, got {:?}", e.kind),
        }
    }

    /// Soundness gate: `x / 8` with an unproven (possibly-negative)
    /// dividend stays a signed `Div` — the biased sequence must round
    /// toward zero, which `>>>` would not.
    #[test]
    fn div_by_pow2_unproven_dividend_stays_div() {
        let mut e = arith(ArithOp::Div, var(), lit(8), HirType::I32);
        reduce(&mut e);
        match &e.kind {
            HirExprKind::ArithBinary(ab) => assert!(matches!(ab.op, ArithOp::Div)),
            _ => panic!("must not rewrite an unproven-signed division"),
        }
    }

    fn reinterpret(inner: HirExpr, to: HirType, result_ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            result_ty,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(inner),
                to,
                kind: CastKind::Reinterpret,
                signedness: ScalarSignedness::default(),
                narrowing_fit: Default::default(),
            }),
        )
    }

    /// `x as i32` where `x : i32` — an identity reinterpret is a no-op
    /// bitcast, so it collapses to the bare operand.
    #[test]
    fn reinterpret_to_same_type_is_elided() {
        let mut e = reinterpret(var(), HirType::I32, HirType::I32);
        reduce(&mut e);
        assert!(matches!(e.kind, HirExprKind::Local(_)), "got {:?}", e.kind);
    }

    /// `x as f32` where `x : i32` — a genuine (same-width) reinterpret
    /// between distinct types is not an identity; the cast must stay.
    #[test]
    fn reinterpret_to_different_type_stays() {
        let mut e = reinterpret(var(), HirType::F32, HirType::F32);
        reduce(&mut e);
        assert!(matches!(e.kind, HirExprKind::Cast(_)), "got {:?}", e.kind);
    }

    /// Only `Reinterpret` is elided: an `IntWidening` `i32 → i32` (a shape
    /// sema never actually stamps, but the gate must not key on types
    /// alone) keeps its cast because the kind is not a bitcast.
    #[test]
    fn non_reinterpret_same_type_cast_stays() {
        let mut e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(var()),
                to: HirType::I32,
                kind: CastKind::IntWidening,
                signedness: ScalarSignedness::default(),
                narrowing_fit: Default::default(),
            }),
        );
        reduce(&mut e);
        assert!(matches!(e.kind, HirExprKind::Cast(_)), "got {:?}", e.kind);
    }

    /// A non-power-of-two divisor is left for codegen's magic-multiply,
    /// never rewritten here even with a proven-non-negative dividend.
    #[test]
    fn mod_by_non_pow2_stays_mod() {
        let mut e = arith(ArithOp::Mod, var(), lit(3), HirType::I32);
        reduce_with_nonneg(&mut e, nonneg_set(0));
        match &e.kind {
            HirExprKind::ArithBinary(ab) => assert!(matches!(ab.op, ArithOp::Mod)),
            _ => panic!("must not rewrite a non-power-of-two modulo"),
        }
    }

    /// The power of two a `Div` / `Mod` / `Mul` is reduced against.
    const POWER_OF_TWO: i128 = 8;
    /// The shift `POWER_OF_TWO` reduces to.
    const POWER_OF_TWO_SHIFT: i128 = 3;
    const FOUR: i128 = 4;
    const NEG_ONE: i128 = -1;
    const NEG_FOUR: i128 = -4;
    const NEG_SEVEN: i128 = -7;
    const I8_MIN: i128 = -128;
    const U8_MAX_MULTIPLIER: i128 = 255;
    const U8_BITS: i128 = 8;

    fn var_of(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn lit_of(value: i128, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(value),
        )
    }

    /// `x + x*255` at `u8`: the linear-combination rewrite produces `x * 256`,
    /// and the power-of-two arm then emits a shift by 8, which is the width of
    /// the type and therefore poison. The result must not shift past its width.
    #[test]
    fn test_strength_reduce_u8_linear_combo_shift_stays_inside_width() {
        let inner = arith(
            ArithOp::Mul,
            var_of(HirType::U8),
            lit_of(U8_MAX_MULTIPLIER, HirType::U8),
            HirType::U8,
        );
        let mut e = arith(ArithOp::Add, var_of(HirType::U8), inner, HirType::U8);
        reduce(&mut e);
        let shift_past_width = matches!(
            &e.kind,
            HirExprKind::BitBinary(bb)
                if bb.op == BitOp::Shl
                    && matches!(bb.rhs.kind, HirExprKind::IntLiteral(count) if count >= U8_BITS)
        );
        assert!(
            !shift_past_width,
            "a shift by the width of `u8` is poison: {:?}",
            e.kind
        );
    }

    /// An unsigned dividend needs no proof to be non-negative, so `u32 / 8`
    /// becomes the logical shift without any non-negativity set.
    #[test]
    fn test_strength_reduce_unsigned_dividend_divides_to_logical_shift() {
        let mut e = arith(
            ArithOp::Div,
            var_of(HirType::U32),
            lit_of(POWER_OF_TWO, HirType::U32),
            HirType::U32,
        );
        reduce(&mut e);
        assert!(matches!(
            &e.kind,
            HirExprKind::BitBinary(bb) if bb.op == BitOp::Ushr
        ));
    }

    /// A signed literal dividend of `-4` is not provably non-negative, so
    /// `-4 / 2` keeps its signed division; a non-negative literal still shifts.
    #[test]
    fn test_strength_reduce_negative_literal_dividend_keeps_signed_division() {
        let mut positive = arith(ArithOp::Div, lit(FOUR), lit(2), HirType::I32);
        reduce(&mut positive);
        assert!(matches!(
            &positive.kind,
            HirExprKind::BitBinary(bb) if bb.op == BitOp::Ushr
        ));
        let mut negative = arith(ArithOp::Div, lit(NEG_FOUR), lit(2), HirType::I32);
        reduce(&mut negative);
        assert!(matches!(
            &negative.kind,
            HirExprKind::ArithBinary(ab) if ab.op == ArithOp::Div
        ));
    }

    /// `-7 % 4` in signed arithmetic is `-3`; the mask `-7 & 3` is `1`, so the
    /// remainder must keep its signed form for a negative literal dividend.
    #[test]
    fn test_strength_reduce_negative_literal_remainder_keeps_signed_modulo() {
        let mut e = arith(ArithOp::Mod, lit(NEG_SEVEN), lit(FOUR), HirType::I32);
        reduce(&mut e);
        assert!(matches!(
            &e.kind,
            HirExprKind::ArithBinary(ab) if ab.op == ArithOp::Mod
        ));
    }

    /// `x % 1` over a non-negative `x` is `0`; the mask for a divisor of one is
    /// zero, so the rewrite must produce `x & 0`.
    #[test]
    fn test_strength_reduce_remainder_by_one_masks_to_zero() {
        let mut e = arith(ArithOp::Mod, var(), lit(1), HirType::I32);
        reduce_with_nonneg(&mut e, nonneg_set(0));
        assert!(matches!(
            &e.kind,
            HirExprKind::BitBinary(bb)
                if bb.op == BitOp::And
                    && matches!(bb.rhs.kind, HirExprKind::IntLiteral(0))
        ));
    }

    /// A literal zero divisor is not a power of two, so `x / 0` keeps its
    /// division for sema's E0019 to report; a shift by 64 would be poison.
    #[test]
    fn test_strength_reduce_division_by_zero_literal_is_never_shifted() {
        let mut e = arith(ArithOp::Div, var(), lit(0), HirType::I32);
        reduce_with_nonneg(&mut e, nonneg_set(0));
        assert!(matches!(
            &e.kind,
            HirExprKind::ArithBinary(ab) if ab.op == ArithOp::Div
        ));
    }

    /// A literal on the left of a multiplication is the power-of-two factor just
    /// as on the right: `8 * x` becomes `x << 3` with `x` kept as the operand.
    #[test]
    fn test_strength_reduce_literal_on_the_left_becomes_shl() {
        let mut e = arith(ArithOp::Mul, lit(POWER_OF_TWO), var(), HirType::I32);
        reduce(&mut e);
        assert!(matches!(
            &e.kind,
            HirExprKind::BitBinary(bb)
                if bb.op == BitOp::Shl
                    && matches!(bb.lhs.kind, HirExprKind::Local(_))
                    && matches!(bb.rhs.kind, HirExprKind::IntLiteral(POWER_OF_TWO_SHIFT))
        ));
    }

    /// A floating-point division by a power of two is never a shift: the bit
    /// operators act on the integer bit pattern. The same shape at `i32` shifts.
    #[test]
    fn test_strength_reduce_float_division_is_never_shifted() {
        let mut integer = arith(ArithOp::Div, var(), lit(POWER_OF_TWO), HirType::I32);
        reduce_with_nonneg(&mut integer, nonneg_set(0));
        assert!(matches!(
            &integer.kind,
            HirExprKind::BitBinary(bb) if bb.op == BitOp::Ushr
        ));
        let mut float = arith(
            ArithOp::Div,
            var_of(HirType::F64),
            lit_of(POWER_OF_TWO, HirType::F64),
            HirType::F64,
        );
        reduce_with_nonneg(&mut float, nonneg_set(0));
        assert!(matches!(
            &float.kind,
            HirExprKind::ArithBinary(ab) if ab.op == ArithOp::Div
        ));
    }

    /// The non-negativity set is body-scoped: a body walked with `visit_function`
    /// recomputes it from its own statements, so a set carried from a sibling
    /// body cannot prove this body's `x` non-negative.
    #[test]
    fn test_strength_reduce_visit_function_recomputes_the_nonneg_set() {
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(arith(
                ArithOp::Div,
                var(),
                lit(POWER_OF_TWO),
                HirType::I32,
            ))),
            Span::dummy(),
        );
        let mut function = HirFunction {
            name: "f".into(),
            body: HirBlock::new(vec![ret], Span::dummy()),
            ..Default::default()
        };
        let mut ids = NodeIdAllocator::new(1);
        let mut reducer = StrengthReducer {
            ids: &mut ids,
            nonneg: nonneg_set(0),
        };
        reducer.visit_function(&mut function);
        let HirStmtKind::Return(Some(returned)) = &function.body.stmts[0].kind else {
            panic!("the body still returns the division");
        };
        assert!(matches!(
            &returned.kind,
            HirExprKind::ArithBinary(ab) if ab.op == ArithOp::Div
        ));
    }

    /// A counter stepped by one is proven non-negative only by the relational
    /// self-induction, whose premise is that no run steps it past its type's top.
    /// Axle's `+` wraps, so a counter started high enough is negative after one
    /// step, and a logical shift would then round its quotient the wrong way: the
    /// reducer asks for the proof that holds on every run and keeps the division.
    #[test]
    fn test_strength_reduce_stepped_counter_dividend_keeps_signed_division() {
        use axle_common::Mutability;
        use axle_hir::{HirAssignExpr, HirLValue, HirVariableDecl};

        let counter = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "counter".into(),
                ty: HirType::I64,
                init: Some(lit_of(0, HirType::I64)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let step = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(arith(
                        ArithOp::Add,
                        var_of(HirType::I64),
                        lit_of(1, HirType::I64),
                        HirType::I64,
                    )),
                }),
            )),
            Span::dummy(),
        );
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(arith(
                ArithOp::Div,
                var_of(HirType::I64),
                lit_of(POWER_OF_TWO, HirType::I64),
                HirType::I64,
            ))),
            Span::dummy(),
        );
        let mut function = HirFunction {
            name: "f".into(),
            body: HirBlock::new(vec![counter, step, ret], Span::dummy()),
            ..Default::default()
        };
        let mut ids = NodeIdAllocator::new(1);
        StrengthReducer {
            ids: &mut ids,
            nonneg: HashSet::new(),
        }
        .visit_function(&mut function);
        let HirStmtKind::Return(Some(returned)) = &function.body.stmts[2].kind else {
            panic!("the body still returns the quotient");
        };
        assert!(
            matches!(&returned.kind, HirExprKind::ArithBinary(ab) if ab.op == ArithOp::Div),
            "a counter only the bounded-execution premise proves non-negative keeps its signed \
             division, got {:?}",
            returned.kind
        );
    }

    /// `x - x*(-1)` is `2x`: the linear combination folds `1 - c` to `2`, which
    /// is a power of two and becomes `x << 1`. A sign slip would fold to zero.
    #[test]
    fn test_strength_reduce_subtracting_a_negated_self_doubles() {
        let inner = arith(ArithOp::Mul, var(), lit(NEG_ONE), HirType::I32);
        let mut e = arith(ArithOp::Sub, var(), inner, HirType::I32);
        reduce(&mut e);
        assert!(matches!(
            &e.kind,
            HirExprKind::BitBinary(bb)
                if bb.op == BitOp::Shl && matches!(bb.rhs.kind, HirExprKind::IntLiteral(1))
        ));
    }

    /// `x * -128` at `i8`: `-128` has magnitude `2^7`, so the rewrite is
    /// `-(x << 7)`, and the wrap of the negated shift is the wrap of the product.
    #[test]
    fn test_strength_reduce_i8_minimum_multiplier_becomes_negated_shift() {
        let mut e = arith(
            ArithOp::Mul,
            var_of(HirType::I8),
            lit_of(I8_MIN, HirType::I8),
            HirType::I8,
        );
        reduce(&mut e);
        let HirExprKind::Unary(u) = &e.kind else {
            panic!("expected `-(x << 7)`, got {:?}", e.kind);
        };
        assert!(matches!(u.op, UnaryOp::Neg));
        assert!(matches!(
            &u.operand.kind,
            HirExprKind::BitBinary(bb)
                if bb.op == BitOp::Shl && matches!(bb.rhs.kind, HirExprKind::IntLiteral(7))
        ));
    }
}
