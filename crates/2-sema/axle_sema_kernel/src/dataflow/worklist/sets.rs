//! Set-growth fixpoints whose termination and cost do not depend on the
//! caller's discipline.
//!
//! # Role
//!
//! Three shapes recur: a taint that flows along edges, a taint that flows with a
//! **label** joined at each node, and a membership predicate over a whole set.
//! The unbounded spellings of all three make the caller responsible for
//! something the engine could own — [`propagate_bounded`] takes the universe so
//! an invented id cannot extend the frontier, [`propagate_joined`] adds the
//! label's lattice so the ascent has a height, and [`grow_worklist`] takes the
//! dependency edges so a candidate is re-tested when something it rests on
//! enters, instead of every candidate being re-tested every round.
//!
//! Language-agnostic (L0, R-09): the id and the label are the caller's own types,
//! the relations are closures. An engine that answers in a table indexed by the id
//! asks for one that converts to its number.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;

use crate::error::{defaults, KernelError};

/// Where `id` stands in a table with one entry per id.
fn position(id: impl Into<u32>) -> usize {
    let number: u32 = id.into();
    number as usize
}

/// Reachability from `seeds` over a **bounded** universe: the ids are
/// `0..universe`, and anything `successors` yields outside that range is
/// dropped rather than followed.
///
/// Returns a mask of length `universe`; `mask[i]` is `true` when `i` is
/// reachable from a seed.
///
/// # Termination
/// Each id is enqueued at most once, so `successors` is called at most
/// `universe` times and the whole run is `O(universe + edges)` — whatever
/// `successors` returns. An unbounded propagation, by contrast, runs forever
/// against a relation that keeps minting fresh ids, and no caller-side
/// discipline is visible from inside the engine.
///
/// # Which way dropping an id runs
/// An out-of-universe id names nothing the caller can act on, so dropping it can
/// only make the result **smaller**. For a taint whose purpose is to reject
/// (`may_throw`, "is on a call cycle"), a smaller set is the anti-conservative
/// direction: it protects against a runaway propagation, not against a caller
/// that mis-numbered its graph. Building the universe to cover every id the
/// relation can name stays the caller's job.
pub fn propagate_bounded<N, F, I>(
    universe: usize,
    seeds: impl IntoIterator<Item = N>,
    mut successors: F,
) -> Vec<bool>
where
    N: Copy + Into<u32>,
    F: FnMut(N) -> I,
    I: IntoIterator<Item = N>,
{
    /// Mark `id` and enqueue it, unless it is already marked or names nothing.
    fn admit<N: Copy + Into<u32>>(id: N, mask: &mut [bool], work: &mut VecDeque<N>) {
        match mask.get_mut(position(id)) {
            Some(slot) if !*slot => {
                *slot = true;
                work.push_back(id);
            }
            _ => {}
        }
    }

    let mut mask = vec![false; universe];
    let mut work: VecDeque<N> = VecDeque::new();
    for s in seeds {
        admit(s, &mut mask, &mut work);
    }
    while let Some(n) = work.pop_front() {
        for m in successors(n) {
            admit(m, &mut mask, &mut work);
        }
    }
    mask
}

