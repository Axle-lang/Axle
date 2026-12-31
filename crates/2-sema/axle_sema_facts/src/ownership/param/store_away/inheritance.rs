//! What a parameter inherits from the callees it is handed to.
//!
//! ```text
//!  fn keep(mut b : Box, xs : i64[]) { b.data = xs; }        keep.xs   Sole
//!                                                              │
//!                                                              ▼ inherits
//!  fn pass(mut b : Box, xs : i64[]) { keep(mut b, xs); }    pass.xs   Sole
//! ```
//!
//! Each parameter is a node, flattened to a number by [`ParamIndex`]: the kernel that
//! carries the rungs along never learns what a node stands for (R-09).
//!
//! Entry: the rung each body keeps its parameters at by itself, and the positions it hands
//! them to. Exit: the strongest rung each parameter is kept at, callees included. An
//! inheritance that cannot be recorded reads as [`Keep::Retained`], which leaks.

use axle_hir::program::HirProgram;

use axle_sema_kernel::dataflow::{propagate_joined, ExpansionCap, Unsettled};
use axle_sema_kernel::graph::cfg::CfgGraph;

use crate::call::param_index::{param_flow_graph, ParamIndex};
use crate::call::resolve::FunctionIndex;
use crate::ownership::param::keep::Keep;

use super::body_flows::Forward;
use super::StoreAwayTable;

/// The parameters of a program, and which of them inherits from which.
pub(super) struct KeepInheritance {
    functions: FunctionIndex,
    params: ParamIndex,
    /// An edge runs from the parameter of a callee to the one that inherits its rung.
    heirs: CfgGraph<()>,
    /// The rungs known before anything is inherited.
    known: Vec<(u32, Keep)>,
}

impl KeepInheritance {
    /// `None` when the parameters do not fit one node each: no inheritance could be trusted.
    pub(super) fn between_parameters_of(program: &HirProgram) -> Option<Self> {
        let params = ParamIndex::new(program);
        let heirs = param_flow_graph(&params).ok()?;
        Some(Self {
            functions: FunctionIndex::new(program),
            params,
            heirs,
            known: Vec::new(),
        })
    }

    /// The function at `position` keeps each of its parameters at least at this rung.
    pub(super) fn start_from(&mut self, position: usize, kept: &[Keep]) {
        let params = self.params.nodes_of(position).zip(kept);
        let held = params.filter(|(_, keep)| keep.may_be_kept());
        self.known
            .extend(held.map(|(param, keep)| (param as u32, *keep)));
    }

    /// The function at `position` hands one of its parameters to a callee, and keeps it as
    /// the callee does.
    pub(super) fn inherit(&mut self, position: usize, forward: &Forward) {
        let Some(ours) = self.params.of(position, forward.ours.index()) else {
            return;
        };
        let callee = self.functions.of(forward.callee);
        let theirs = callee.and_then(|callee| self.params.of(callee, forward.callee_param));
        let is_recorded = theirs.is_some_and(|theirs| self.heirs.add_edge(theirs, ours).is_ok());
        if !is_recorded {
            self.known.push((ours as u32, Keep::Retained));
        }
    }

    /// The rung of every parameter, once each has inherited all it can.
    pub(super) fn settled(self) -> StoreAwayTable {
        let heirs = self.heirs.succ();
        let heirs_of = |param: u32| {
            let heirs = heirs.get(param as usize).map_or(&[][..], Vec::as_slice);
            heirs.iter().map(|heir| *heir as u32)
        };
        let rungs = propagate_joined(
            self.params.len(),
            Keep::Nothing,
            self.known,
            heirs_of,
            |held, incoming| held.join(*incoming),
            ExpansionCap::RECOMMENDED,
        );
        // A join that did not settle is answered by more than it found, never by less.
        let rungs = rungs.unwrap_or_else(Unsettled::over_approximation);
        self.params.explode_labels(&rungs)
    }
}
