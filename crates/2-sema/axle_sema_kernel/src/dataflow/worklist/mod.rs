//! Fixpoint by worklist, with a **proved** termination bound and an outcome
//! that says what may be believed.
//!
//! # Role
//!
//! A round-based solver recomputes every node each round, whether or not
//! anything reaching it moved. A worklist recomputes only the nodes a change
//! actually reached, which is the same fixpoint at a fraction of the transfers.
//! That is the cheap half of what this module is for. The load-bearing half is
//! the outcome type.
//!
//! # Three outcomes, because they mean three different things
//!
//! A round-capped solver reports one bit: did it converge. That bit conflates
//! two failures a caller must treat oppositely, and hides a third entirely:
//!
//! - [`Solved::Converged`] — every node was recomputed without changing. The
//!   state is a fixpoint and may be read.
//! - [`Solved::Capped`] — the budget ran out first. The state is a **truncated
//!   ascent**, not an over-approximation of anything: the nodes still on the
//!   worklist hold values their predecessors have already outgrown. A
//!   must-analysis that reads it proves facts the program does not support.
//! - [`Solved::NonMonotone`] — a transfer moved a node's state *down* the
//!   lattice. Termination here rests on every rewrite ascending, so a descent is
//!   not "slow convergence"; it is a caller invariant broken, and it is a
//!   separate variant because the fix is a different one.
//!
//! [`Solved::trusted`] hands the state back only for the first, so a caller
//! cannot consume a truncated one by forgetting to test a flag.
//!
//! # The budget is a fact, not a setting
//!
//! A monotone state over a lattice of height `h` can ascend at most `h` times
//! per node, so `nodes · (h + 1) + 1` re-evaluations is a bound, not a guess
//! ([`FixpointSpec::budget`]). A caller may lower it with
//! [`FixpointSpec::latency_cap`] to bound latency, and lowering it turns a slow
//! solve into [`Solved::Capped`] — never into a wrong answer.
//!
//! # The ascent check runs in every build profile
//!
//! `prev ⊑ next` is verified at each rewrite in debug **and** release: it is
//! what makes the budget a bound, so a build where it is absent is a build where
//! the bound is unproven. Only the stronger pairwise probe — that a larger
//! in-state yields a larger transfer output, over the pairs actually observed —
//! is `debug_assertions`-only, because it costs a retained state per node.
//! [`Solved::NonMonotone`] is therefore observable in release, through the
//! ascent check, and never masquerades as [`Solved::Capped`].
//!
//! Language-agnostic (L0, R-09): the state is a caller [`Lattice`], the graph is
//! a [`BuiltCfg`] of bare indices, the transfers are closures.

pub mod sets;

pub use sets::{grow_worklist, propagate_bounded};

use std::collections::VecDeque;

use crate::dataflow::lattice::Lattice;
use crate::error::KernelError;
use crate::graph::build::BuiltCfg;

/// What a solve is allowed to spend, and when widening starts.
pub struct FixpointSpec {
    /// The height of the per-node lattice — the number of times one node's
    /// state can strictly ascend. It is the caller's domain knowledge, and it is
    /// what turns the budget below into a proof rather than a hope.
    pub lattice_height: u32,
    /// A latency ceiling, independent of correctness. `None` uses the
    /// theoretical bound. Exceeding it yields [`Solved::Capped`] — a refusal,
    /// never a result.
    pub latency_cap: Option<u32>,
    /// Re-evaluations of a node before widening starts loosening its state.
    /// [`crate::error::defaults::WIDEN_DELAY`] is the recommended value.
    pub widen_delay: u32,
}

impl FixpointSpec {
    /// Node re-evaluations this solve may perform: `nodes · (height + 1) + 1`,
    /// lowered to [`latency_cap`](Self::latency_cap) when one is set.
    ///
    /// Saturating throughout — a graph large enough to overflow the count is a
    /// graph whose solve would be capped long before, and the cap is the
    /// conservative direction (it refuses, it does not truncate silently).
    pub fn budget(&self, node_count: usize) -> u32 {
        let per_node = u64::from(self.lattice_height).saturating_add(1);
        let total = (node_count as u64)
            .saturating_mul(per_node)
            .saturating_add(1);
        let theoretical = u32::try_from(total).unwrap_or(u32::MAX);
        match self.latency_cap {
            Some(cap) => theoretical.min(cap),
            None => theoretical,
        }
    }
}