/// The labelled sibling of [`propagate_bounded`]: reachability from seeds that
/// each carry a label, joined at every node the seeds reach.
///
/// [`propagate_bounded`] answers *whether* a node is reached; this answers
/// *with what* — the join of the labels of every seed that reaches it, or
/// `bottom` for a node no seed reaches.
///
/// The label is the caller's, so a fact that is not a bit (a keep kind, an
/// access mode, an origin) rides the same traversal instead of the caller
/// running one pass per value.
///
/// # Termination rests on the label's height
/// A node is re-expanded only when its label strictly moved, so a run costs
/// `O((universe + edges) · (h + 1))` for a lattice of height `h` — the caller's
/// domain knowledge, exactly as in [`crate::dataflow::worklist::FixpointSpec`].
///
/// A join that never settles is refused, not trusted: one node is re-expanded
/// at most `cap.per_node` times ([`ExpansionCap::RECOMMENDED`] unless the
/// caller knows its height), and past that the answer is an [`Unsettled`].
///
/// `join` must therefore be the **least upper bound** of its two arguments: a
/// `join` that returns something below the true bound re-expands a node it
/// should have settled, and one that returns something above it settles a node
/// on a claim nothing supports.
///
/// # Which way a `join` that picks a side runs
/// A `join` returning one argument rather than their bound **loses the other's
/// label**, so a node reads as reached by a weaker claim than the graph
/// supports. For a fact whose purpose is to reject, that is the
/// anti-conservative direction — the caller must join, never choose.
///
/// # Which way dropping an id runs
/// As in [`propagate_bounded`]: an out-of-universe id names nothing the caller
/// can act on, so dropping it can only make the result smaller. Building the
/// universe to cover every id `successors` can name stays the caller's job.
///
/// # Errors
/// [`Unsettled`] when one node is re-expanded more than `cap.per_node` times —
/// a join of unbounded height, or one that is not the least upper bound. It
/// carries the refusal and the over-approximation a caller whose labels say
/// what *may* happen can take instead.
pub fn propagate_joined<N, L, F, I, J>(
    universe: usize,
    bottom: L,
    seeds: impl IntoIterator<Item = (N, L)>,
    mut successors: F,
    mut join: J,
    cap: ExpansionCap,
) -> Result<Vec<L>, Unsettled<L>>
where
    L: Clone + PartialEq,
    N: Copy + Into<u32>,
    F: FnMut(N) -> I,
    I: IntoIterator<Item = N>,
    J: FnMut(&L, &L) -> L,
{
    let seeds: Vec<(N, L)> = seeds.into_iter().collect();
    let run = run_joined(
        universe,
        bottom.clone(),
        &seeds,
        &mut successors,
        &mut join,
        cap,
    );
    let Some(refusal) = run.refusal.clone() else {
        return Ok(run.labels);
    };
    let seed_ids = seeds.iter().map(|(id, _)| *id);
    let reached = propagate_bounded(universe, seed_ids, &mut successors);
    Err(Unsettled {
        refusal,
        over_approximation: run.coarse_answer(&reached, &bottom),
    })
}

/// A labelled propagation whose join did not settle under its cap.
#[must_use = "an unsettled propagation is a refusal: take its over-approximation or bail"]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsettled<L> {
    /// Why the run stopped: [`KernelError::NotConverged`], with the expansions
    /// the node had spent as `rounds` and the cap as `budget`.
    pub refusal: KernelError,
    over_approximation: Vec<L>,
}

impl<L> Unsettled<L> {
    /// Every node a seed reaches labelled with the join of every label the run
    /// produced, the rest at `bottom`. It is above any label the join could
    /// have settled on, so it is the answer for labels that say what *may*
    /// happen; a must-analysis has no answer to take from it.
    pub fn over_approximation(self) -> Vec<L> {
        self.over_approximation
    }
}

/// How often one node of a labelled propagation may be re-expanded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpansionCap {
    /// Expansions of a single node before the run refuses.
    pub per_node: u32,
}

impl ExpansionCap {
    /// The cap [`defaults::JOINED_EXPANSIONS_PER_NODE`] recommends.
    pub const RECOMMENDED: ExpansionCap = ExpansionCap {
        per_node: defaults::JOINED_EXPANSIONS_PER_NODE,
    };
}

/// What a labelled propagation left behind, refused or not.
struct JoinedRun<L> {
    /// The labels as of the end of the run — a truncated ascent when `refusal`
    /// is set.
    labels: Vec<L>,
    /// The join of every label the run produced, the coarse bound a refused
    /// run falls back to.
    ceiling: L,
    /// Why the run stopped early, when it did.
    refusal: Option<KernelError>,
}

