//! What a call-graph build is asked and what it returns.
//!
//! Entry: nothing — these are the vocabulary of [`crate::call::from_hir::build`].
//! Exit: the policy a caller states ([`TraitPolicy`], [`EdgeSemantics`]), the
//! relation they draw ([`shares_caller_frame`]), and the product ([`CallSites`]).
//!
//! Apart from the walk because a consumer that only names a policy or reads a
//! site should not have to open the code that visits bodies.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::program::HirProgram;

use axle_sema_kernel::graph::cfg::CfgGraph;

use crate::call::edge::CallEdge;
use crate::call::resolve::{CtorIndex, DtorIndex};
use crate::call::trait_rows::TraitRows;

/// How a vtable slot is treated.
#[derive(Debug, Clone, Copy)]
pub enum TraitPolicy<'a> {
    /// The caller holds no dispatch rows: a slot is reported unresolved.
    Opaque,
    /// The caller holds the rows, keyed by trait: a slot becomes a precise
    /// edge to every body it can reach.
    Expand(&'a TraitRows),
}

/// Which calls the caller wants to see as an edge.
///
/// The graph answers "who reaches whom", and the relation that matters depends
/// on what the fact is about: a whole-program fact (may this throw? may this
/// free?) follows every site, while "does the **caller's own frame** reach a
/// suspension" is about where a body runs, and two shapes do not run on the
/// caller's frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeSemantics {
    /// Every site is an edge to its callee, wherever the call is written.
    EverySite,
    /// Only the sites whose callee runs on the caller's own frame.
    ///
    /// Not a `spawn`'s target, which gets a frame of its own, nor an
    /// `async fn`, whose call mints a machine that runs elsewhere. A `spawn`'s
    /// **arguments** are evaluated here before the hand-off, so they are walked.
    ///
    /// The destructors and native releases a compiler-inserted teardown runs
    /// are edges here too: they execute on the frame holding the cleanup.
    CallerFrameOnly,
    /// Only the sites whose callee can run on the caller's **native stack**.
    ///
    /// An `async fn` is one: its first segment runs at the call, and the round
    /// that resumes its caller resumes it too. A `spawn`'s target is not, and
    /// its arguments and the teardowns are, as for [`Self::CallerFrameOnly`].
    CallerStack,
}

impl EdgeSemantics {
    /// Whether the relation is about where a callee runs, rather than about
    /// every body a program can reach.
    pub(super) fn follows_the_caller(self) -> bool {
        match self {
            EdgeSemantics::EverySite => false,
            EdgeSemantics::CallerFrameOnly | EdgeSemantics::CallerStack => true,
        }
    }
}

/// Whether a resolved callee's body runs on the frame that reaches it.
///
/// The relation [`EdgeSemantics`] draws, exposed so a **per-site reader** and
/// [`build`]'s `EdgeScan` answer it alike: under `CallerFrameOnly` an
/// `async fn` body runs on its machine's frame, not the caller's. A reader
/// that skipped this would refuse the very shape E0767's hint prescribes
/// (`declare it async fn and await it`).
pub fn shares_caller_frame(
    program: &HirProgram,
    semantics: EdgeSemantics,
    fid: FunctionId,
) -> bool {
    match semantics {
        EdgeSemantics::EverySite | EdgeSemantics::CallerStack => true,
        EdgeSemantics::CallerFrameOnly => !program.try_function(fid).is_some_and(|f| f.is_async),
    }
}

/// What one build produces: the graph, what it could not resolve, the
/// per-site taint relation, and the constructor index it resolved through.
///
/// Plain fields, deliberately without accessors — a method here
/// would either forward to `CfgGraph` (an indirection that hides whose
/// guarantee it is) or hide the unresolved half from a reader skimming the
/// type.
#[derive(Debug)]
pub struct CallSites {
    /// One node per function, payload `FunctionId`. `preds()` answers "who
    /// calls this", `succ()` answers "what does this call".
    pub graph: CfgGraph<FunctionId>,
    /// Per caller node, the sites whose callee could not be named — with the
    /// [`CallEdge`] saying why, so each consumer applies its own direction.
    pub unresolved: Vec<Vec<CallEdge>>,
    /// Per caller node, the callees it reaches at a site that does **not**
    /// catch what they declare.
    ///
    /// The graph's edges answer "does this body reach `g`"; this answers "can
    /// what `g` raises get out of this body where it calls it", which is the
    /// relation a taint travels along and the reason a `try` that handles a
    /// callee's whole `!` set leaves its caller clean.
    pub tainting: Vec<HashSet<FunctionId>>,
    /// Per caller node, the callees **a** site of which catches what they
    /// declare.
    ///
    /// The complement of `tainting`, and read with it: a consumer must still
    /// ask one more question before treating such a site as harmless, because a
    /// declaration names what the callee raises *through the checked channel*,
    /// and a verb that raises outside it (a refused `spawn`, a `Thread.join`
    /// re-stash, a site the resolver could not name) is not something a `catch`
    /// can have covered. A callee reached at both a covered and an uncovered
    /// site lands in both sets, which reads correctly: the uncovered one taints.
    pub covered: Vec<HashSet<FunctionId>>,
    /// Per caller node, the class of each `throw` its body can actually **let
    /// out** — the ones no enclosing `catch` answers, `None` for a statement
    /// naming no class.
    ///
    /// The `throw` half of what `tainting` carries for sites, and the same
    /// question: a body that raises inside its own `try` has already answered
    /// for that class, and reading the statement alone would charge the body —
    /// and, through it, every caller — for an exception that never leaves.
    pub escaping_throws: Vec<Vec<Option<TypeId>>>,
    /// The class → constructor index the edges were resolved through, handed
    /// on so a per-site reader resolves `new T(...)` by the same one.
    pub ctors: CtorIndex,
    /// The class → destructor index the cleanup edges were resolved through,
    /// handed on for the same reason as `ctors`.
    pub dtors: DtorIndex,
}