/// The outcome of a solve, and what may be believed of it.
#[derive(Debug, PartialEq, Eq)]
pub enum Solved<S> {
    /// A fixpoint: every node was recomputed and none changed.
    Converged {
        /// The fixpoint state.
        state: S,
        /// Node re-evaluations performed.
        rounds: u32,
    },
    /// The budget ran out. The state is a truncated ascent; a must-analysis
    /// discards it.
    Capped {
        /// The state as of the last re-evaluation performed.
        state: S,
        /// Node re-evaluations performed.
        rounds: u32,
        /// Node re-evaluations allowed.
        budget: u32,
    },
    /// A node's state descended the lattice.
    NonMonotone {
        /// The node whose state descended.
        node: usize,
        /// The re-evaluation count at which it was observed.
        round: u32,
    },
}

impl<S> Solved<S> {
    /// The state, and only when it may be believed.
    ///
    /// A capped or non-monotone solve yields `None`: the value exists, but no
    /// analysis is entitled to read it, and returning it behind an ignorable
    /// flag is how it gets read anyway.
    pub fn trusted(self) -> Option<S> {
        match self {
            Solved::Converged { state, .. } => Some(state),
            Solved::Capped { .. } | Solved::NonMonotone { .. } => None,
        }
    }

    /// The state, or the refusal that explains why there is none — the shape a
    /// caller propagating with `?` wants.
    pub fn require(self) -> Result<S, KernelError> {
        match self {
            Solved::Converged { state, .. } => Ok(state),
            Solved::Capped { rounds, budget, .. } => {
                Err(KernelError::NotConverged { rounds, budget })
            }
            Solved::NonMonotone { node, round } => Err(KernelError::NonMonotone { node, round }),
        }
    }

    /// Node re-evaluations performed.
    pub fn rounds(&self) -> u32 {
        match self {
            Solved::Converged { rounds, .. } | Solved::Capped { rounds, .. } => *rounds,
            Solved::NonMonotone { round, .. } => *round,
        }
    }
}

/// Everything a forward solve needs beyond the graph, as one named group.
///
/// `entry` and `init` are both an `S`, and `widen_delay` and the budget are both
/// counts; passing them positionally invites the inversion that a param-object
/// removes (CONV-014).
pub struct ForwardPlan<S, M, W, T> {
    /// The in-state of a node with no predecessors — the function's entry
    /// facts.
    pub entry: S,
    /// The seed every node's out-state starts at. It SHOULD be ⊥, so the
    /// solve only ever ascends.
    pub init: S,
    /// `meet(node, &[(pred, out_state)])` — the merge at `node`, told which
    /// edge each state arrived on, so a co-inductive proof can read the entry
    /// path and the back edge apart.
    pub meet: M,
    /// `widen(node, prev, candidate)` — applied at a widening point once the
    /// delay has elapsed. It MUST over-approximate the join.
    pub widen: W,
    /// `transfer(node, in_state)` — the node's out-state.
    pub transfer: T,
    /// The budget and the widening delay.
    pub spec: FixpointSpec,
}