impl<L: Clone> JoinedRun<L> {
    /// The answer of a refused run: every node in `reached` claims the
    /// [`ceiling`](Self::ceiling), the rest stay at `bottom`. Over-approximates
    /// any label the join could have produced, at the price of precision.
    fn coarse_answer(&self, reached: &[bool], bottom: &L) -> Vec<L> {
        reached
            .iter()
            .map(|&is_reached| match is_reached {
                true => self.ceiling.clone(),
                false => bottom.clone(),
            })
            .collect()
    }
}

/// Join `incoming` into `id`'s label and enqueue it when that moved the label.
/// `bottom` is `join`'s identity, so a seed carrying `bottom` enqueues nothing —
/// a label below every other one carries no claim to expand.
fn admit_label<N, L, J>(
    id: N,
    incoming: L,
    run: &mut JoinedRun<L>,
    work: &mut VecDeque<N>,
    join: &mut J,
) where
    L: Clone + PartialEq,
    N: Copy + Into<u32>,
    J: FnMut(&L, &L) -> L,
{
    let Some(slot) = run.labels.get_mut(position(id)) else {
        return;
    };
    let joined = join(slot, &incoming);
    if joined != *slot {
        run.ceiling = join(&run.ceiling, &joined);
        *slot = joined;
        work.push_back(id);
    }
}

/// The labelled propagation itself, shared by the entry that answers coarsely
/// and the one that refuses.
fn run_joined<N, L, F, I, J>(
    universe: usize,
    bottom: L,
    seeds: &[(N, L)],
    successors: &mut F,
    join: &mut J,
    cap: ExpansionCap,
) -> JoinedRun<L>
where
    L: Clone + PartialEq,
    N: Copy + Into<u32>,
    F: FnMut(N) -> I,
    I: IntoIterator<Item = N>,
    J: FnMut(&L, &L) -> L,
{
    let mut run = JoinedRun {
        labels: vec![bottom.clone(); universe],
        ceiling: bottom,
        refusal: None,
    };
    let mut expansions = vec![0u32; universe];
    let mut work: VecDeque<N> = VecDeque::new();
    for (id, label) in seeds {
        admit_label(*id, label.clone(), &mut run, &mut work, join);
    }
    while let Some(n) = work.pop_front() {
        let Some(current) = run.labels.get(position(n)).cloned() else {
            continue;
        };
        let Some(spent) = expansions.get_mut(position(n)) else {
            continue;
        };
        if *spent >= cap.per_node {
            run.refusal = Some(KernelError::NotConverged {
                rounds: *spent,
                budget: cap.per_node,
            });
            break;
        }
        *spent += 1;
        for m in successors(n) {
            admit_label(m, current.clone(), &mut run, &mut work, join);
        }
    }
    run
}

