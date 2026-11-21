//! Pending obligations: which things a program point has opened and not yet
//! settled, and whether every way out of the graph finds them settled.
//!
//! # Role
//!
//! A forward **may** dataflow over a [`BuiltCfg`]. The state is the set of
//! obligations that *may* still be open on some path reaching the point
//! ([`OpenObligations`]): bottom is empty, the join is union, and a node
//! settles what it settles and opens what it opens. "Every exit finds `t`
//! settled" is then "no exit's state holds `t`" — a question about the union of
//! all paths, which is the one a release placed after a join has to ask.
//!
//! # A node's effect
//!
//! Inside one node the order is: settle, then open. So a statement that joins a
//! task and launches the next (`let b = await a;`-shaped) settles the old before
//! it opens anything, and a node that is both an exit and an opener — the last
//! statement of a body launching and never joining — leaves the new obligation
//! open at the exit, which is where it is owed.
//!
//! # Opening an obligation that is already open
//!
//! Re-reaching an opener while its obligation is still open means a second
//! instance of the thing exists before the first was settled (a launch in a loop
//! whose body can skip the join). One bit cannot count instances, so the engine
//! records the event instead — a second, sticky set — and a verdict over that
//! obligation is [`PendingVerdict::StillPendingAt`] whatever the exits say.
//!
//! # Exits that unwind
//!
//! An exit that leaves by raising ([`ExitKind::Unwinding`]) is not checked:
//! what an unwinding path owes is the caller's decision, and the engine would
//! otherwise answer for a path it was not asked about.
//!
//! # Total
//!
//! Every graph gets an answer or a refusal that is a value
//! ([`PendingRefusal`]): more obligations than the mask holds, or a solve that
//! did not reach a fixpoint. Nothing here reads a truncated state.
//!
//! Language-agnostic (L0, R-09): nodes are indices and the effect is a trait
//! the caller implements.

mod obligations;
#[cfg(test)]
mod tests;

pub use obligations::{ObligationId, OpenObligations, MAX_OBLIGATIONS};

use super::lattice::Lattice;
use super::worklist::{solve_forward, FixpointSpec, ForwardPlan, Solved};
use crate::error::defaults;
use crate::graph::build::BuiltCfg;

/// How a node that ends the graph leaves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitKind {
    /// Control reaches the caller: a `return`, or the end of the body.
    Normal,
    /// An exception leaves the frame. Not checked — see the module header.
    Unwinding,
}

/// What a node does to the obligations, read by [`solve_pending`].
pub trait ObligationEffect {
    /// The obligations this node opens.
    fn opened(&self) -> &[ObligationId];

    /// The obligations this node settles on every path through it.
    fn settled(&self) -> &[ObligationId];

    /// How the node leaves the graph, asked only of the nodes the graph
    /// records as its exits.
    fn exit_kind(&self) -> ExitKind;
}

/// Why no answer was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingRefusal {
    /// An effect names an obligation the mask cannot hold.
    TooManyObligations {
        /// The offending id.
        obligation: ObligationId,
    },
    /// The solve spent its budget before reaching a fixpoint.
    NotConverged,
    /// A transfer moved a state down the lattice — a broken invariant of the
    /// effects, reported apart from a budget so the fix is not a bigger budget.
    NonMonotone {
        /// The node whose state descended.
        node: usize,
    },
    /// The solve holds no state for a node the graph records as an exit.
    /// Reading the exit as settled would let a leak through, so it is refused.
    MissingExitState {
        /// The exit node with no state.
        node: usize,
    },
}

/// What the solve found at one node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Found {
    node: usize,
    obligations: OpenObligations,
}

/// The solved graph: what every checked exit still owes, and where an
/// obligation was opened a second time while open.
#[derive(Debug)]
pub struct PendingFlow {
    at_exits: Vec<Found>,
    reopened: Vec<Found>,
}

/// Whether a set of obligations is settled at every exit.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingVerdict {
    /// No normal exit finds any of them open, and none was opened twice.
    SettledAtEveryExit,
    /// One of them is open at this node, or was opened here while already open.
    StillPendingAt {
        /// The node, in the graph's numbering.
        node: usize,
    },
}

impl PendingFlow {
    /// Read the solved per-node `states` of `cfg`: what each checked exit still
    /// owes, and where an obligation was opened while already open.
    ///
    /// # Errors
    /// [`PendingRefusal::MissingExitState`] when a checked exit has no state — an
    /// exit dropped from the answer would read as settled.
    fn read<N: ObligationEffect>(
        cfg: &BuiltCfg<N>,
        states: &[Pending],
    ) -> Result<PendingFlow, PendingRefusal> {
        let mut at_exits = Vec::new();
        for &node in cfg
            .exits()
            .iter()
            .filter(|node| is_normal_exit(cfg, **node))
        {
            let state = states
                .get(node)
                .ok_or(PendingRefusal::MissingExitState { node })?;
            at_exits.push(Found {
                node,
                obligations: state.open,
            });
        }
        let reopened = states
            .iter()
            .enumerate()
            .filter(|(_, state)| !state.reopened.is_empty())
            .map(|(node, state)| Found {
                node,
                obligations: state.reopened,
            })
            .collect();
        Ok(PendingFlow { at_exits, reopened })
    }

