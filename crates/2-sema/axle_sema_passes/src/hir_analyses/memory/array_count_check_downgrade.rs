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
//! The sign guard is only ever dropped, to [`ArrayCountCheck::None`], on a proof:
//! an un-run pass leaves every guard standing, and an unproven count keeps its
//! own. The ceiling is rewritten from `range`'s interval each time — a
//! [`CountCeiling::AtMost`] when the interval has an upper bound the size
//! arithmetic can rely on, [`CountCeiling::Unproven`] otherwise — so it too
//! claims nothing `range` did not record. The proof is `range`'s interval for
//! the count node, never the expression's shape.
//!
//! The two facts are separate on purpose. A negative count that reached the size
//! computation is read **unsigned** there (`-1` becomes ~1.8·10¹⁹), so the
//! `count × sizeof(elem)` product overflows and `emit_checked_total_bytes` traps:
//! the two guards cover each other, and neither is discharged on the strength of
//! the other's proof. Non-negativity is what makes the product's unsigned reading
//! meaningful; discharging the trap needs a proven **upper** bound, and a
//! negative floor makes that bound say nothing about the value the multiply reads.
//!
//! # The journal
//!
//! Each counted allocation files two decision-journal lines, one per guard: the
//! rule that dropped it, or the premise `range` did not supply (`journal`). The
//! stamp is derived from the same verdicts the lines are filed from.

use std::collections::HashMap;

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof};
use axle_interval::Interval;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use crate::hir_analyses::nonneg_facts::{interval_proves_nonneg, SRC_RANGE};

use journal::{CountGap, CountVerdicts};

mod journal;

/// Stamp every counted array allocation's [`ArrayCountProof`] from `range`'s
/// intervals.
///
/// The proof is never serialised: a generic stdlib body carried in
/// `stdlib_meta.bin` arrives with both guards, and the compile that consumes it
/// re-runs `alloc_routing` and this pass over its own program. So a stdlib build
/// stamps its own bodies as any build does, and no decision it takes is shipped
/// to a program it cannot see.
///
/// Each allocation of an emitted body files the verdict of both guards in the
/// decision journal. A template body is stamped and not journalled: it is
/// emitted by no one, and `range` never bounded a node of it, so a refusal filed
/// there would read as one about the instances that carry the work.
pub(crate) fn run(program: &mut HirProgram) {
    // Disjoint fields: the proven intervals are read while the bodies are
    // rewritten, so neither borrow needs a snapshot.
    let proven = &program.nonneg_values;
    for f in program.functions.iter_mut() {
        let journal = match f.is_template_body {
            true => JournalScope::Skipped,
            false => JournalScope::Filed,
        };
        let mut d = CountProofStamp { proven, journal };
        d.visit_block(&mut f.body);
    }
}

/// Whether the allocations of a body file their verdicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JournalScope {
    /// The body is emitted: its verdicts are filed.
    Filed,
    /// The body is a template: nothing is filed.
    Skipped,
}

struct CountProofStamp<'a> {
    proven: &'a HashMap<HirNodeId, Interval>,
    journal: JournalScope,
}

impl CountProofStamp<'_> {
    /// `Ok` when `range` recorded an interval for `node` that proves `>= 0`.
    ///
    /// The recorded entry is re-tested rather than trusted for its presence
    /// alone: `nonneg_values` is also the carrier for bounds an `llvm.assume`
    /// reads, and a consumer that reads presence as proof would inherit whatever
    /// a future writer decides to park there.
    fn proves_nonneg(&self, node: HirNodeId) -> Result<(), CountGap> {
        let interval = self
            .proven
            .get(&node)
            .copied()
            .ok_or(CountGap::NoInterval)?;
        match interval {
            Interval::Empty => Err(CountGap::Unreachable),
            Interval::Range { .. } => match interval_proves_nonneg(interval, SRC_RANGE) {
                true => Ok(()),
                false => Err(CountGap::MayBeNegative),
            },
        }
    }

    /// The upper end of `range`'s interval for `node`, when it is a ceiling the
    /// size arithmetic can rely on.
    ///
    /// `⊥` says the node is unreachable, a claim about no value at all, so it is
    /// no ceiling; a negative floor makes the upper end say nothing about the
    /// unsigned value the multiply reads; and an upper end past `u64` is not
    /// representable.
    fn ceiling(&self, node: HirNodeId) -> Result<u64, CountGap> {
        let interval = self
            .proven
            .get(&node)
            .copied()
            .ok_or(CountGap::NoInterval)?;
        let Interval::Range { lo, hi } = interval else {
            return Err(CountGap::Unreachable);
        };
        if lo < 0 {
            return Err(CountGap::MayBeNegative);
        }
        u64::try_from(hi).map_err(|_| CountGap::NotBoundedAbove)
    }

    /// What `range` proved of the count node `count`, for both guards.
    fn verdicts(&self, count: HirNodeId) -> CountVerdicts {
        CountVerdicts {
            sign: self.proves_nonneg(count),
            ceiling: self.ceiling(count),
        }
    }
}

impl CountVerdicts {
    /// The proof for the allocation, given what it records now.
    fn proof_over(&self, current: ArrayCountProof) -> ArrayCountProof {
        let check = match self.sign {
            Ok(()) => ArrayCountCheck::None,
            Err(_) => current.check,
        };
        ArrayCountProof {
            check,
            ceiling: self.stamped_ceiling(),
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
        let verdicts = self.verdicts(count.id);
        expr.kind
            .set_array_count_proof(verdicts.proof_over(current));
        match self.journal {
            JournalScope::Filed => verdicts.file(expr.id),
            JournalScope::Skipped => {}
        }
    }
}

#[cfg(test)]
mod tests;