/// The least set of `candidates` closed under `admits`, driven by the
/// dependency edges the caller declares instead of by rescanning.
///
/// `depends_on(c)` names the candidates whose membership `admits(c, ..)` can
/// look at. When one of them enters the set, `c` is re-tested; otherwise it is
/// not.
///
/// Each candidate enters at most once and each dependency edge triggers at most
/// one re-test, so `admits` is called `O(candidates + edges)` times against the
/// `O(candidates²)` of a rescanning loop — and `admits` is typically the
/// expensive part, since it is where the caller inspects its own structure.
///
/// # Which way an under-declared dependency runs
/// A candidate whose `depends_on` omits an edge is never re-tested when that
/// edge's target enters, so it can be left **out** of the set that a rescanning
/// loop would have included. For a taint that exists to reject, that is the
/// anti-conservative direction. `depends_on` must therefore over-declare:
/// naming a candidate that is not really depended on costs one wasted re-test,
/// naming one too few costs a fact.
pub fn grow_worklist<N, D, A, I>(candidates: &[N], depends_on: D, mut admits: A) -> HashSet<N>
where
    N: Copy + Eq + Hash,
    D: Fn(N) -> I,
    I: IntoIterator<Item = N>,
    A: FnMut(N, &HashSet<N>) -> bool,
{
    // Reverse the declared dependencies once: "who must be re-tested when `d`
    // enters" is the direction the worklist reads, and deriving it per insertion
    // would restore the quadratic scan this exists to remove.
    let mut dependents: HashMap<N, Vec<N>> = HashMap::new();
    for &c in candidates {
        for d in depends_on(c) {
            dependents.entry(d).or_default().push(c);
        }
    }

    let mut set: HashSet<N> = HashSet::new();
    let mut work: VecDeque<N> = candidates.iter().copied().collect();
    while let Some(c) = work.pop_front() {
        if set.contains(&c) || !admits(c, &set) {
            continue;
        }
        set.insert(c);
        for &dep in dependents.get(&c).into_iter().flatten() {
            if !set.contains(&dep) {
                work.push_back(dep);
            }
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Every directed graph on `N` nodes, as a successor adjacency. The engines
    /// here are graph algorithms, and a graph algorithm that is right on the
    /// shapes someone thought to draw is not yet known to be right.
    fn all_digraphs<const N: usize>() -> impl Iterator<Item = Vec<Vec<u32>>> {
        let edges: Vec<(usize, u32)> = (0..N)
            .flat_map(|i| (0..N).map(move |j| (i, j as u32)))
            .collect();
        let count = 1u32 << edges.len();
        (0..count).map(move |mask| {
            let mut succ = vec![Vec::new(); N];
            for (k, &(i, j)) in edges.iter().enumerate() {
                if mask & (1 << k) != 0 {
                    succ[i].push(j);
                }
            }
            succ
        })
    }

    /// Reachability by repeated rescanning — the obvious, quadratic answer the
    /// worklist exists to compute faster. It has no worklist to get wrong, so a
    /// disagreement is the worklist's.
    fn reachable_oracle(succ: &[Vec<u32>], seeds: &[u32]) -> Vec<bool> {
        let mut mask = vec![false; succ.len()];
        for &s in seeds {
            if let Some(slot) = mask.get_mut(s as usize) {
                *slot = true;
            }
        }
        loop {
            let mut grew = false;
            for (i, outs) in succ.iter().enumerate() {
                if !mask[i] {
                    continue;
                }
                for &m in outs {
                    match mask.get_mut(m as usize) {
                        Some(slot) if !*slot => {
                            *slot = true;
                            grew = true;
                        }
                        _ => {}
                    }
                }
            }
            if !grew {
                return mask;
            }
        }
    }

    #[test]
    fn test_propagate_bounded_over_every_three_node_digraph_matches_the_rescanning_oracle() {
        for succ in all_digraphs::<3>() {
            for seed_mask in 0u32..8 {
                let seeds: Vec<u32> = (0..3u32).filter(|i| seed_mask & (1 << i) != 0).collect();
                let got = propagate_bounded(3, seeds.iter().copied(), |n| {
                    succ.get(n as usize).cloned().unwrap_or_default()
                });
                assert_eq!(
                    got,
                    reachable_oracle(&succ, &seeds),
                    "propagate_bounded disagrees on succ={succ:?} seeds={seeds:?}"
                );
            }
        }
    }

    /// [`propagate_joined`] under the recommended cap, for a join of finite
    /// height, which always settles.
    fn joined<L, F, I, J>(
        universe: usize,
        bottom: L,
        seeds: impl IntoIterator<Item = (u32, L)>,
        successors: F,
        join: J,
    ) -> Vec<L>
    where
        L: Clone + PartialEq + std::fmt::Debug,
        F: FnMut(u32) -> I,
        I: IntoIterator<Item = u32>,
        J: FnMut(&L, &L) -> L,
    {
        propagate_joined(
            universe,
            bottom,
            seeds,
            successors,
            join,
            ExpansionCap::RECOMMENDED,
        )
        .expect("a join of finite height settles")
    }

    /// The rescanning oracle for [`propagate_joined`]: recompute every node's
    /// label from its predecessors until a whole round moves nothing. Ignores
    /// the worklist entirely, which is exactly what makes it an oracle for one.
    ///
    /// `join` here is `max` over `u8`, a lattice whose height is 255 — enough
    /// that no test can exhaust it by accident, and small enough that the
    /// oracle and the engine are trivially comparable.
    fn joined_oracle(universe: usize, seeds: &[(u32, u8)], succ: &[Vec<u32>]) -> Vec<u8> {
        let join = |a: &u8, b: &u8| (*a).max(*b);
        let mut labels = vec![0u8; universe];
        for (id, l) in seeds {
            if let Some(slot) = labels.get_mut(*id as usize) {
                *slot = join(slot, l);
            }
        }
        loop {
            let mut grew = false;
            for i in 0..universe {
                let cur = labels[i];
                for &m in succ.get(i).map_or(&[][..], |d| d.as_slice()) {
                    if let Some(slot) = labels.get_mut(m as usize) {
                        let j = join(slot, &cur);
                        if j != *slot {
                            *slot = j;
                            grew = true;
                        }
                    }
                }
            }
            if !grew {
                return labels;
            }
        }
    }

    #[test]
    fn test_propagate_joined_over_every_three_node_digraph_matches_the_rescanning_oracle() {
        // A labelled engine's failures are not the unlabelled one's: a node
        // reached by two seeds must read the **join** of their labels, and a
        // worklist that expands a node before the stronger label arrives
        // settles it one step too low. Every graph, every seed assignment, so
        // the ordering that hides that is exercised rather than assumed.
        let join = |a: &u8, b: &u8| (*a).max(*b);
        for succ in all_digraphs::<3>() {
            for seed_mask in 0u32..8 {
                for labels in 0u32..27 {
                    let mut seeds: Vec<(u32, u8)> = Vec::new();
                    let mut rest = labels;
                    for i in 0..3u32 {
                        let l = (rest % 3) as u8;
                        rest /= 3;
                        if seed_mask & (1 << i) != 0 {
                            seeds.push((i, l));
                        }
                    }
                    let got = joined(
                        3,
                        0u8,
                        seeds.iter().copied(),
                        |n| succ.get(n as usize).cloned().unwrap_or_default(),
                        join,
                    );
                    assert_eq!(
                        got,
                        joined_oracle(3, &seeds, &succ),
                        "propagate_joined disagrees on succ={succ:?} seeds={seeds:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_propagate_joined_keeps_the_stronger_label_when_two_seeds_reach_one_node() {
        // The shape the labelled engine exists for: a weak claim arriving first
        // must not settle a node the graph supports a stronger claim about. A
        // `join` that picked a side, or an engine that stopped at the first
        // label, answers `1` for node 2 where the graph says `2`.
        let got = joined(
            3,
            0u8,
            [(0u32, 1u8), (1, 2)],
            |n| if n < 2 { vec![2] } else { vec![] },
            |a, b| (*a).max(*b),
        );
        assert_eq!(got, vec![1, 2, 2]);
    }

    #[test]
    fn test_propagate_joined_leaves_an_unreached_node_at_bottom() {
        let got = joined(
            4,
            0u8,
            [(0u32, 2u8)],
            |n| {
                if n == 0 {
                    vec![1]
                } else {
                    vec![]
                }
            },
            |a, b| (*a).max(*b),
        );
        assert_eq!(got, vec![2, 2, 0, 0]);
    }

    #[test]
    fn test_propagate_joined_settles_on_a_cycle_instead_of_re_expanding_forever() {
        // The ascent guard is what terminates this, not the graph being
        // acyclic: a two-node cycle re-expands each end until the label stops
        // moving, and a caller's inheritance graph routinely has cycles.
        let got = joined(2, 0u8, [(0u32, 2u8)], |n| vec![1 - n], |a, b| (*a).max(*b));
        assert_eq!(got, vec![2, 2]);
    }

    #[test]
    fn test_propagate_joined_expands_a_node_at_most_once_per_ascent() {
        // The height bound, stated as a count rather than as prose. Node 0 is
        // seeded twice and ascends 0 → 1 → 2, so it is expanded at most three
        // times; nodes 1 and 2 ascend once each. A missing `joined != *slot`
        // guard re-expands a node on every label that arrives, which on this
        // graph is unbounded.
        let calls = RefCell::new(Vec::new());
        let got = joined(
            3,
            0u8,
            [(0u32, 1u8), (0, 2)],
            |n| {
                calls.borrow_mut().push(n);
                if n < 2 {
                    vec![n + 1]
                } else {
                    vec![]
                }
            },
            |a, b| (*a).max(*b),
        );
        assert_eq!(got, vec![2, 2, 2]);
        for n in 0..3u32 {
            let expansions = calls.borrow().iter().filter(|&&c| c == n).count();
            assert!(
                expansions <= 3,
                "node {n} was expanded {expansions} times for two ascents: {:?}",
                calls.borrow()
            );
        }
    }

    /// A join that never settles: every merge into a self-loop ascends by one.
    fn ascending_join(a: &u64, b: &u64) -> u64 {
        (*a).max(*b).saturating_add(1)
    }

    /// Reddens if the expansion cap is removed: the self-loop would re-expand
    /// forever and the test would not return.
    #[test]
    fn test_propagate_joined_refuses_a_join_that_never_settles() {
        let cap = ExpansionCap { per_node: 8 };
        let got = propagate_joined(1, 0u64, [(0u32, 1u64)], |_| vec![0u32], ascending_join, cap);
        let unsettled = got.expect_err("an unbounded join cannot settle");
        assert_eq!(
            unsettled.refusal,
            KernelError::NotConverged {
                rounds: 8,
                budget: 8
            }
        );
    }

    /// The refusal still carries an answer a may-analysis can take: the reached
    /// node claims the join of every label produced, never less than what the
    /// run had already derived, and an unreached node stays at bottom.
    #[test]
    fn test_propagate_joined_unsettled_over_approximates_with_the_ceiling() {
        let cap = ExpansionCap { per_node: 8 };
        let got = propagate_joined(
            2,
            0u64,
            [(0u32, 1u64)],
            |n| if n == 0 { vec![0u32] } else { vec![] },
            ascending_join,
            cap,
        );
        let labels = got
            .expect_err("an unbounded join cannot settle")
            .over_approximation();
        assert!(
            labels[0] >= 8,
            "the reached node carries the ceiling: {labels:?}"
        );
        assert_eq!(labels[1], 0, "a node no seed reaches stays at bottom");
    }

    #[test]
    fn test_propagate_joined_ignores_a_seed_carrying_bottom() {
        // `bottom` is `join`'s identity, so a seed at `bottom` carries no claim
        // to expand — and enqueueing it would expand its whole subtree for
        // nothing. The successors of a bottom node stay at `bottom`.
        let got = joined(
            2,
            0u8,
            [(0u32, 0u8)],
            |n| {
                if n == 0 {
                    vec![1]
                } else {
                    vec![]
                }
            },
            |a, b| (*a).max(*b),
        );
        assert_eq!(got, vec![0, 0]);
    }

    #[test]
    fn test_propagate_joined_drops_a_seed_outside_the_universe_instead_of_indexing_it() {
        let got = joined(
            2,
            0u8,
            [(5u32, 3u8), (0, 1)],
            |_| Vec::<u32>::new(),
            |a, b| (*a).max(*b),
        );
        assert_eq!(got, vec![1, 0]);
    }

    #[test]
    fn test_propagate_bounded_visits_each_id_at_most_once_however_many_edges_reach_it() {
        // The `O(universe + edges)` claim rests on the mark-on-admit: a node
        // pushed twice would re-expand its whole subtree, and on a graph where
        // everything points at everything that is the difference between linear
        // and quadratic. A dense graph is where a missing mark shows.
        let calls = RefCell::new(Vec::new());
        let mask = propagate_bounded(6, [0u32, 0, 0], |n| {
            calls.borrow_mut().push(n);
            (0..6u32).collect::<Vec<_>>()
        });
        assert!(
            mask.iter().all(|&b| b),
            "a complete graph reaches every node"
        );
        let mut seen = calls.borrow().clone();
        seen.sort_unstable();
        let deduped = {
            let mut d = seen.clone();
            d.dedup();
            d
        };
        assert_eq!(seen, deduped, "a node was expanded twice: {seen:?}");
        assert_eq!(
            seen.len(),
            6,
            "every reachable node is expanded exactly once"
        );
    }

    #[test]
    fn test_propagate_bounded_terminates_on_a_relation_that_only_ever_names_fresh_ids() {
        // The whole reason the universe is a parameter. An unbounded propagation
        // against this relation runs forever, and no discipline on the caller's
        // side is visible from inside the engine.
        let mask = propagate_bounded(4, [0u32], |n| [n + 1, n + 7, u32::MAX - n]);
        assert_eq!(mask, vec![true, true, true, true]);
    }

    #[test]
    fn test_propagate_bounded_drops_a_seed_outside_the_universe_instead_of_indexing_it() {
        // A seed the caller mis-numbered names nothing. Dropping it shrinks the
        // result, which is the anti-conservative direction for a rejecting
        // taint — but it is the caller's numbering that must cover the graph,
        // and panicking here would turn a caller's bug into a compiler crash.
        assert_eq!(
            propagate_bounded(2, [5u32, 0], |_| Vec::new()),
            vec![true, false]
        );
        assert_eq!(
            propagate_bounded(0, [0u32], |_| Vec::new()),
            Vec::<bool>::new()
        );
        assert_eq!(
            propagate_bounded(2, [], |_: u32| vec![0u32]),
            vec![false, false]
        );
    }

    #[test]
    fn test_propagate_bounded_follows_a_self_loop_without_re_expanding_it() {
        let mut expansions = 0;
        let mask = propagate_bounded(2, [0u32], |n| {
            expansions += 1;
            vec![n]
        });
        assert_eq!(mask, vec![true, false]);
        assert_eq!(
            expansions, 1,
            "a self loop must not re-enqueue its own node"
        );
    }

    /// The rescanning oracle for [`grow_worklist`]: re-test every candidate
    /// until a whole round adds nothing. Ignores the declared dependency edges
    /// entirely, which is exactly what makes it an oracle for them.
    fn grow_oracle(
        candidates: &[u32],
        admits: &dyn Fn(u32, &HashSet<u32>) -> bool,
    ) -> HashSet<u32> {
        let mut set = HashSet::new();
        loop {
            let mut grew = false;
            for &c in candidates {
                if !set.contains(&c) && admits(c, &set) {
                    set.insert(c);
                    grew = true;
                }
            }
            if !grew {
                return set;
            }
        }
    }

    #[test]
    fn test_grow_worklist_over_every_three_node_dependency_graph_matches_the_rescanning_oracle() {
        // `admits(c, set)` here is "some declared dependency of `c` is already
        // in the set, or `c` is a seed" — a monotone predicate whose least
        // fixpoint the two engines must agree on, over every graph including
        // the cyclic ones a chain-shaped test never builds.
        let candidates = [0u32, 1, 2];
        for succ in all_digraphs::<3>() {
            for seed_mask in 0u32..8 {
                let deps = |c: u32| succ.get(c as usize).cloned().unwrap_or_default();
                let admits = |c: u32, set: &HashSet<u32>| {
                    seed_mask & (1 << c) != 0 || deps(c).iter().any(|d| set.contains(d))
                };
                let got = grow_worklist(&candidates, deps, admits);
                assert_eq!(
                    got,
                    grow_oracle(&candidates, &admits),
                    "grow_worklist disagrees on deps={succ:?} seeds={seed_mask:b}"
                );
            }
        }
    }

    #[test]
    fn test_grow_worklist_returns_the_same_set_whatever_order_the_candidates_arrive_in() {
        // A least fixpoint does not depend on the order it is computed in. If it
        // did, the answer would depend on how the caller happened to collect its
        // candidates — which is a fact that changes under an unrelated refactor
        // and takes a diagnostic with it.
        let deps = |c: u32| match c {
            1 => vec![0u32],
            2 => vec![1],
            3 => vec![2, 4],
            _ => vec![],
        };
        let admits = |c: u32, set: &HashSet<u32>| c == 0 || deps(c).iter().any(|d| set.contains(d));
        let expected: HashSet<u32> = [0u32, 1, 2, 3].into_iter().collect();
        for order in [
            vec![0u32, 1, 2, 3, 4],
            vec![4u32, 3, 2, 1, 0],
            vec![3u32, 1, 4, 0, 2],
            vec![2u32, 0, 3, 4, 1],
        ] {
            assert_eq!(
                grow_worklist(&order, deps, admits),
                expected,
                "the fixpoint moved with the candidate order {order:?}"
            );
        }
    }

    #[test]
    fn test_grow_worklist_admits_a_duplicated_candidate_exactly_once() {
        // A caller that collects its candidates without deduplicating must get
        // the same set, and must not pay for the duplicate: a second insertion
        // would re-push every dependent and, on a cycle, do it forever.
        let tests = RefCell::new(0u32);
        let set = grow_worklist(
            &[0u32, 0, 1, 1, 0],
            |c| if c == 1 { vec![0u32] } else { vec![] },
            |c, s| {
                *tests.borrow_mut() += 1;
                c == 0 || s.contains(&0)
            },
        );
        assert_eq!(set, [0u32, 1].into_iter().collect::<HashSet<_>>());
        assert!(
            *tests.borrow() <= 8,
            "a duplicated candidate multiplied the re-tests: {}",
            tests.borrow()
        );
    }

    #[test]
    fn test_grow_worklist_on_a_dependency_cycle_settles_instead_of_re_testing_forever() {
        // Two candidates each declaring the other as a dependency: every
        // insertion re-pushes the other one. Termination rests on the
        // `set.contains` guard before the re-push, not on the graph being
        // acyclic — a caller's dependency graph routinely has cycles.
        let deps = |c: u32| vec![1 - c];
        let admits = |_: u32, _: &HashSet<u32>| true;
        assert_eq!(
            grow_worklist(&[0u32, 1], deps, admits),
            [0u32, 1].into_iter().collect::<HashSet<_>>()
        );
    }

    #[test]
    fn test_grow_worklist_that_admits_nothing_never_grows_and_never_re_tests() {
        // The error case: a predicate that refuses everything must yield ⊥ and
        // must not spin. A worklist that re-pushed on a *refusal* rather than on
        // an insertion would loop here.
        let tests = RefCell::new(0u32);
        let set = grow_worklist(
            &[0u32, 1, 2],
            |_| vec![0u32, 1, 2],
            |_, _| {
                *tests.borrow_mut() += 1;
                false
            },
        );
        assert!(set.is_empty());
        assert_eq!(
            *tests.borrow(),
            3,
            "each candidate is tested once and dropped"
        );
    }

    #[test]
    fn test_grow_worklist_with_an_undeclared_dependency_can_lose_an_element() {
        // Which way the omission runs, stated as a test rather than as prose: a
        // candidate whose `depends_on` omits an edge is never re-tested when
        // that edge's target enters, so it is left OUT of a set a rescanning
        // loop would have included. For a taint that exists to reject, that is
        // the anti-conservative direction — over-declare.
        let candidates = [1u32, 0];
        let admits = |c: u32, set: &HashSet<u32>| c == 0 || set.contains(&0);
        let honest = grow_worklist(
            &candidates,
            |c| if c == 1 { vec![0u32] } else { vec![] },
            admits,
        );
        let silent = grow_worklist(&candidates, |_| Vec::<u32>::new(), admits);
        assert_eq!(honest, [0u32, 1].into_iter().collect::<HashSet<_>>());
        assert_eq!(silent, [0u32].into_iter().collect::<HashSet<_>>());
        assert_eq!(honest, grow_oracle(&candidates, &admits));
    }

    #[test]
    fn test_propagate_joined_drops_a_successor_outside_the_universe_instead_of_indexing_it() {
        // A relation naming an id past the universe must not index the label table.
        let got = joined(2, 0u8, [(0u32, 1u8)], |_| vec![7u32], |a, b| (*a).max(*b));
        assert_eq!(got, vec![1, 0]);
    }
}
