//! The forward worklist solve: the plan a caller hands it, the driver that
//! runs it to a fixpoint under [`FixpointSpec`]'s budget, and the in-state a
//! node is reached with.

use std::collections::VecDeque;

use super::spec::{FixpointSpec, GraphSize, Solved};
use crate::dataflow::lattice::Lattice;
use crate::graph::build::BuiltCfg;

/// Everything a forward solve needs beyond the graph, as one named group.
///
/// `entry` and `init` are both an `S`, and `widen_delay` and the budget are both
/// counts; passing them positionally invites the inversion that a param-object
/// removes.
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
/// node, each queuing at most its out-edges. So the queue drains within
/// [`FixpointSpec::budget`] re-evaluations (`nodes + h · edges + 1`), and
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
    let budget = plan.spec.budget(GraphSize {
        nodes: n,
        edges: cfg.edge_count(),
    });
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
            EntryArrival::from_seeded(seeded.get(node).copied().unwrap_or(false)),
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
    arriving(
        cfg.preds(),
        out,
        plan,
        node,
        EntryArrival::from_seeded(cfg.seeds().contains(&node)),
    )
}

/// Whether control also enters a node from outside the graph.
#[derive(Clone, Copy)]
enum EntryArrival {
    /// The node is a seed: the entry facts reach it.
    FromOutside,
    /// Only predecessor edges reach it.
    GraphOnly,
}

impl EntryArrival {
    fn from_seeded(seeded: bool) -> Self {
        match seeded {
            true => Self::FromOutside,
            false => Self::GraphOnly,
        }
    }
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
    entry_arrival: EntryArrival,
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
    match (entry_arrival, pairs.is_empty()) {
        (EntryArrival::FromOutside, true) => plan.entry.clone(),
        (EntryArrival::FromOutside, false) => plan.entry.join(&(plan.meet)(node, &pairs)),
        // Nothing reaches here, which is ⊥ — not the entry facts, which would
        // assert the function's preconditions at an arbitrary node.
        (EntryArrival::GraphOnly, true) => plan.init.clone(),
        (EntryArrival::GraphOnly, false) => (plan.meet)(node, &pairs),
    }
}
