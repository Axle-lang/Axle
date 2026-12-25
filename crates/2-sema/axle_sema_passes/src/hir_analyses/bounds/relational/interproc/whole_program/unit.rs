//! One function as the whole-program fixpoint sees it: its prepared inputs,
//! whether every caller is recorded, and what one solve of it produced.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId};

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::dataflow::{self, EdgeKind};
use axle_sema_kernel::relational::Dbc;

use super::assumed::Assumed;
use crate::hir_analyses::relational::container::grow::GrowHelper;
use crate::hir_analyses::relational::dataflow::flow::{self, NodeFacts, SolveInputs};
use crate::hir_analyses::relational::dataflow::harvest::Harvest;
use crate::hir_analyses::relational::graph::cfg::Cfg;
use crate::hir_analyses::relational::invariant::InvEdge;
use crate::hir_analyses::relational::methods::MethodTable;

/// Whether a unit's callers are all recorded — the gate an entry fact is
/// concluded behind.
///
/// Three states, not a `bool`: the unit is built before the fixpoint has asked
/// the sealed-callee table once for the whole solve, so a bare `false` would be
/// indistinguishable from a decided "not sealed". Reading is fail-closed — only
/// [`Self::Sealed`] yields call sites — so an [`Self::Undecided`] unit is treated
/// exactly as [`Self::Open`] one, never as sealed by omission.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum SealState {
    /// The fixpoint has not yet consulted the sealed-callee table for this unit.
    #[default]
    Undecided,
    /// Every call into this function is recorded by some unit of the solve.
    Sealed,
    /// A caller exists that no unit records (a value call, an override, an
    /// export); no entry fact may be concluded from the recorded sites alone.
    Open,
}

impl SealState {
    /// Whether the recorded call sites may be read as *every* call.
    pub(crate) fn is_sealed(self) -> bool {
        matches!(self, SealState::Sealed)
    }
}

/// One function's prepared analysis inputs, built once and re-solved each round.
pub(crate) struct Unit<'a> {
    pub(crate) fid: FunctionId,
    pub(crate) name: String,
    pub(crate) scan: Cfg<'a>,
    pub(crate) nonneg: HashSet<LocalId>,
    pub(crate) inv: Vec<InvEdge>,
    pub(crate) param_count: usize,
    /// Every call into this function is one the units record, so an entry fact
    /// may be concluded from its call sites. [`SealState::Undecided`] until the
    /// fixpoint decides it once for the whole solve; an undecided or open unit
    /// has no sites.
    pub(crate) sealed: SealState,
    /// What the passes downstream read off the solved unit.
    pub(crate) harvest: Harvest,
}

/// What every solve needs besides the unit: the capacity-setting helpers and
/// the method table, both program-wide and read-only.
#[derive(Clone, Copy)]
pub(crate) struct SolveContext<'a> {
    pub(crate) helpers: &'a HashMap<FunctionId, GrowHelper>,
    pub(crate) table: &'a MethodTable,
}

/// One converged solve of a unit: its entry seed and the out-state of every node.
pub(crate) struct UnitSolution {
    pub(crate) entry: Dbc,
    pub(crate) out: Vec<NodeFacts>,
}

/// A unit's solution, or `None` when its solve did not converge: nothing is
/// trusted then.
pub(crate) type UnitState = Option<UnitSolution>;

impl Unit<'_> {
    /// Solves the unit to convergence under `assumed`; `None` when it does not
    /// converge.
    pub(super) fn solve(
        &mut self,
        context: SolveContext<'_>,
        assumed: &Assumed,
    ) -> Option<UnitSolution> {
        let (entry, out) = flow::solve_unit(SolveInputs {
            scan: &mut self.scan,
            nonneg: &self.nonneg,
            inv: &self.inv,
            helpers: context.helpers,
            table: context.table,
            assumed,
        })?;
        Some(UnitSolution { entry, out })
    }

    /// How many nodes the unit's CFG has.
    pub(super) fn node_count(&self) -> usize {
        self.scan.preds().len()
    }

    /// The loop headers of the unit's CFG, in node order.
    pub(super) fn loop_headers(&self) -> impl Iterator<Item = usize> {
        dataflow::back_edge_targets(self.scan.preds())
            .into_iter()
            .enumerate()
            .filter_map(|(header, is_loop)| is_loop.then_some(header))
    }
}

impl UnitSolution {
    /// The state entering `node`: the meet of its predecessors' out-states.
    pub(super) fn state_entering(&self, unit: &Unit, node: usize) -> NodeFacts {
        dataflow::in_state(unit.scan.preds(), &self.out, &self.seed(), node)
    }

    /// The state arriving at `header` over its back edges only — what the body
    /// re-establishes, as opposed to what the entry path supplies.
    pub(super) fn state_over_back_edges(&self, unit: &Unit, header: usize) -> NodeFacts {
        dataflow::in_state_from(
            unit.scan.preds(),
            &self.out,
            &Lifted::Unreached,
            header,
            EdgeKind::Back,
        )
    }

    /// The state arriving at `header` from everywhere *except* its back edges —
    /// the loop's entry path, which supplies the induction's base case.
    pub(super) fn state_over_entry_path(&self, unit: &Unit, header: usize) -> NodeFacts {
        dataflow::in_state_from(
            unit.scan.preds(),
            &self.out,
            &self.seed(),
            header,
            EdgeKind::Entry,
        )
    }

    /// The entry seed, as the state the function's first node is entered with.
    fn seed(&self) -> NodeFacts {
        Lifted::Facts(self.entry.clone())
    }
}
