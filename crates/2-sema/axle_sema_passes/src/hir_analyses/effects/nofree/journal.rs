//! The decision journal's record of each function `nofree` considers.
//!
//! Entry: the taint's seeds and the nodes it reached, once the call graph is
//! built; or the refusal to build it. Exit: one line per user function — the
//! rule it was proven free-free under, or the first premise it lacked: its own
//! free, or the callee the taint came through. A function with no body in this
//! build is not a candidate and files nothing. When the graph cannot be built,
//! one line says that nothing was proven, since per-function lines would all be
//! the same sentence.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;

use axle_hir::program::HirProgram;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::call::sites::CallSites;
use axle_sema_kernel::graph::cfg::CfgError;

use super::verdict::{FreeCause, FreeSpread, FreeVerdict};
use super::PASS_NAME;

/// File that no function was proven free-free because the graph refused an edge.
pub(super) fn file_call_graph_refusal(refusal: &CfgError) {
    record(|| Decision {
        pass: PASS_NAME,
        function: None,
        node: None,
        subject: Subject::NoFree,
        outcome: Outcome::Declined(Blocker::CallGraphNotBuilt),
        detail: format!(
            "no function was proven free-free, because the call graph refused an edge: {refusal}"
        ),
    });
}

impl FreeSpread {
    /// File one line for each user function of `program`.
    pub(super) fn file(&self, program: &HirProgram, sites: &CallSites) {
        let successors = sites.graph.succ();
        let candidates = program
            .functions
            .iter()
            .enumerate()
            .filter(|(_, function)| function.holds_a_body());
        for (node, function) in candidates {
            let verdict = self.verdict(node as u32, &successors, sites);
            verdict.file(function.id);
        }
    }
}

impl FreeVerdict {
    fn file(self, function: FunctionId) {
        record(|| {
            let (outcome, detail) = match self {
                FreeVerdict::FreesNothing => (
                    Outcome::Applied(Reason::NoPathFrees),
                    "no statement or expression of the body frees, and every function it calls frees nothing".to_string(),
                ),
                FreeVerdict::Frees(cause) => {
                    let (blocker, detail) = cause.blocker();
                    (Outcome::Declined(blocker), detail)
                }
                FreeVerdict::ReachesFreeing { callee } => (
                    Outcome::Declined(Blocker::CalleeMayFree),
                    Self::callee_words(callee),
                ),
            };
            Decision {
                pass: PASS_NAME,
                function: Some(function),
                node: None,
                subject: Subject::NoFree,
                outcome,
                detail,
            }
        });
    }

    fn callee_words(callee: Option<FunctionId>) -> String {
        match callee {
            Some(callee) => format!("the function calls fn#{}, which may free", callee.0),
            None => "a function it calls may free".to_string(),
        }
    }
}

impl FreeCause {
    fn blocker(self) -> (Blocker, String) {
        match self {
            FreeCause::ResetsArena => (
                Blocker::BodyResetsArena,
                "the function resets an arena at every exit, which releases the arena's blocks".to_string(),
            ),
            FreeCause::ReleasesStorage => (
                Blocker::BodyReleasesStorage,
                "the body holds a teardown statement or a refcount release, which frees at zero".to_string(),
            ),
            FreeCause::RunsOpaqueCode => (
                Blocker::BodyRunsOpaqueCode,
                "the body spawns, awaits or creates a coroutine, running code the walk cannot see into".to_string(),
            ),
            FreeCause::UnresolvedCall => (
                Blocker::CalleeTargetUnresolved,
                "a call site resolves to no callee: a trait slot, a function value or an import".to_string(),
            ),
        }
    }
}
