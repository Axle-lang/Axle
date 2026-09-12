//! Drop the `count < 0` guard of an array allocation whose count is proven
//! non-negative.
//!
//! # Why this is a pass and not a line in `alloc_routing`
//!
//! `MallocRuntimeCheck` is documented as downgraded "when `count` is **provably**
//! positive", and `alloc_routing::decide_malloc_array` can only check whether the
//! count is a non-negative *literal* — because of where it sits. In the analyses
//! schedule `alloc_routing` runs long before `range`, so when it decides, no
//! interval analysis has run at all and a literal is the only evidence in
//! existence. Every `malloc<T>(n)` whose count was an expression therefore kept a
//! compare, a branch and a panic block, however tightly bounded `n` was.
//!
//! This pass asks the same question after the facts exist, and only ever answers
//! it the same way `alloc_routing` would have with them in hand.
//!
//! # Which way it errs
//!
//! It only ever writes [`MallocRuntimeCheck::None`], so an un-run pass leaves
//! every guard standing, and an unproven count keeps its own. The proof is
//! `range`'s recorded interval for the count node — never the expression's shape.
//!
//! And the failure is not silent even so. A negative count that reached the size
//! computation is read **unsigned** there (`-1` becomes ~1.8·10¹⁹), so the
//! `count × sizeof(elem)` product overflows and `emit_checked_total_bytes` traps.
//! The two guards cover each other, which is exactly why the overflow trap must
//! not be discharged on the strength of *this* fact: non-negativity is what makes
//! the product's unsigned reading meaningful, and discharging the trap needs a
//! proven **upper** bound instead.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirProgram, MallocRuntimeCheck};

use axle_sema_kernel::interval::Interval;

use crate::hir_analyses::nonneg_facts::{interval_proves_nonneg, SRC_RANGE};

/// Downgrade every array allocation whose element count `range` proved
/// non-negative.
///
/// Not on a stdlib build. A generic stdlib method's HIR is serialised into
/// `stdlib_meta.bin` as its `generic_body` and reconstructed in every user
/// program, so a stamp written here would be a guard decision *frozen* at
/// stdlib-build time and shipped — and the compile that consumes it can no longer
/// see the reasoning that produced it. The user compile re-runs this pass over
/// its own program, which is the only place the whole program is in view.
pub(crate) fn run(program: &mut HirProgram) {
    if program.is_stdlib_build {
        return;
    }
    // Disjoint fields: the proven intervals are read while the bodies are
    // rewritten, so neither borrow needs a snapshot.
    let proven = &program.nonneg_values;
    for f in program.functions.iter_mut() {
        let mut d = Downgrade { proven };
        d.visit_block(&mut f.body);
    }
}

struct Downgrade<'a> {
    proven: &'a HashMap<HirNodeId, Interval>,
}

impl Downgrade<'_> {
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
}

impl HirVisitMut for Downgrade<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if let HirExprKind::MallocArray(m) = &mut expr.kind {
            if self.proves_nonneg(m.count.id) {
                m.runtime_check = MallocRuntimeCheck::None;
            }
        }
    }
}
