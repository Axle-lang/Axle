//! The one writer of [`DivGuard`] — the fused division plan on the node.
//!
//! # Pipeline role
//!
//! Three passes answer two independent questions about the same operand.
//! [`crate::hir_analyses::div_guard`] (a transform row, ahead of the motion rows)
//! and [`crate::hir_analyses::positive_range`] (an analysis, after them) prove
//! the divisor `>= 1` (no guard needed);
//! [`crate::hir_analyses::loop_invariant_divisor`] proves it loop-invariant (a
//! hoisted reciprocal pays off).
//!
//! [`DivGuard`] is the four-way answer to both at once, so neither half may
//! *assign* it — a second writer that assigned would erase the first's proof
//! and emit a guard-free magic multiply, or a guarded one where none was
//! needed.
//!
//! Entry: a program whose divisions carry whatever earlier halves proved.
//!
//! Exit: the same divisions, each carrying the fusion of that with `half`.
//! Nothing outside the named node set is touched, and no node is ever moved
//! back towards a *weaker* guard by a fusion — only [`stamp_proven_positive`],
//! which owns the whole positivity answer, resets one.

use std::collections::HashSet;

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::verdict::DivGuard;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Which of the two questions a caller has just answered.
///
/// Not a `bool` (CONV-015): at the call site `refine(p, &ids, true)` says
/// nothing about which proof it carries, and the two fuse differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_analyses) enum GuardHalf {
    /// The divisor's interval is bounded below by one, so neither the zero
    /// guard nor the `INT_MIN / -1` guard can fire.
    ProvenPositive,
    /// The divisor is loop-invariant, so the reciprocal may be hoisted. Says
    /// nothing about its sign — both guards stay unless the other half spoke.
    LoopInvariant,
}

impl GuardHalf {
    /// The pass that proves this half, as it renders in a `--emit=hir` dump.
    fn pass(self) -> PassId {
        match self {
            GuardHalf::ProvenPositive => PassId::DivGuard,
            GuardHalf::LoopInvariant => PassId::LoopInvariantDivisor,
        }
    }

    /// The rule this half is proved under — the value that decides which
    /// transformation drops the fused plan.
    fn reason(self) -> Reason {
        match self {
            GuardHalf::ProvenPositive => Reason::ProvenPositiveDivisorRange,
            GuardHalf::LoopInvariant => Reason::DivisorLoopInvariant,
        }
    }

    /// `current` with this half folded in.
    ///
    /// Deliberately total and deliberately monotone: every arm either adds the
    /// half or leaves the plan alone, so the order the two halves are proved in
    /// cannot change the answer. An unsigned operation is left as it is — it has
    /// no `INT_MIN / -1` fault for a positivity proof to discharge, and no
    /// signed magic sequence to hoist.
    fn fuse(self, current: DivGuard) -> DivGuard {
        match (self, current) {
            (GuardHalf::ProvenPositive, DivGuard::Checked) => DivGuard::ProvenPositiveDivisor,
            (GuardHalf::ProvenPositive, DivGuard::MagicMultiplyInvariant) => {
                DivGuard::MagicMultiplyProvenPositive
            }
            (GuardHalf::LoopInvariant, DivGuard::Checked) => DivGuard::MagicMultiplyInvariant,
            (GuardHalf::LoopInvariant, DivGuard::ProvenPositiveDivisor) => {
                DivGuard::MagicMultiplyProvenPositive
            }
            (_, already) => already,
        }
    }
}

/// Fold `half` into the plan of every `Div` / `Mod` node named by `nodes`.
///
/// Called by a pass immediately after it fills its own node-id set, so the two
/// carry the same answer by construction.
pub(in crate::hir_analyses) fn refine(
    program: &mut HirProgram,
    nodes: &HashSet<HirNodeId>,
    half: GuardHalf,
) {
    if nodes.is_empty() {
        return;
    }
    let mut w = Refiner { nodes, half };
    for f in program.iter_user_functions_mut() {
        w.visit_block(&mut f.body);
    }
}

/// Write the **whole** positivity answer onto every `Div` / `Mod` node: the
/// proven-positive plan for a node in `nodes`, and the fully-guarded default for
/// every other one.
///
/// Assigning rather than refining is what makes
/// [`crate::hir_analyses::div_guard`]'s documented "rebuilt from scratch each
/// run" true of the node as well as of the set.
///
/// It is the first writer in the schedule, so there is no other half to
/// erase; a later rerun that dropped a node from the set would otherwise leave
/// the node claiming a proof the set no longer makes.
pub(in crate::hir_analyses) fn stamp_proven_positive(
    program: &mut HirProgram,
    nodes: &HashSet<HirNodeId>,
) {
    let mut w = Authority { nodes };
    for f in program.iter_user_functions_mut() {
        w.visit_block(&mut f.body);
    }
}

