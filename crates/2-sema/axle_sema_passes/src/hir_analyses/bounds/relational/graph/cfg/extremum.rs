//! The facts an assignment of a minimum or a maximum proves, seeded onto the
//! node being described.
//!
//! An extremum is spelled two ways, a ternary (`a < b ? a : b`) and a signed
//! `min` / `max` call; both lie below (or above) each operand, and both land
//! here so the two spellings cannot disagree on what they prove.
//!
//! What holds on every path is seeded straight onto the assume set. What holds
//! only when two terms are ordered rides the payload as a record and is closed
//! by the solver against the state it has proved
//! ([`crate::hir_analyses::relational::invariant::consume`]).

use axle_hir::expr::HirExpr;

use axle_sema_kernel::relational::{Clamp, DiffKey, Extremum};

use super::Cfg;
use crate::hir_analyses::relational::domain::decompose::{
    operand_affine, selection_operands, ExtremumCall,
};
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::graph::cfg_types::SelectionRec;

impl Cfg<'_> {
    /// Seed what `target = rhs` proves when `rhs` is a minimum or a maximum
    /// (Build only; the caller gates the mode).
    pub(super) fn seed_extremum(&mut self, target: Term, rhs: &HirExpr) {
        if let Some((then_arm, else_arm, kind)) = selection_operands(rhs, self.receiver) {
            self.seed_ternary_extremum(target, (then_arm, else_arm), kind);
        }
        if let Some(call) = ExtremumCall::of(rhs) {
            self.seed_call_extremum(target, &call);
        }
    }

    /// A selection `target = a < b ? a : b` (or its maximum mirror). Both
    /// effects come from one recognition: the edges that hold unconditionally,
    /// and — for a minimum — the operand pair whose `target >= 0` floor only the
    /// solved state can discharge.
    ///
    /// Both upper edges of a minimum hold at once — the ordinary join of the
    /// arms can only say `target <= max(a, b)`, no difference edge. A maximum is
    /// the mirror: `target >= a` is already one of its edges.
    fn seed_ternary_extremum(
        &mut self,
        target: Term,
        (then_arm, else_arm): (&HirExpr, &HirExpr),
        kind: Extremum,
    ) {
        let pair = (
            operand_affine(then_arm, self.receiver),
            operand_affine(else_arm, self.receiver),
        );
        let (Some((at, ao)), Some((bt, bo))) = pair else {
            return;
        };
        let (Some(tk), Some(ak), Some(bk)) = (
            self.keys.intern(target),
            self.keys.intern(at),
            self.keys.intern(bt),
        ) else {
            return;
        };
        self.bound_by_operand(kind, tk, ak, ao);
        self.bound_by_operand(kind, tk, bk, bo);
        self.record_bare_selection(kind, tk, (ak, ao), (bk, bo));
    }

    /// The edge one operand gives the selection's result: a minimum is at most
    /// the operand, a maximum at least. An offset whose negation overflows
    /// gives nothing.
    fn bound_by_operand(&mut self, kind: Extremum, target: u32, operand: u32, offset: i128) {
        match kind {
            Extremum::Min => self.assume_edge(DiffKey::new(target, operand), offset),
            Extremum::Max => {
                if let Some(floor) = offset.checked_neg() {
                    self.assume_edge(DiffKey::new(operand, target), floor);
                }
            }
        }
    }

    /// Record a minimum over a bare pair for the `>= 0` floor. An offset would
    /// make the floor `>= min(ao, bo)`, a different (and unneeded) fact.
    fn record_bare_selection(
        &mut self,
        kind: Extremum,
        target: u32,
        then_arm: (u32, i128),
        else_arm: (u32, i128),
    ) {
        if let (Extremum::Min, (then_arm, 0), (else_arm, 0)) = (kind, then_arm, else_arm) {
            self.cur.selections.push(SelectionRec {
                target,
                then_arm,
                else_arm,
            });
        }
    }

    /// A `min` / `max` call. Each operand the domain can name bounds the result
    /// on its own — a minimum is below every operand, a maximum above — so a
    /// call with one untracked operand (`(x + k).min(n - 1)`) still keeps the
    /// edge of the other.
    ///
    /// An operand that names `target` itself is the binding's *old* value, which
    /// the new one does not relate to by equality, so it contributes nothing.
    fn seed_call_extremum(&mut self, target: Term, call: &ExtremumCall<'_>) {
        let Some(target_key) = self.keys.intern(target) else {
            return;
        };
        let [lhs, rhs] = call
            .operands()
            .map(|operand| self.affine_key_other_than(target, operand));
        for (key, offset) in [lhs, rhs].into_iter().flatten() {
            self.bound_by_operand(call.kind, target_key, key, offset);
        }
        if let (Some(lhs), Some(rhs)) = (lhs, rhs) {
            self.record_bare_selection(call.kind, target_key, lhs, rhs);
        }
        self.record_clamps(target_key, target, call);
    }

    /// A call whose operand is the opposite extremum — `max(min(v, X), B)` or
    /// `min(max(v, X), B)` — is a clamp. The outer call gives its half
    /// unconditionally ([`Self::seed_call_extremum`]); the other half is `X`
    /// only where `X` and `B` are ordered, which the solver decides, so each
    /// nameable `X` is recorded with `B`.
    fn record_clamps(&mut self, target_key: u32, target: Term, outer: &ExtremumCall<'_>) {
        for (inner, bound) in [(outer.lhs, outer.rhs), (outer.rhs, outer.lhs)] {
            let Some(inner) = ExtremumCall::of(inner) else {
                continue;
            };
            if inner.kind == outer.kind {
                continue;
            }
            let Some((bound_key, bound_offset)) = self.affine_key_other_than(target, bound) else {
                continue;
            };
            for operand in inner.operands() {
                if let Some((operand_key, operand_offset)) =
                    self.affine_key_other_than(target, operand)
                {
                    self.cur.clamps.push(Clamp {
                        target: target_key,
                        operand: operand_key,
                        operand_offset,
                        bound: bound_key,
                        bound_offset,
                        outer: outer.kind,
                    });
                }
            }
        }
    }

    /// The key and offset of `operand` as an affine term, unless it names
    /// `target` or the key cap refuses it.
    fn affine_key_other_than(&mut self, target: Term, operand: &HirExpr) -> Option<(u32, i128)> {
        let (term, offset) = operand_affine(operand, self.receiver)?;
        if term == target {
            return None;
        }
        Some((self.keys.intern(term)?, offset))
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::IntExtremum;

    use axle_hir::expr::{CallEffect, HirArithBinary, HirCallExpr, HirCallTarget, HirExprKind};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use super::*;

    const RESULT: u32 = 9;
    const VALUE: u32 = 1;
    const LIMIT: u32 = 2;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::FIRST, Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn literal(value: i128) -> HirExpr {
        node(HirExprKind::IntLiteral(value))
    }

    fn minus_one(operand: HirExpr) -> HirExpr {
        node(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Sub,
            lhs: Box::new(operand),
            rhs: Box::new(literal(1)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }))
    }

    fn extremum(which: IntExtremum, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        let mut effect = CallEffect::default();
        effect.set_int_extremum(Some(which));
        node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![lhs, rhs],
            callee_span: Span::dummy(),
            effect,
        }))
    }

    /// `let result = <init>;` walked into a fresh graph.
    fn seeded(init: HirExpr) -> Cfg<'static> {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(RESULT),
                name: "result".into(),
                ty: HirType::I64,
                init: Some(init),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        );
        let mut cfg = Cfg::new_build(None, None);
        cfg.walk(&mut HirBlock::new(vec![decl], Span::dummy()));
        cfg
    }

    fn key_of(cfg: &Cfg<'_>, id: u32) -> u32 {
        cfg.keys
            .get(Term::Local(LocalId::new(id)))
            .expect("the walk interned every local the assignment names")
    }

    fn assumed(cfg: &Cfg<'_>, edge: DiffKey, limit: i128) -> bool {
        cfg.payloads()
            .iter()
            .flat_map(|payload| &payload.assume)
            .any(|(key, bound)| *key == edge && bound.limit == limit)
    }

    #[test]
    fn test_seed_min_call_bounds_the_result_by_each_nameable_operand() {
        // `min(value, limit - 1)`: `result <= value` and `result <= limit - 1`.
        let cfg = seeded(extremum(
            IntExtremum::Min,
            local(VALUE),
            minus_one(local(LIMIT)),
        ));
        let (result, value, limit) = (
            key_of(&cfg, RESULT),
            key_of(&cfg, VALUE),
            key_of(&cfg, LIMIT),
        );
        assert!(assumed(&cfg, DiffKey::new(result, value), 0));
        assert!(assumed(&cfg, DiffKey::new(result, limit), -1));
    }

    #[test]
    fn test_seed_max_call_bounds_the_result_from_below_by_each_operand() {
        let cfg = seeded(extremum(IntExtremum::Max, local(VALUE), literal(0)));
        let (result, value) = (key_of(&cfg, RESULT), key_of(&cfg, VALUE));
        assert!(assumed(&cfg, DiffKey::new(value, result), 0));
        assert!(
            assumed(&cfg, DiffKey::new(0, result), 0),
            "a literal operand is a floor against the zero key"
        );
    }

    #[test]
    fn test_seed_min_call_skips_an_operand_that_is_the_target_itself() {
        let cfg = seeded(extremum(
            IntExtremum::Min,
            local(RESULT),
            minus_one(local(LIMIT)),
        ));
        let (result, limit) = (key_of(&cfg, RESULT), key_of(&cfg, LIMIT));
        assert!(assumed(&cfg, DiffKey::new(result, limit), -1));
        assert!(!assumed(&cfg, DiffKey::new(result, result), 0));
    }

    #[test]
    fn test_seed_clamp_records_the_operand_the_outer_call_leaves_conditional() {
        // `max(min(value, limit - 1), 0)`: the floor is unconditional, the
        // ceiling `result <= limit - 1` waits for `limit - 1 >= 0`.
        let clamp = extremum(
            IntExtremum::Max,
            extremum(IntExtremum::Min, local(VALUE), minus_one(local(LIMIT))),
            literal(0),
        );
        let cfg = seeded(clamp);
        let result = key_of(&cfg, RESULT);
        assert!(assumed(&cfg, DiffKey::new(0, result), 0));
        let limit = key_of(&cfg, LIMIT);
        let recorded = cfg
            .payloads()
            .iter()
            .flat_map(|payload| &payload.clamps)
            .any(|c| {
                c.target == result
                    && c.operand == limit
                    && c.operand_offset == -1
                    && c.bound == 0
                    && c.bound_offset == 0
                    && c.outer == Extremum::Max
            });
        assert!(recorded);
        assert!(
            !assumed(&cfg, DiffKey::new(result, limit), -1),
            "the ceiling must not be assumed before the solver orders the bounds"
        );
    }

    #[test]
    fn test_seed_min_call_with_an_untracked_operand_keeps_the_other_edge() {
        // `min(value * value, limit)` — the product is not an affine term.
        let product = node(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Mul,
            lhs: Box::new(local(VALUE)),
            rhs: Box::new(local(VALUE)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }));
        let cfg = seeded(extremum(IntExtremum::Min, product, local(LIMIT)));
        let (result, limit) = (key_of(&cfg, RESULT), key_of(&cfg, LIMIT));
        assert!(assumed(&cfg, DiffKey::new(result, limit), 0));
    }
}
