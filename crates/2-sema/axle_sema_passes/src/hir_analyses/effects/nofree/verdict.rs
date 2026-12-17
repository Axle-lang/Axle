//! What the `nofree` taint concludes about one function.
//!
//! Entry: the functions the walk seeded with the reason each one frees itself,
//! and the set of call-graph nodes the taint reached. Exit: a [`FreeVerdict`]
//! per node — free-free, freeing by its own body, or freeing through a callee.
//! The stamp reads the same reached set the verdict does, so the journal line is
//! the decision taken.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;

use axle_sema_facts::call::sites::CallSites;

/// Why a function's own body frees, independent of who it calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FreeCause {
    /// The function resets an arena at every exit.
    ResetsArena,
    /// A teardown statement, or a refcount release that frees at zero.
    ReleasesStorage,
    /// A `spawn`, `await` or coroutine creation, running opaque code.
    RunsOpaqueCode,
    /// A call site resolves to no callee, so it may reach anything.
    UnresolvedCall,
}

/// The conclusion about one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FreeVerdict {
    /// Nothing the function runs frees.
    FreesNothing,
    /// The function's own body frees.
    Frees(FreeCause),
    /// A function it calls may free; the callee is named when the graph has one
    /// the taint reached.
    ReachesFreeing { callee: Option<FunctionId> },
}

/// The seeds of the taint and the nodes it reached.
pub(super) struct FreeSpread {
    /// Per call-graph node, why that function frees itself.
    pub(super) causes: HashMap<u32, FreeCause>,
    /// Every node that may free: the seeds and their transitive callers.
    pub(super) may_free: HashSet<u32>,
}

impl FreeSpread {
    /// The verdict for the function at `node`, given each node's callees.
    pub(super) fn verdict(
        &self,
        node: u32,
        successors: &[Vec<usize>],
        sites: &CallSites,
    ) -> FreeVerdict {
        if !self.may_free.contains(&node) {
            return FreeVerdict::FreesNothing;
        }
        if let Some(cause) = self.causes.get(&node) {
            return FreeVerdict::Frees(*cause);
        }
        let callee = successors
            .get(node as usize)
            .into_iter()
            .flatten()
            .filter(|&&successor| successor != node as usize)
            .find(|&&successor| self.may_free.contains(&(successor as u32)))
            .and_then(|&successor| sites.graph.nodes().get(successor).copied());
        FreeVerdict::ReachesFreeing { callee }
    }
}
