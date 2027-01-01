//! Monotone fixpoint engines — the language-agnostic loops `axle_sema`
//! repeats by hand for its flow / call-graph analyses. Several families
//! live here:
//!
//! - **Set-growth over node ids** — a set that only ever *grows*,
//!   where a node joins once a monotone predicate holds of it under the
//!   set built so far (`effects::termination` via [`grow_fixpoint`],
//!   `may_throw` via [`propagate_joined`], and any future whole-set /
//!   reachability taint of the same shape). The kernel owns the
//!   iterate-until-stable loop; the caller supplies the candidate ids and
//!   the predicate. [`nodes_on_cycle`] is the same family's graph query:
//!   which nodes lie on a directed cycle (the caller's recursion /
//!   feedback-loop test, e.g. "which functions are recursive").
//! - **Bounded fixpoint over an arbitrary lattice state** — a running
//!   state re-folded by a caller step until a round leaves it unchanged
//!   or a hard iteration cap elapses ([`iterate_to_fixpoint`], driving the
//!   ownership flow analysis's loop-body convergence). The kernel owns the
//!   converge-until-`state == prev` loop and the cap; the caller supplies
//!   the state, the transfer, and the branch `meet`.
//! - **Forward dataflow over an explicit control-flow graph** — a per-node
//!   lattice state solved to a fixpoint over a predecessor adjacency
//!   ([`forward_dataflow_widened`]). The kernel owns the propagation and
//!   convergence; the caller supplies the CFG shape (predecessor lists),
//!   the entry state, the branch `meet`, and the per-node transfer. This is
//!   the reusable foundation a flow-sensitive sema analysis rides instead
//!   of hand-rolling its own forward walk + branch join + loop fixpoint.
//! - **Greatest-fixpoint refinement over a candidate set** ([`gfp`]) — the
//!   *guess-and-verify* driver for facts that are mutually inductive with no
//!   unconditional base case, which the least-fixpoint families above cannot
//!   bootstrap. Start with every candidate active and shrink to the largest
//!   self-consistent subset.
//! - **Conjunctive greatest fixpoint** ([`conjunctive`]) — the same largest
//!   self-consistent set when each candidate's verdict is "everything it needs
//!   holds": the edges are known, so one propagation from the refuted nodes
//!   answers it.
//! - **Co-inductive loop invariants** ([`loop_invariant`]) — the same
//!   guess-and-verify shape applied *around a loop*: assume a candidate at the
//!   header, run the body, keep it only if the back edge re-establishes it.
//! - **Must-assigned sets** ([`must_assigned`]) — which keys every path to a point
//!   has assigned, and the meet at a join: the lattice a definite-assignment check
//!   over locals and one over constructor fields share.
//! - **Handler entry** ([`handler_entry`]) — which state a `catch` starts from,
//!   stated once per lattice as the policy its question calls for, and built
//!   from what the walk of the protected block observed.
//! - **Last inputs** ([`last_inputs`]) — which nodes of a repeated sweep are worth
//!   visiting again: those whose inputs moved since their last visit.
//! - **Loop cycle** ([`loop_cycle`]) — the turn cap of a loop header's fixpoint,
//!   argued from the caller's lattice height, and a verdict that is a settled
//!   state or a refusal carrying the entry state back, never a truncated ascent
//!   kept as an answer.
//! - **Loop jumps** ([`loop_jumps`]) — the stack of enclosing loops and the state at
//!   each `break` / `continue` of the innermost one, shared by the three flow walks
//!   that join those states at a loop's exit and latch.
//! - **Pending obligations** ([`pending`]) — which things a point has opened
//!   and not settled, and whether every normal exit finds them settled: the
//!   proof behind a release placed after a join.
//! - **Worklist fixpoints with a proved bound** ([`worklist`]) — the same three
//!   problems solved by re-evaluating only what a change reached, over a graph
//!   whose predecessor ids are in range by construction
//!   ([`crate::graph::build::BuiltCfg`]). Its outcome
//!   ([`worklist::Solved`]) separates a fixpoint from a truncated ascent from a
//!   monotonicity violation, which a single `converged` flag cannot.
//!
//! Nothing here names an Axle type — node ids are the caller's own type, or a bare `usize`, the
//! lattice state is a caller generic, the predicates / transfers / CFG shape
//! are the caller's data and closures — so it stays L0 (R-09).

