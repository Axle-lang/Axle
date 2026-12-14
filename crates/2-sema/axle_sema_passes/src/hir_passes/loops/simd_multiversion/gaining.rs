//! The loops of each function the vectoriser rewrites on float lanes at the
//! copy's level, asked once per body.
//!
//! The answer is the rewrite itself run on scratch copies
//! (`auto_vectorize::accepted_loops`), the costliest question the pass asks.
//! Loop outlining and the copy selection both need it; this table asks it once
//! per function and keeps it until the function's body changes, when the
//! caller that moved a loop out forgets its entry.

use std::collections::HashMap;

use axle_common::SimdCapabilities;
use axle_hir_core::ids::{FunctionId, HirNodeId};

use axle_hir::program::HirFunction;

use crate::hir_passes::loops::auto_vectorize::{self, LaneKind};

/// The anchors of every function's gaining loops, by function.
pub(super) struct GainingLoops {
    upgraded: SimdCapabilities,
    by_function: HashMap<FunctionId, Vec<HirNodeId>>,
}

impl GainingLoops {
    /// An empty table for a copy that executes `upgraded`.
    pub(super) fn at(upgraded: SimdCapabilities) -> Self {
        Self {
            upgraded,
            by_function: HashMap::new(),
        }
    }

    /// The anchors of the loops of `f` the vectoriser rewrites on float lanes:
    /// the rewrites a copy runs faster than the build's level does. An integer
    /// loop gains only the register width, not worth a second body.
    pub(super) fn of(&mut self, f: &HirFunction) -> &[HirNodeId] {
        let upgraded = self.upgraded;
        self.by_function.entry(f.id).or_insert_with(|| {
            auto_vectorize::accepted_loops(f, upgraded)
                .into_iter()
                .filter(|accepted| accepted.lanes == LaneKind::Float)
                .map(|accepted| accepted.anchor)
                .collect()
        })
    }

    /// Drop the answer for a function whose body changed.
    pub(super) fn forget(&mut self, f: FunctionId) {
        self.by_function.remove(&f);
    }
}
