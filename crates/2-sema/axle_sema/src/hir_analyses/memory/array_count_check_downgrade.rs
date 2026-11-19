//! Conclude what is known about the element count of every counted array
//! allocation: whether its `count < 0` guard can go, and the ceiling that
//! discharges its size-overflow trap.
//!
//! # Why this is a pass and not a line in `alloc_routing`
//!
//! `ArrayCountCheck` is documented as downgraded "when `count` is **provably**
//! positive", and `strategy::decide_new_array` can only check whether the
//! count is a non-negative *literal* — because of where it sits. In the analyses
//! schedule `alloc_routing` runs long before `range`, so when it decides, no
//! interval analysis has run at all and a literal is the only evidence in
//! existence. Every `new T[n]` whose count was an expression therefore kept a
//! compare, a branch and a panic block, however tightly bounded `n` was.
//!
//! This pass asks the same question after the facts exist, and only ever answers
//! it the same way `alloc_routing` would have with them in hand. It is also the
//! one reader of `range`'s interval for a count node: codegen reads the
//! [`ArrayCountProof`] stamped on the allocation, never a table keyed by the
//! count's node id, which a pass that rebuilds the node would leave unread.
//!
//! # Which way it errs
//!
//! It only ever writes [`ArrayCountCheck::None`] and a [`CountCeiling::AtMost`],
//! so an un-run pass leaves every guard standing, and an unproven count keeps its
//! own. The proof is `range`'s recorded interval for the count node — never the
//! expression's shape.
//!
//! The two facts are separate on purpose. A negative count that reached the size
//! computation is read **unsigned** there (`-1` becomes ~1.8·10¹⁹), so the
//! `count × sizeof(elem)` product overflows and `emit_checked_total_bytes` traps:
//! the two guards cover each other, and neither is discharged on the strength of
//! the other's proof. Non-negativity is what makes the product's unsigned reading
//! meaningful; discharging the trap needs a proven **upper** bound, and a
//! negative floor makes that bound say nothing about the value the multiply reads.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    ArrayCountCheck, ArrayCountProof, CountCeiling, HirExpr, HirExprKind, HirNodeId, HirProgram,
};

use axle_sema_kernel::interval::Interval;

use crate::hir_analyses::nonneg_facts::{interval_proves_nonneg, SRC_RANGE};

/// Stamp every counted array allocation's [`ArrayCountProof`] from `range`'s
/// intervals.
///
/// The sign guard of a `new T[n]` is not downgraded on a stdlib build. A generic
/// stdlib method's HIR is serialised into `stdlib_meta.bin` as its `generic_body`
/// and reconstructed in every user program, so a `runtime_check` written here
/// would be a guard decision *frozen* at stdlib-build time and shipped — and the
/// compile that consumes it can no longer see the reasoning that produced it. The
/// user compile re-runs this pass over its own program, which is the only place
/// the whole program is in view. The ceiling and the headered repeat's proof are
/// never serialised, so they are stamped on every build.
pub(crate) fn run(program: &mut HirProgram) {
    let drops_persisted_sign_guard = !program.is_stdlib_build;
    // Disjoint fields: the proven intervals are read while the bodies are
    // rewritten, so neither borrow needs a snapshot.
    let proven = &program.nonneg_values;
    for f in program.functions.iter_mut() {
        let mut d = CountProofStamp {
            proven,
            drops_persisted_sign_guard,
        };
        d.visit_block(&mut f.body);
    }
}

struct CountProofStamp<'a> {
    proven: &'a HashMap<HirNodeId, Interval>,
    drops_persisted_sign_guard: bool,
}

impl CountProofStamp<'_> {
    /// `true` when `range` recorded an interval for `node` that proves `>= 0`.
    ///
    /// The recorded entry is re-tested rather than trusted for its presence
    /// alone: `nonneg_values` is also the carrier for bounds an `llvm.assume`
    /// reads, and a consumer that reads presence as proof would inherit whatever
    /// a future writer decides to park there.
    fn proves_nonneg(&self, node: HirNodeId) -> bool {
        self.proven
            .get(&node)
            .copied()
            .is_some_and(|iv| interval_proves_nonneg(iv, SRC_RANGE))
    }

    /// The upper end of `range`'s interval for `node`, when it is a ceiling the
    /// size arithmetic can rely on.
    ///
    /// `⊥` says the node is unreachable, a claim about no value at all, so it is
    /// no ceiling; a negative floor makes the upper end say nothing about the
    /// unsigned value the multiply reads; and an upper end past `u64` is not
    /// representable.
    fn ceiling(&self, node: HirNodeId) -> CountCeiling {
        let Some(Interval::Range { lo, hi }) = self.proven.get(&node).copied() else {
            return CountCeiling::Unproven;
        };
        if lo < 0 {
            return CountCeiling::Unproven;
        }
        match u64::try_from(hi) {
            Ok(at_most) => CountCeiling::AtMost(at_most),
            Err(_) => CountCeiling::Unproven,
        }
    }

    /// The proof for the allocation `kind`, given what it records now.
    fn proof_for(
        &self,
        kind: &HirExprKind,
        count: HirNodeId,
        current: ArrayCountProof,
    ) -> ArrayCountProof {
        let sign_guard_is_persisted = matches!(kind, HirExprKind::NewArray(_));
        let may_drop_sign_guard = self.drops_persisted_sign_guard || !sign_guard_is_persisted;
        let check = if may_drop_sign_guard && self.proves_nonneg(count) {
            ArrayCountCheck::None
        } else {
            current.check
        };
        ArrayCountProof {
            check,
            ceiling: self.ceiling(count),
        }
    }
}

impl HirVisitMut for CountProofStamp<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let (Some(count), Some(current)) = (expr.kind.array_count(), expr.kind.array_count_proof())
        else {
            return;
        };
        let proof = self.proof_for(&expr.kind, count.id, current);
        expr.kind.set_array_count_proof(proof);
    }
}

#[cfg(test)]
mod tests;
