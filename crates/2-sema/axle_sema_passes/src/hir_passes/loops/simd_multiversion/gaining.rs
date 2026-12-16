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

use super::outline::{leaves_enough_around, outermost_loop_sizes, statements_in, HotLoops};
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
            // A float lane needs a float in the body: the probe, which clones
            // the locals and builds the alias map, is spared a body with none.
            if !f.body.holds_float_value() {
                return Vec::new();
            }
            auto_vectorize::accepted_loops(f, upgraded)
                .into_iter()
                .filter(|accepted| accepted.lanes == LaneKind::Float)
                .map(|accepted| accepted.anchor)
                .collect()
        })
    }

    /// Whether `f` is little more than the loops the vectoriser rewrites on float
    /// lanes in it: copied whole, it then costs about what its loops alone would.
    /// A larger function gains through its loops only once they have moved out.
    pub(super) fn float_loops_make_up_most_of(&mut self, f: &HirFunction) -> bool {
        // An upper bound first, from the shape alone: if the function holds enough
        // besides all of its loops, it holds enough besides the gaining ones, and
        // the vectoriser need not be asked.
        let all_loops: usize = outermost_loop_sizes(&f.body).into_iter().sum();
        let total = f.body.stmt_count();

        if all_loops == 0 || leaves_enough_around(total, all_loops) {
            return false;
        }

        let loops: usize = HotLoops::accepted(f, self.of(f))
            .iter()
            .map(|(_, stmt)| statements_in(stmt))
            .sum();
        loops > 0 && !leaves_enough_around(total, loops)
    }

    /// Drop the answer for a function whose body changed.
    pub(super) fn forget(&mut self, f: FunctionId) {
        self.by_function.remove(&f);
    }
}