/// Solve a forward dataflow problem over `cfg` by worklist.
///
/// Only the nodes a change actually reached are re-evaluated: a node is
/// enqueued when one of its predecessors' out-states moves, and the solve ends
/// when the queue empties (a fixpoint) or the budget is spent.
///
/// # Termination
/// Each re-evaluation either leaves the node's state alone — enqueuing nothing —
/// or ascends it strictly, and a lattice of height `h` admits `h` ascents per
/// node. So the queue drains within [`FixpointSpec::budget`] re-evaluations, and
/// exhausting that budget is reported rather than being run past.
///
/// # An out-of-range predecessor
/// It cannot occur: [`BuiltCfg`] mints every id in its predecessor lists. A node
/// whose predecessor list is empty is the entry and takes `plan.entry`.
pub fn solve_forward<N, S, M, W, T>(
    cfg: &BuiltCfg<N>,
    plan: &ForwardPlan<S, M, W, T>,
) -> Solved<Vec<S>>
where
    S: Lattice,
    M: Fn(usize, &[(usize, S)]) -> S,
    W: Fn(usize, &S, &S) -> S,
    T: Fn(usize, &S) -> S,
{
    let n = cfg.node_count();
    let budget = plan.spec.budget(n);
    let preds = cfg.preds();
    let succ = cfg.succ();
    let widen_at = cfg.widen_at();
    let seeded = cfg.entry_seeded();

    let mut state = vec![plan.init.clone(); n];
    let mut visits = vec![0u32; n];
    let mut queued = vec![true; n];
    let mut work: VecDeque<usize> = (0..n).collect();
    // The pairwise monotonicity probe retains one (in, out) pair per node, so it
    // is built only where it is read.
    let mut probe: Vec<Option<(S, S)>> = if cfg!(debug_assertions) {
        vec![None; n]
    } else {
        Vec::new()
    };
    let mut rounds: u32 = 0;

    while let Some(node) = work.pop_front() {
        if let Some(slot) = queued.get_mut(node) {
            *slot = false;
        }
        if rounds >= budget {
            return Solved::Capped {
                state,
                rounds,
                budget,
            };
        }
        rounds += 1;

        let in_state = arriving(
            preds,
            &state,
            plan,
            node,
            seeded.get(node).copied().unwrap_or(false),
        );
        let cand = (plan.transfer)(node, &in_state);

        if cfg!(debug_assertions) {
            let descended = match probe.get(node) {
                Some(Some((prev_in, prev_out))) => prev_in.le(&in_state) && !prev_out.le(&cand),
                _ => false,
            };
            if descended {
                return Solved::NonMonotone {
                    node,
                    round: rounds,
                };
            }
            if let Some(slot) = probe.get_mut(node) {
                *slot = Some((in_state, cand.clone()));
            }
        }

        let visited = visits.get(node).copied().unwrap_or(0).saturating_add(1);
        if let Some(slot) = visits.get_mut(node) {
            *slot = visited;
        }
        let widening =
            visited > plan.spec.widen_delay && widen_at.get(node).copied().unwrap_or(false);
        let prev = match state.get(node) {
            Some(prev) => prev.clone(),
            None => continue,
        };
        let next = if widening {
            (plan.widen)(node, &prev, &cand)
        } else {
            cand
        };

        // The ascent that makes the budget a bound. Checked in every profile:
        // a build where it is skipped is a build where termination is unproven.
        if !prev.le(&next) {
            return Solved::NonMonotone {
                node,
                round: rounds,
            };
        }
        if next != prev {
            if let Some(slot) = state.get_mut(node) {
                *slot = next;
            }
            for &s in succ.get(node).into_iter().flatten() {
                match queued.get_mut(s) {
                    Some(slot) if !*slot => {
                        *slot = true;
                        work.push_back(s);
                    }
                    _ => {}
                }
            }
        }
    }

    Solved::Converged { state, rounds }
}

/// The state a solved graph delivers **into** `node` — the merge
/// [`solve_forward`] itself performed, exposed so a consumer that reads its
/// answer off the in-state asks through the same implementation.
///
/// A forward solve returns out-states, but most must-analyses read the state
/// *entering* a node: "was this slot uniquely owned when control reached the
/// store". Recomputing that merge at the call site is where the two drift, and
/// the case they drift on is not exotic — a caller that reads "no predecessors"
/// as "this is the entry" gets a body whose first construct is a loop wrong the
/// moment the latch gives that header a predecessor. [`BuiltCfg::seeds`] is the
/// graph's own answer to which nodes control enters at, and this function is
/// where it is applied.
pub fn arriving_at<N, S, M, W, T>(
    cfg: &BuiltCfg<N>,
    plan: &ForwardPlan<S, M, W, T>,
    out: &[S],
    node: usize,
) -> S
where
    S: Lattice,
    M: Fn(usize, &[(usize, S)]) -> S,
{
    arriving(cfg.preds(), out, plan, node, cfg.seeds().contains(&node))
}

/// The state arriving at `node`: the merge of its predecessors' out-states,
/// joined with the entry facts when control also arrives there from outside the
/// graph.
///
/// The entry contribution is a plain [`Lattice::join`] rather than another
/// element handed to `meet`, because it comes over no edge: `meet` is told which
/// predecessor each state arrived on precisely so it can read edges apart, and
/// there is no edge to name here. Joining it can only loosen the result, which
/// is the direction a merge is allowed to move.
fn arriving<S, M, W, T>(
    preds: &[Vec<usize>],
    state: &[S],
    plan: &ForwardPlan<S, M, W, T>,
    node: usize,
    seeded: bool,
) -> S
where
    S: Lattice,
    M: Fn(usize, &[(usize, S)]) -> S,
{
    let ps: &[usize] = preds.get(node).map(Vec::as_slice).unwrap_or(&[]);
    let pairs: Vec<(usize, S)> = ps
        .iter()
        .filter_map(|&p| state.get(p).map(|s| (p, s.clone())))
        .collect();
    match (seeded, pairs.is_empty()) {
        (true, true) => plan.entry.clone(),
        (true, false) => plan.entry.join(&(plan.meet)(node, &pairs)),
        // Nothing reaches here, which is ⊥ — not the entry facts, which would
        // assert the function's preconditions at an arbitrary node.
        (false, true) => plan.init.clone(),
        (false, false) => (plan.meet)(node, &pairs),
    }
}

#[cfg(test)]
mod tests;
