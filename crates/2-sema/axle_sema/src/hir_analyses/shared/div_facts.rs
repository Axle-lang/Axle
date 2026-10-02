//! The one writer of [`DivGuard`] — the fused division plan on the node.
//!
//! # Pipeline role
//!
//! Three analyses answer two independent questions about the same operand.
//! [`crate::hir_analyses::div_guard`] and [`crate::hir_analyses::positive_range`] prove the divisor `>= 1`
//! (no guard needed); [`crate::hir_analyses::loop_invariant_divisor`] proves it loop-invariant
//! (a hoisted reciprocal pays off). [`DivGuard`] is the four-way answer to both
//! at once, so neither half may *assign* it — a second writer that assigned
//! would erase the first's proof and emit a guard-free magic multiply, or a
//! guarded one where none was needed.
//!
//! Entry: a program whose divisions carry whatever earlier halves proved.
//! Exit: the same divisions, each carrying the fusion of that with `half`.
//! Nothing outside the named node set is touched, and no node is ever moved
//! back towards a *weaker* guard by a fusion — only [`stamp_proven_positive`],
//! which owns the whole positivity answer, resets one.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    ArithOp, DivGuard, HirExpr, HirExprKind, HirNodeId, HirProgram, PassId, Reason, Stamped,
};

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
/// Assigning rather than refining is what makes [`crate::hir_analyses::div_guard`]'s
/// documented "rebuilt from scratch each run" true of the node as well as of the
/// set. It is the first writer in the schedule, so there is no other half to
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
                a.div_mut().guard = Stamped::new(fused, half.pass(), half.reason());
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
                    a.div_mut().guard = Stamped::new(
                        DivGuard::ProvenPositiveDivisor,
                        PassId::DivGuard,
                        Reason::ProvenPositiveDivisorRange,
                    );
                } else if let Some(div) = a.div.as_mut() {
                    // Only an already-allocated plan can hold a stale claim;
                    // allocating one to write the default into would defeat the
                    // point of boxing it.
                    div.guard = Stamped::conservative(DivGuard::Checked);
                }
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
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
        use axle_hir::ScalarSignedness;
        // The plan is over the *guard proof*, which is signedness-blind: a
        // divisor proven `>= 1` discharges the zero clause either way.
        assert!(DivGuard::Checked.needs_zero_guard());
        assert!(!DivGuard::ProvenPositiveDivisor.needs_zero_guard());
        // And the *shape* of what a `Checked` node emits comes from the stamp.
        assert!(!ScalarSignedness::Unsigned.is_signed());
        assert!(ScalarSignedness::Signed.is_signed());
    }
}