/// `true` when `expr` is the kind of node a division plan describes.
fn is_division(expr: &HirExpr) -> bool {
    matches!(&expr.kind, HirExprKind::ArithBinary(a) if matches!(a.op, ArithOp::Div | ArithOp::Mod))
}

struct Refiner<'a> {
    nodes: &'a HashSet<HirNodeId>,
    half: GuardHalf,
}

impl HirVisitMut for Refiner<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if self.nodes.contains(&expr.id) && is_division(expr) {
            let half = self.half;
            if let HirExprKind::ArithBinary(a) = &mut expr.kind {
                let fused = half.fuse(*a.div_facts().guard);
                let plan = Stamped::new(fused, half.pass(), half.reason());
                a.div_mut().set_guard(plan);
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

struct Authority<'a> {
    nodes: &'a HashSet<HirNodeId>,
}

impl HirVisitMut for Authority<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let proven = self.nodes.contains(&expr.id);
        if is_division(expr) {
            if let HirExprKind::ArithBinary(a) = &mut expr.kind {
                if proven {
                    let plan = Stamped::new(
                        DivGuard::ProvenPositiveDivisor,
                        PassId::DivGuard,
                        Reason::ProvenPositiveDivisorRange,
                    );
                    a.div_mut().set_guard(plan);
                } else if let Some(div) = a.div.as_mut() {
                    // Only an already-allocated plan can hold a stale claim;
                    // allocating one to write the default into would defeat the
                    // point of boxing it.
                    div.set_guard(Stamped::conservative(DivGuard::Checked));
                }
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::HirArithBinary;
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    #[test]
    fn test_fuse_positive_then_invariant_reaches_the_combined_plan() {
        let g = GuardHalf::ProvenPositive.fuse(DivGuard::Checked);
        assert_eq!(g, DivGuard::ProvenPositiveDivisor);
        assert_eq!(
            GuardHalf::LoopInvariant.fuse(g),
            DivGuard::MagicMultiplyProvenPositive
        );
    }

    #[test]
    fn test_fuse_invariant_then_positive_reaches_the_same_plan() {
        // The order the two proofs land in is a schedule detail; the plan must
        // not depend on it, or one pass silently erases the other's guard.
        let g = GuardHalf::LoopInvariant.fuse(DivGuard::Checked);
        assert_eq!(g, DivGuard::MagicMultiplyInvariant);
        assert_eq!(
            GuardHalf::ProvenPositive.fuse(g),
            DivGuard::MagicMultiplyProvenPositive
        );
    }

    #[test]
    fn test_fuse_never_drops_a_half_already_proved() {
        // Re-applying a half must be idempotent: a second pass over the same
        // node cannot demote `MagicMultiplyProvenPositive` back to one half.
        for half in [GuardHalf::ProvenPositive, GuardHalf::LoopInvariant] {
            assert_eq!(
                half.fuse(DivGuard::MagicMultiplyProvenPositive),
                DivGuard::MagicMultiplyProvenPositive
            );
        }
    }

    /// An unsigned `/` needs the zero guard and not the `INT_MIN / -1` one,
    /// and that shape is decided by `HirArithBinary::signedness` at the emit
    /// site — not by a `DivGuard` variant.
    ///
    /// A `DivGuard::UnsignedZeroGuardOnly` variant would encode that fact a
    /// second time, and no pass writes one. Two encodings of one fact is the
    /// drift channel this whole area exists to close: a node carrying `Checked`
    /// with an unsigned `signedness`, the two saying different things about the
    /// same division. This test pins the surviving rule.
    #[test]
    fn test_unsigned_division_takes_its_guard_shape_from_the_signedness_stamp() {
        use axle_hir_core::ty::ScalarSignedness;
        // The plan is over the *guard proof*, which is signedness-blind: a
        // divisor proven `>= 1` discharges the zero clause either way.
        assert!(DivGuard::Checked.needs_zero_guard());
        assert!(!DivGuard::ProvenPositiveDivisor.needs_zero_guard());
        // And the *shape* of what a `Checked` node emits comes from the stamp.
        assert!(!ScalarSignedness::Unsigned.is_signed());
        assert!(ScalarSignedness::Signed.is_signed());
    }

    /// `100 / 4` at node `id`, with its operands on the nodes after it.
    fn division(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Div,
                lhs: Box::new(HirExpr::new(
                    HirNodeId::new(id + 100),
                    Span::dummy(),
                    HirType::I64,
                    HirExprKind::IntLiteral(100),
                )),
                rhs: Box::new(HirExpr::new(
                    HirNodeId::new(id + 200),
                    Span::dummy(),
                    HirType::I64,
                    HirExprKind::IntLiteral(4),
                )),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    /// [`division`] with a plan already written, as an earlier writer leaves it.
    fn division_planned(id: u32, guard: DivGuard) -> HirExpr {
        let mut expr = division(id);
        if let HirExprKind::ArithBinary(a) = &mut expr.kind {
            a.div_mut().set_guard(Stamped::new(
                guard,
                PassId::DivGuard,
                Reason::ProvenPositiveDivisorRange,
            ));
        }
        expr
    }

    /// The provenance of the only division a [`program_of`] program holds.
    fn only_provenance(program: &HirProgram) -> (PassId, Reason) {
        let HirStmtKind::Expression(e) = &program.functions[0].body.stmts[0].kind else {
            panic!("the fixture body is one division statement");
        };
        let HirExprKind::ArithBinary(a) = &e.kind else {
            panic!("the fixture statement is an arithmetic binary");
        };
        let guard = a.div_facts().guard;
        (guard.by, guard.why)
    }

    /// A program whose one function holds each division as a statement.
    fn program_of(divisions: Vec<HirExpr>) -> HirProgram {
        let stmts = divisions
            .into_iter()
            .map(|expr| HirStmt::new(HirStmtKind::Expression(expr), Span::dummy()))
            .collect();
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        });
        program
    }

    /// The plan of the only division a [`program_of`] program holds.
    fn only_guard(program: &HirProgram) -> DivGuard {
        let HirStmtKind::Expression(e) = &program.functions[0].body.stmts[0].kind else {
            panic!("the fixture body is one division statement");
        };
        let HirExprKind::ArithBinary(a) = &e.kind else {
            panic!("the fixture statement is an arithmetic binary");
        };
        *a.div_facts().guard
    }

    fn node_set(ids: &[u32]) -> HashSet<HirNodeId> {
        ids.iter().map(|&id| HirNodeId::new(id)).collect()
    }

    #[test]
    fn test_stamp_proven_positive_marks_a_division_in_the_set() {
        let mut p = program_of(vec![division(10)]);
        stamp_proven_positive(&mut p, &node_set(&[10]));
        assert_eq!(only_guard(&p), DivGuard::ProvenPositiveDivisor);
    }

    /// The authority is the first writer, so a plan left on a division no longer
    /// proven must not survive a rerun.
    #[test]
    fn test_stamp_proven_positive_clears_a_stale_claim_outside_the_set() {
        let mut p = program_of(vec![division_planned(10, DivGuard::ProvenPositiveDivisor)]);
        stamp_proven_positive(&mut p, &node_set(&[]));
        assert_eq!(only_guard(&p), DivGuard::Checked);
    }

    #[test]
    fn test_refine_leaves_a_division_outside_the_set_unchanged() {
        let mut p = program_of(vec![division(10)]);
        refine(&mut p, &node_set(&[11]), GuardHalf::ProvenPositive);
        assert_eq!(only_guard(&p), DivGuard::Checked);
    }

    /// A half that adds nothing to the plan must leave the provenance of the
    /// pass that established it; otherwise the journal credits a rule that
    /// proved nothing.
    #[test]
    fn test_refine_a_half_that_changes_nothing_keeps_the_established_provenance() {
        let mut p = program_of(vec![division_planned(
            10,
            DivGuard::MagicMultiplyProvenPositive,
        )]);
        refine(&mut p, &node_set(&[10]), GuardHalf::LoopInvariant);
        assert_eq!(only_guard(&p), DivGuard::MagicMultiplyProvenPositive);
        assert_eq!(
            only_provenance(&p),
            (PassId::DivGuard, Reason::ProvenPositiveDivisorRange)
        );
    }

    /// A fusion that changes the plan is credited to the half that completed
    /// it: the plan then states both proofs, and the journal names the pass that
    /// made it so.
    #[test]
    fn test_refine_a_completing_half_takes_the_credit_for_the_fused_plan() {
        let mut p = program_of(vec![division_planned(10, DivGuard::ProvenPositiveDivisor)]);
        refine(&mut p, &node_set(&[10]), GuardHalf::LoopInvariant);
        assert_eq!(only_guard(&p), DivGuard::MagicMultiplyProvenPositive);
        assert_eq!(
            only_provenance(&p),
            (PassId::LoopInvariantDivisor, Reason::DivisorLoopInvariant)
        );
    }

    /// The door folds the half into the plan the node already holds, through the
    /// shared fuse rule, rather than overwriting it.
    #[test]
    fn test_refine_folds_the_positive_half_into_an_invariant_plan_in_the_set() {
        let mut p = program_of(vec![division_planned(10, DivGuard::MagicMultiplyInvariant)]);
        refine(&mut p, &node_set(&[10]), GuardHalf::ProvenPositive);
        assert_eq!(only_guard(&p), DivGuard::MagicMultiplyProvenPositive);
    }
}