    /// Whether every obligation in `obligations` is settled at every exit.
    ///
    /// An empty set is settled trivially: the caller supplies the obligations
    /// its own question is about.
    pub fn verdict(&self, obligations: &OpenObligations) -> PendingVerdict {
        let blocking = self
            .at_exits
            .iter()
            .chain(self.reopened.iter())
            .find(|found| found.obligations.intersects(obligations));
        match blocking {
            Some(found) => PendingVerdict::StillPendingAt { node: found.node },
            None => PendingVerdict::SettledAtEveryExit,
        }
    }
}

/// The per-node masks the transfer reads, built once so a mask that does not fit
/// is refused before the solve starts.
struct NodeMasks {
    opened: Vec<OpenObligations>,
    settled: Vec<OpenObligations>,
    distinct: usize,
}

impl NodeMasks {
    fn of<N: ObligationEffect>(cfg: &BuiltCfg<N>) -> Result<Self, PendingRefusal> {
        let mask = |ids: &[ObligationId]| {
            OpenObligations::fitting(ids)
                .map_err(|obligation| PendingRefusal::TooManyObligations { obligation })
        };
        let mut opened = Vec::with_capacity(cfg.node_count());
        let mut settled = Vec::with_capacity(cfg.node_count());
        for effect in cfg.nodes() {
            opened.push(mask(effect.opened())?);
            settled.push(mask(effect.settled())?);
        }
        let named = opened
            .iter()
            .chain(settled.iter())
            .fold(OpenObligations::bottom(), |all, set| all.union(set));
        let distinct = named.count();
        Ok(Self {
            opened,
            settled,
            distinct,
        })
    }
}

/// What the solve carries at each point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    /// Obligations that may still be open on some path here.
    open: OpenObligations,
    /// Obligations that were opened while already open, on some path here.
    reopened: OpenObligations,
}

impl Pending {
    /// The states of a solve that reached a fixpoint; a capped or descending
    /// solve is a refusal, never a partial answer.
    fn converged(solved: Solved<Vec<Pending>>) -> Result<Vec<Pending>, PendingRefusal> {
        match solved {
            Solved::Converged { state, .. } => Ok(state),
            Solved::Capped { .. } => Err(PendingRefusal::NotConverged),
            Solved::NonMonotone { node, .. } => Err(PendingRefusal::NonMonotone { node }),
        }
    }
}

impl Lattice for Pending {
    fn bottom() -> Self {
        Self {
            open: OpenObligations::bottom(),
            reopened: OpenObligations::bottom(),
        }
    }

    fn top() -> Self {
        Self {
            open: OpenObligations::top(),
            reopened: OpenObligations::top(),
        }
    }

    fn join(&self, other: &Self) -> Self {
        Self {
            open: self.open.union(&other.open),
            reopened: self.reopened.union(&other.reopened),
        }
    }

    fn le(&self, other: &Self) -> bool {
        self.open.le(&other.open) && self.reopened.le(&other.reopened)
    }
}

/// Settle, then open — the order the module header states.
fn pass_through(masks: &NodeMasks, node: usize, entering: &Pending) -> Pending {
    let (Some(opened), Some(settled)) = (masks.opened.get(node), masks.settled.get(node)) else {
        // The masks are index-aligned with the graph's nodes. Were one missing,
        // carrying the state through would drop what the node opens and let a
        // leak reach an exit settled; everything open is the answer that cannot.
        return Pending::top();
    };
    let after_settling = entering.open.without(settled);
    Pending {
        open: after_settling.union(opened),
        reopened: entering.reopened.union(&after_settling.common_with(opened)),
    }
}

/// Solve `cfg` and read what its exits still owe.
///
/// # Errors
/// [`PendingRefusal`]: an obligation too wide for the mask, a solve that did not
/// converge or whose transfer descended, or a checked exit with no state. None
/// yields a partial answer.
pub fn solve_pending<N: ObligationEffect>(
    cfg: &BuiltCfg<N>,
) -> Result<PendingFlow, PendingRefusal> {
    let masks = NodeMasks::of(cfg)?;
    let plan = ForwardPlan {
        entry: Pending::bottom(),
        init: Pending::bottom(),
        meet: |_node: usize, arriving: &[(usize, Pending)]| {
            arriving
                .iter()
                .fold(Pending::bottom(), |all, (_, state)| all.join(state))
        },
        // A finite-height lattice: the join is its own widening.
        widen: |_node: usize, previous: &Pending, candidate: &Pending| previous.join(candidate),
        transfer: |node: usize, entering: &Pending| pass_through(&masks, node, entering),
        spec: FixpointSpec {
            // Each obligation can enter `open` and `reopened` once.
            lattice_height: (masks.distinct as u32).saturating_mul(2),
            latency_cap: None,
            widen_delay: defaults::WIDEN_DELAY,
        },
    };
    let states = Pending::converged(solve_forward(cfg, &plan))?;
    PendingFlow::read(cfg, &states)
}

fn is_normal_exit<N: ObligationEffect>(cfg: &BuiltCfg<N>, node: usize) -> bool {
    cfg.nodes()
        .get(node)
        .is_some_and(|effect| effect.exit_kind() == ExitKind::Normal)
}