pub mod conjunctive;
pub mod forward;
pub mod gfp;
pub mod handler_entry;
pub mod last_inputs;
pub mod lattice;
pub mod loop_cycle;
pub mod loop_invariant;
pub mod loop_jumps;
pub mod must_assigned;
pub mod pending;
pub mod transitive;
pub mod worklist;

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;

pub use forward::{
    back_edge_targets, forward_dataflow_widened, in_state, in_state_from, meet_all, EdgeKind,
    WidenedSolve,
};
pub use gfp::{refine_greatest_fixpoint, refine_greatest_fixpoint_batch, shrink_fixpoint};
pub use loop_invariant::assume_verify_loop_invariants;
pub use worklist::{
    arriving_at, descend_worklist, propagate_bounded, propagate_joined, solve_forward,
    ExpansionCap, FixpointSpec, ForwardPlan, GraphSize, Solved, Unsettled,
};

/// Least fixpoint of a monotone set-membership relation over the caller's node
/// ids: start from the empty set and, each round, add every `candidate`
/// for which `admits(candidate, &current)` returns `true`, until a full
/// pass adds nothing. Returns the stable set.
///
/// # Contract
/// `admits` SHOULD be **monotone** in the set: once it returns `true` for a
/// node under some set `S`, it should keep returning `true` under every
/// superset of `S`.
///
/// Termination itself is *structural*, not contingent on monotonicity — the
/// working set is append-only and bounded by the distinct `candidates`, so it
/// grows by at least one element each non-final round and the loop runs at most
/// `candidates.len()` productive rounds regardless of the predicate.
///
/// What monotonicity buys is a *well-defined result*: a non-monotone predicate
/// still terminates, but converges to a set that depends on iteration order.
/// The caller owns that invariant.
///
/// A node already in the set is never re-tested, so `admits` is called at
/// most once per (node, growth-step) pair.
pub fn grow_fixpoint<N, F>(candidates: &[N], mut admits: F) -> HashSet<N>
where
    N: Copy + Eq + Hash,
    F: FnMut(N, &HashSet<N>) -> bool,
{
    let mut set = HashSet::new();
    loop {
        let mut changed = false;
        for &n in candidates {
            if !set.contains(&n) && admits(n, &set) {
                set.insert(n);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    set
}

/// Least fixpoint by worklist propagation: start from `seeds`, and for
/// each node dequeued add every successor `successors(n)` not already in
/// the set (enqueuing the newcomer). Returns the reachable set.
///
/// The efficient shape for a reachability taint over a *sparse* edge
/// relation the caller can index directly — e.g. a call graph's inverse
/// (caller) edges, where a taint at `g` flows to everything that reaches
/// `g`.
///
/// Each node is enqueued at most once, so `successors` is invoked at
/// most once per node and total work is `O(nodes + edges)`.
///
/// Prefer this over [`grow_fixpoint`] when the successor relation is available
/// as adjacency; prefer [`grow_fixpoint`] when membership is a whole-set
/// predicate with no cheap edge index.
///
/// # Contract
/// The caller owns the id universe: every id `successors` yields joins
/// the result verbatim — the kernel has no node table to check it
/// against, so an out-of-universe id is *not* filtered out. A caller
/// whose edge relation can name unknown ids must bound it itself (e.g.
/// a `map.get(&n)` that yields no successors for an unknown node).
pub fn propagate<N, F, I>(seeds: impl IntoIterator<Item = N>, successors: F) -> HashSet<N>
where
    N: Copy + Eq + Hash,
    F: FnMut(N) -> I,
    I: IntoIterator<Item = N>,
{
    propagate_traced(seeds, successors).into_keys().collect()
}

/// How a node entered a [`propagate_traced`] walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry<N> {
    /// It is one of the seeds.
    Seed,
    /// It is a successor of this node, the first one the walk expanded that
    /// yields it.
    From(N),
}

/// [`propagate`], where each node also says how the walk entered it: following
/// [`Entry::From`] leads back to a seed by a shortest road.
///
/// The walk is breadth-first, so `seeds` and `successors` given in a fixed order
/// give the same entries on every run.
pub fn propagate_traced<N, F, I>(
    seeds: impl IntoIterator<Item = N>,
    mut successors: F,
) -> HashMap<N, Entry<N>>
where
    N: Copy + Eq + Hash,
    F: FnMut(N) -> I,
    I: IntoIterator<Item = N>,
{
    let mut entries = HashMap::new();
    let mut work: VecDeque<N> = VecDeque::new();
    for seed in seeds {
        if entries.insert(seed, Entry::Seed).is_none() {
            work.push_back(seed);
        }
    }
    while let Some(node) = work.pop_front() {
        for next in successors(node) {
            entries.entry(next).or_insert_with(|| {
                work.push_back(next);
                Entry::From(node)
            });
        }
    }
    entries
}

/// The set of nodes that lie on a directed cycle of the graph given by its
/// successor adjacency: node `n` is included iff there is a path of length
/// ≥ 1 from `n` back to `n` — a direct self-loop `n → n`, or a longer cycle
/// through it.
///
/// `succ[n]` lists the successor node indices of `n`; `succ.len()` is the node
/// count and the nodes are `0..succ.len()`.
///
/// The reusable shape for rejecting an operation a cyclic definition
/// cannot support — e.g. a caller stamping "always inline this" must
/// exclude every function on a call cycle, since the backend rejects
/// inlining a recursive definition.
///
/// The kernel owns the graph search; the caller owns what a node and an edge
/// *mean* (it builds the adjacency and maps the returned indices back to its
/// own ids).
///
/// # Contract
/// Every index in `succ[n]` SHOULD be `< succ.len()` — the caller owns the id
/// universe (mirrors [`propagate`]) and builds the adjacency from an in-range
/// index map.
///
/// An id that is not a node is nonetheless followed nowhere rather than
/// dereferenced: it names nothing, so nothing can lead from it back to the
/// start, and it is on no cycle.
///
/// **Which way that runs.** No cycle can pass through an id that names no node,
/// so dropping its edge changes no answer. A mis-numbered node is the case that
/// does change one, and it is the caller's to rule out (the motivating use:
/// never claim "always inline" for a recursive definition).
///
/// Cost: one DFS per node, `O(V · (V + E))` overall — right for the modest
/// graphs a per-unit analysis builds; a caller with a very large, dense
/// graph should reach for a linear SCC decomposition instead.
pub fn nodes_on_cycle(succ: &[Vec<usize>]) -> HashSet<usize> {
    (0..succ.len())
        .filter(|&start| reaches_self(start, succ))
        .collect()
}

/// `true` iff a path of length ≥ 1 leads from `start` back to `start`.
/// Iterative DFS (no recursion, so a deep graph cannot overflow the stack)
/// over the successor edges, stopping as soon as `start` is re-reached.
fn reaches_self(start: usize, succ: &[Vec<usize>]) -> bool {
    let mut stack: Vec<usize> = succ.get(start).cloned().unwrap_or_default();
    let mut seen: HashSet<usize> = HashSet::new();
    while let Some(n) = stack.pop() {
        if n == start {
            return true;
        }
        if seen.insert(n) {
            // An id that is not a node has no out-edges to follow.
            stack.extend(succ.get(n).into_iter().flatten().copied());
        }
    }
    false
}

/// Outcome of [`iterate_to_fixpoint`]: the stable (or cap-widened) state,
/// the number of rounds run, and whether a fixpoint was reached before
/// the cap.
///
/// `converged == false` means the cap was exhausted first, and the state is
/// then the last computed widening.
///
/// The field is private so a caller cannot read it behind that flag:
/// [`trusted`](Fixpoint::trusted) hands the state back for a converged run
/// alone, and [`widened`](Fixpoint::widened) names the cap-widened state for
/// what it is. A value returned behind an ignorable flag is a value that gets
/// read anyway — the reading [`crate::dataflow::worklist::Solved`] refuses for
/// the same reason.
pub struct Fixpoint<S> {
    /// The converged state, or the last widening if the cap was hit first.
    state: S,
    /// Rounds of `step` actually run (`1..=max_iters`; `0` iff
    /// `max_iters == 0`).
    pub iterations: u32,
    /// `true` iff a round left the state unchanged before the cap.
    pub converged: bool,
}

impl<S> Fixpoint<S> {
    /// The state, and only when the run converged.
    ///
    /// `None` on a cap-exhausted run: the state exists, but it is a truncated
    /// ascent, and no analysis is entitled to read it as a fixpoint. Mirror of
    /// [`crate::dataflow::worklist::Solved::trusted`].
    #[must_use = "`None` is the refusal to read an untrusted state"]
    pub fn trusted(self) -> Option<S> {
        self.converged.then_some(self.state)
    }

    /// The state whatever the run reached, **including** the last widening of a
    /// cap-exhausted ascent.
    ///
    /// Named for what it is so a caller cannot take a widening for a fixpoint.
    /// A capped run is a sound over-approximation only when the step widens
    /// upward, so a **must**-analysis reaches for [`trusted`](Fixpoint::trusted)
    /// and treats non-convergence as a refusal.
    pub fn widened(self) -> S {
        self.state
    }
}

/// A bounded monotone fixpoint over an arbitrary lattice `S`: apply `step`
/// to the running state until a round leaves it unchanged (`next == prev`)
/// or `max_iters` rounds elapse, whichever comes first. Returns the final
/// state alongside whether it converged and how many rounds it took — read
/// through [`Fixpoint::trusted`] for a proof, [`Fixpoint::widened`] for a
/// monotone walk that keeps a cap-exhausted widening.
///
/// This is the lattice-state counterpart to [`grow_fixpoint`]: rather than
/// a growing id set, the caller carries a whole abstract state (a binding
/// lattice, an assignment set, …) and folds it each round with its own
/// transfer + branch `meet`. The kernel owns only the convergence loop.
///
/// # Contract
/// `step` SHOULD be monotone — each round only widens the lattice — so the
/// converged state is well-defined and order-independent. Termination
/// itself is *structural*, not contingent on monotonicity: the loop runs
/// at most `max_iters` rounds regardless of the step, so a non-monotone
/// step still returns (it merely converges to a state that depends on how
/// many rounds it took).
///
/// Hitting the cap without convergence leaves the caller the last computed
/// state and `converged == false`. That state is a truncated ascent: it
/// over-approximates only for a step that widens upward, so a **must**-analysis
/// treats non-convergence as a refusal ([`Fixpoint::trusted`]) and only an
/// analysis that tolerates a partial answer reads [`Fixpoint::widened`].
///
/// The kernel names no lattice detail: `S: PartialEq` is the only bound, and
/// `step` carries all policy (the transfer, the branch `meet`, any per-round
/// bookkeeping such as forgetting scope-locals or emitting diagnostics as a
/// side effect).
pub fn iterate_to_fixpoint<S, F>(init: S, max_iters: u32, mut step: F) -> Fixpoint<S>
where
    S: PartialEq,
    F: FnMut(&S) -> S,
{
    let mut state = init;
    let mut iterations = 0;
    let mut converged = false;
    for _ in 0..max_iters {
        iterations += 1;
        let next = step(&state);
        let stable = next == state;
        state = next;
        if stable {
            converged = true;
            break;
        }
    }
    Fixpoint {
        state,
        iterations,
        converged,
    }
}

#[cfg(test)]
mod tests;
