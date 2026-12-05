//! Forward dataflow over an explicit control-flow graph — the flow-sensitive
//! solver a sema analysis rides instead of hand-rolling its own forward walk,
//! branch join and loop fixpoint.
//!
//! One solver, [`forward_dataflow_widened`]: delayed widening at the loop
//! headers, so an infinite-height lattice terminates by construction, and a
//! [`Fixpoint`] that carries the convergence flag a **must**-analysis reads
//! before trusting anything. Beside it, the building blocks a caller merging
//! states itself shares: [`meet_all`], [`in_state_from`] and [`EdgeKind`].
//!
//! Language-agnostic (L0, R-09): the CFG is predecessor lists of bare `usize`,
//! the state is a caller generic, and the meet / widen / transfer are closures.

use std::borrow::Borrow;

use crate::dataflow::lattice::Lattice;
use crate::dataflow::Fixpoint;

/// Which predecessor edges an in-state reads — the one place the back-edge
/// convention is spelled, so no caller re-derives it.
///
/// `pred >= node` **is** the back edge in a structurally forward-numbered
/// reducible CFG (a header is built, hence numbered, before its body), the same
/// test [`back_edge_targets`] uses to place the widening points.
///
/// Splitting a header's in-state along it is what makes a co-inductive proof a
/// proof: the **base case** reads [`EdgeKind::Entry`] (the loop's entry path,
/// untouched by any assumption) and the **inductive step** reads
/// [`EdgeKind::Back`] (what the body re-establishes). Read both together and
/// the base case restates itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EdgeKind {
    /// Every predecessor — the ordinary in-state at a node.
    All,
    /// Back edges only (`pred >= node`) — the inductive step.
    Back,
    /// Forward edges only (`pred < node`) — the loop's entry path, the base case.
    Entry,
}

impl EdgeKind {
    /// Does an edge from `pred` into `node` belong to this selection?
    fn admits(self, pred: usize, node: usize) -> bool {
        match self {
            EdgeKind::All => true,
            EdgeKind::Back => pred >= node,
            EdgeKind::Entry => pred < node,
        }
    }
}

/// The lattice meet of a set of states — [`Lattice::join`] folded from the
/// first state, so a single input is returned as it is and no assumption is made
/// about [`Lattice::bottom`] being a join identity (a `MapLattice` has no
/// representable ⊥). An empty slice is ⊥, the reading of "no path contributes
/// here". Owned states or references into a solver's state vector alike.
pub fn meet_all<S: Lattice, B: Borrow<S>>(states: &[B]) -> S {
    match states.split_first() {
        None => S::bottom(),
        Some((first, rest)) => rest
            .iter()
            .fold(first.borrow().clone(), |acc, s| acc.join(s.borrow())),
    }
}

/// The state arriving at `node`: the meet of every predecessor's out-state, or
/// `entry` for a node with no predecessors. [`in_state_from`] with
/// [`EdgeKind::All`].
pub fn in_state<S: Lattice>(preds: &[Vec<usize>], out: &[S], entry: &S, node: usize) -> S {
    in_state_from(preds, out, entry, node, EdgeKind::All)
}

/// The state arriving at `node` over the `edges` selection only.
///
/// # The entry seed is not a uniform fallback, and that asymmetry is load-bearing
///
/// * [`EdgeKind::All`] — a node with **no predecessors at all** is the function's
///   entry, so it takes `entry`.
/// * [`EdgeKind::Entry`] — an empty forward selection means the entry seed *is*
///   what arrives on the base-case path, so it takes `entry`.
/// * [`EdgeKind::Back`] — an empty back-edge selection stays ⊥. A header with no
///   back edge re-establishes nothing, and handing it `entry` would let the
///   inductive step read the base case and call it a step.
///
/// A predecessor with no out-state recorded contributes nothing rather than
/// panicking; for a must-analysis that only ever loosens the result (⊥ /
/// "unreached" is the fail-closed answer downstream).
pub fn in_state_from<S: Lattice>(
    preds: &[Vec<usize>],
    out: &[S],
    entry: &S,
    node: usize,
    edges: EdgeKind,
) -> S {
    let ps: &[usize] = preds.get(node).map(Vec::as_slice).unwrap_or(&[]);
    let selected: Vec<S> = ps
        .iter()
        .copied()
        .filter(|&p| edges.admits(p, node))
        .filter_map(|p| out.get(p).cloned())
        .collect();
    match edges {
        EdgeKind::All if ps.is_empty() => entry.clone(),
        EdgeKind::Entry if selected.is_empty() => entry.clone(),
        EdgeKind::All | EdgeKind::Entry | EdgeKind::Back => meet_all(&selected),
    }
}

/// The nodes that are the target of a **back edge** — a predecessor whose index
/// is `>= n`. In a structurally forward-numbered reducible CFG (a loop header
/// is built, hence numbered, before its body, so the latch edge runs high →
/// low), these are exactly the loop headers — the widening points
/// [`forward_dataflow_widened`] must widen at.
///
/// A pure structural property of `preds`, so the widening set is derived, never
/// guessed.
pub fn back_edge_targets(preds: &[Vec<usize>]) -> Vec<bool> {
    preds
        .iter()
        .enumerate()
        .map(|(node, ps)| ps.iter().any(|&p| p >= node))
        .collect()
}

/// Everything [`forward_dataflow_widened`] solves over, named so no call site
/// has to remember an argument order.
pub struct WidenedSolve<'a, S, M, W, T> {
    /// Predecessor lists; `preds[n]` feeds node `n`.
    pub preds: &'a [Vec<usize>],
    /// The state of a node with no predecessors.
    pub entry: S,
    /// The round-zero state of every node: the lattice bottom.
    pub init: S,
    /// Which nodes widen (see [`back_edge_targets`]).
    pub widen_at: &'a [bool],
    /// Rounds of plain join before widening starts.
    pub widen_delay: u32,
    /// Merge of the incoming `(pred, state)` pairs at a node.
    pub meet: M,
    /// `widen(node, previous, candidate)` at a widening node.
    pub widen: W,
    /// Out-state of a node from its in-state.
    pub transfer: T,
    /// Round cap.
    pub max_iters: u32,
}

/// A forward dataflow fixpoint over an explicit control-flow graph given by its
/// predecessor adjacency, with **delayed widening** at the given nodes — a
/// fixpoint that *terminates by construction* on an infinite-height lattice,
/// instead of iterating on hope and reporting `converged == false` when a
/// loosening chain never stabilises.
///
/// `preds[n]` lists the node indices whose **out**-state flows into node `n`;
/// `preds.len()` is the node count. The result holds the **out**-state of every
/// node: `out[n] = transfer(n, in[n])`.
///
/// # A capped result is not a fixpoint
///
/// When `max_iters` elapse first, [`Fixpoint::converged`] is `false` and the
/// states are a truncated ascent. Whether that is still usable depends on the
/// caller: it over-approximates only for a step that widens upward, so a
/// **must**-analysis treats non-convergence as a refusal and reads the states
/// through [`Fixpoint::trusted`].
///
/// # An out-of-range predecessor contributes nothing
///
/// A predecessor id that is not a node has no out-state to contribute, so it is
/// dropped — the reading [`in_state_from`] gives it too. A node whose *every*
/// listed predecessor is out of range keeps `init` (⊥), "nothing reaches here":
/// the fail-closed answer a must-analysis needs, where `entry` would assert the
/// function's entry facts at an arbitrary node.
/// [`crate::graph::cfg::CfgGraph`] rejects such an id before it enters a
/// predecessor list, so this is the second line, not the first.
///
/// # Rounds
///
/// For the first `widen_delay` rounds the solve is the plain join fixpoint, so
/// a loop that reaches its precise fixed point quickly (the overwhelming common
/// case) is left **exactly** as an unwidened solve would leave it.
/// From round `widen_delay` on, each widening node's new out-state is
/// `widen(prev_out, candidate)` rather than `candidate`: a bound that keeps
/// loosening is forced up the lattice (a difference bound jumps straight to ⊤,
/// dropped) so the ascending chain stabilises.
///
/// `widen` is supplied as a closure — the kernel names no lattice detail,
/// exactly as `meet` is a closure — and it MUST over-approximate the join
/// (`join(a,b) ⊑ widen(a,b)`) and have finite height for the termination
/// guarantee to hold.
///
/// `widen_at[node]` selects the widening points (see [`back_edge_targets`]); a
/// node absent / `false` there never widens.
///
/// When no state loosens, the result is bit-identical to the plain solve —
/// widening only ever changes a bound that would otherwise not converge, and a
/// difference-bound widen only ever *loosens* (toward ⊤), so a
/// **must**-analysis reading the result stays sound: a widened bound proves
/// strictly less, never more.
///
/// # Widening sees the node too
///
/// `widen(node, prev, cand)` receives the node it is widening at. A caller that
/// injects a *separately verified* fact at a node needs it: widening compares
/// against the previous round, so a fact the current round introduced is absent
/// from `prev` and gets discarded — permanently, since widening is never undone.
///
/// Knowing the node lets the caller exempt exactly the facts it has discharged
/// elsewhere, which neither loosens the others nor risks the termination the
/// widening provides (a re-asserted constant cannot drift).
///
/// # The meet sees which edge each state arrived on
///
/// `meet(node, &[(pred, state)])` receives the merging node and each incoming
/// state **paired with the predecessor it came from**, rather than a bare list
/// of states.
///
/// A merge is not always edge-blind: proving a loop invariant co-inductively
/// means assuming it on the **back edge** while leaving the entry path an
/// independent reading — assume it on both and the base case becomes a
/// restatement of itself, which proves nothing. The caller can tell the two
/// apart only if it knows the provenance, and `pred >= node` is exactly the
/// back-edge test [`back_edge_targets`] already uses. Keeping the pairing in
/// the kernel means no caller has to reconstruct the adjacency it was built
/// from.
///
/// The states are lent, not copied: a merge that needs a state of its own clones
/// the one it keeps, and the transfer takes its in-state by value.
///
/// # A node whose inputs did not move is not recomputed
///
/// `meet`, `transfer` and `widen` MUST be pure functions of their arguments.
/// Given that, a node none of whose predecessors changed since its last
/// evaluation would recompute exactly the out-state it already holds, so it is
/// skipped — the rounds, the `stable` verdict and every state are those of the
/// full sweep.
///
/// A widening point is always recomputed once widening is on, because its
/// result also reads its own previous value.
pub fn forward_dataflow_widened<S, M, W, T>(solve: WidenedSolve<'_, S, M, W, T>) -> Fixpoint<Vec<S>>
where
    S: Clone + PartialEq,
    M: Fn(usize, &[(usize, &S)]) -> S,
    W: Fn(usize, &S, &S) -> S,
    T: Fn(usize, S) -> S,
{
    let WidenedSolve {
        preds,
        entry,
        init,
        widen_at,
        widen_delay,
        meet,
        widen,
        transfer,
        max_iters,
    } = solve;
    let n = preds.len();
    let seed_state = init.clone();
    let mut state = vec![init; n];
    let mut iterations = 0;
    let mut converged = false;

    // A logical clock: `changed_at[p]` is when `p`'s out-state last moved,
    // `evaluated_at[node]` when `node` last read its inputs.
    let mut clock: u64 = 0;
    let mut changed_at = vec![0u64; n];
    let mut evaluated_at: Vec<Option<u64>> = vec![None; n];
    for r in 0..max_iters {
        iterations += 1;
        let widening = r >= widen_delay;
        let mut stable = true;

        // Ascending node order, updating **in place** (Gauss–Seidel): a fact
        // crosses a straight-line region in one round, where a snapshot-per-round
        // sweep (Jacobi) would advance it one node at a time. Only a back edge
        // (`p >= node`) reads the previous round, resolving the loop-carried
        // dependency; the least fixpoint is the same either way.
        for node in 0..n {
            let widens_here = widening && widen_at.get(node).copied().unwrap_or(false);
            let inputs_moved = match evaluated_at[node] {
                None => true,
                Some(seen) => preds[node]
                    .iter()
                    .any(|&p| changed_at.get(p).is_some_and(|&at| at > seen)),
            };
            if !inputs_moved && !widens_here {
                continue;
            }
            clock += 1;
            evaluated_at[node] = Some(clock);
            let in_state = if preds[node].is_empty() {
                entry.clone()
            } else {
                let pred_outs: Vec<(usize, &S)> = preds[node]
                    .iter()
                    .filter_map(|&p| state.get(p).map(|s| (p, s)))
                    .collect();
                if pred_outs.is_empty() {
                    seed_state.clone()
                } else {
                    meet(node, &pred_outs)
                }
            };
            let cand = transfer(node, in_state);

            // Widen against this node's value from the previous round — the
            // in-place write below is what makes `state[node]` still hold it.
            let next = if widens_here {
                widen(node, &state[node], &cand)
            } else {
                cand
            };
            if next != state[node] {
                stable = false;
                clock += 1;
                changed_at[node] = clock;
                state[node] = next;
            }
        }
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
mod in_state_tests {
    use super::*;
    use crate::dataflow::lattice::Lifted;
    use crate::interval::Interval;

    /// `Lifted<Interval>` — the same reachability-lifted shape a real
    /// must-analysis rides, with `Unreached` as ⊥.
    type S = Lifted<Interval>;

    fn facts(c: i128) -> S {
        Lifted::Facts(Interval::constant(c))
    }

    /// A loop: node 0 enters, node 1 is the header (preds = entry 0 **and**
    /// latch 2), node 2 is the body/latch.
    fn loop_preds() -> Vec<Vec<usize>> {
        vec![vec![], vec![0, 2], vec![1]]
    }

    #[test]
    fn test_meet_all_of_an_empty_slice_is_bottom() {
        assert_eq!(meet_all::<S, S>(&[]), Lifted::Unreached);
    }

    /// Reddens if `meet_all` folds from `bottom()`: a `MapLattice` has no
    /// representable ⊥, its `bottom()` is the all-⊤ map, and a single
    /// constrained input would come back unconstrained.
    #[test]
    fn test_meet_all_of_a_single_map_state_is_that_state() {
        use crate::dataflow::lattice::MapLattice;

        let mut constrained: MapLattice<u8, Interval> = MapLattice::new();
        constrained.set(1, Interval::constant(3));
        let met = meet_all::<MapLattice<u8, Interval>, _>(std::slice::from_ref(&constrained));
        assert_eq!(met, constrained);
    }

    #[test]
    fn test_meet_all_drops_a_fact_not_proven_on_every_path() {
        // The must-analysis reading: only what both paths carry survives.
        let joined = meet_all(&[facts(1), facts(5)]);
        assert_eq!(
            joined,
            Lifted::Facts(Interval::constant(1).join(Interval::constant(5)))
        );
        // An unreached path is the identity, not a contradiction.
        assert_eq!(meet_all(&[facts(1), Lifted::Unreached]), facts(1));
    }

    #[test]
    fn test_in_state_of_a_node_with_no_predecessors_is_the_entry_seed() {
        let preds = loop_preds();
        let out = vec![facts(9), facts(9), facts(9)];
        assert_eq!(in_state(&preds, &out, &facts(42), 0), facts(42));
    }

    #[test]
    fn test_in_state_meets_every_predecessor() {
        let preds = loop_preds();
        let out = vec![facts(0), facts(7), facts(4)];
        // Header 1 reads both pred 0 (entry, out=0) and pred 2 (latch, out=4).
        assert_eq!(
            in_state(&preds, &out, &facts(99), 1),
            meet_all(&[facts(0), facts(4)])
        );
    }

    #[test]
    fn test_back_and_entry_split_a_header_along_the_back_edge() {
        // THE property the co-inductive proof rests on: at header 1 the base
        // case must read ONLY the entry path (pred 0) and the inductive step
        // ONLY the latch (pred 2 >= 1). Read both together — as a plain
        // `in_state` does — and the base case restates itself.
        let preds = loop_preds();
        let out = vec![facts(0), facts(7), facts(4)];
        let entry = facts(99);
        assert_eq!(
            in_state_from(&preds, &out, &entry, 1, EdgeKind::Entry),
            facts(0),
            "base case sees the entry path alone"
        );
        assert_eq!(
            in_state_from(&preds, &out, &entry, 1, EdgeKind::Back),
            facts(4),
            "inductive step sees the latch alone"
        );
        assert_ne!(
            in_state_from(&preds, &out, &entry, 1, EdgeKind::Entry),
            in_state_from(&preds, &out, &entry, 1, EdgeKind::All),
            "an entry-path reading that equals the full meet proves nothing"
        );
    }

    #[test]
    fn test_a_back_edge_is_pred_greater_or_equal_to_node_not_strictly_greater() {
        // A self-loop (`pred == node`) IS a back edge — the same boundary
        // `back_edge_targets` uses to place the widening points. Off-by-one here
        // and a self-looping header's step reads nothing.
        let preds = vec![vec![], vec![0, 1]];
        let out = vec![facts(0), facts(4)];
        assert_eq!(
            in_state_from(&preds, &out, &facts(99), 1, EdgeKind::Back),
            facts(4),
            "pred == node is a back edge"
        );
        assert!(back_edge_targets(&preds)[1], "…and the widening set agrees");
    }

    #[test]
    fn test_an_empty_back_selection_stays_bottom_never_the_entry_seed() {
        // A node with only forward predecessors re-establishes nothing. Handing
        // it the entry seed would let the inductive step read the base case and
        // call it a step — so `Back` must NOT fall back the way `Entry` does.
        let preds = loop_preds();
        let out = vec![facts(0), facts(7), facts(4)];
        assert_eq!(
            in_state_from(&preds, &out, &facts(99), 2, EdgeKind::Back),
            Lifted::Unreached
        );
        assert_eq!(
            in_state_from(&preds, &out, &facts(99), 2, EdgeKind::Entry),
            facts(7),
            "…while the forward selection is read normally"
        );
    }

    #[test]
    fn test_an_empty_entry_selection_falls_back_to_the_entry_seed() {
        // Header 1's only predecessor is its own latch: nothing arrives on a
        // forward edge, so the entry seed IS the base-case state.
        let preds = vec![vec![], vec![1]];
        let out = vec![facts(0), facts(4)];
        assert_eq!(
            in_state_from(&preds, &out, &facts(42), 1, EdgeKind::Entry),
            facts(42)
        );
    }

    #[test]
    fn test_an_out_of_range_predecessor_contributes_nothing_instead_of_panicking() {
        let preds = vec![vec![], vec![0, 99]];
        let out = vec![facts(3), facts(3)];
        assert_eq!(in_state(&preds, &out, &facts(42), 1), facts(3));
        // An unknown node reads as having no predecessors at all.
        assert_eq!(in_state(&preds, &out, &facts(42), 7), facts(42));
    }
}

#[cfg(test)]
mod solver_tests {
    use super::*;
    use crate::dataflow::lattice::Lifted;
    use crate::interval::Interval;

    type S = Lifted<Interval>;

    fn facts(c: i128) -> S {
        Lifted::Facts(Interval::constant(c))
    }

    /// 0 → 1 (fine), and node 2 whose only listed predecessor is not a node.
    fn preds_with_a_fabricated_id() -> Vec<Vec<usize>> {
        vec![vec![], vec![0], vec![99]]
    }

    #[test]
    fn test_forward_dataflow_widened_out_of_range_predecessor_leaves_the_node_at_bottom() {
        // The widened solver is the one the relational pass actually rides, so
        // it is the hot path for this input.
        let preds = preds_with_a_fabricated_id();
        let widen_at = back_edge_targets(&preds);
        let fx = forward_dataflow_widened(WidenedSolve {
            preds: &preds,
            entry: facts(7),
            init: Lifted::Unreached,
            widen_at: &widen_at,
            widen_delay: 1,
            meet: |_, ins: &[(usize, &S)]| {
                let states: Vec<&S> = ins.iter().map(|&(_, s)| s).collect();
                meet_all(&states)
            },
            widen: |_, prev: &S, cand: &S| prev.widen(cand),
            transfer: |_, s: S| s,
            max_iters: 8,
        });
        assert_eq!(fx.state[1], facts(7));
        assert_eq!(fx.state[2], Lifted::Unreached);
        assert!(fx.converged);
    }

    /// The widened solve as a full Gauss–Seidel sweep that recomputes every node
    /// every round — the oracle the input-tracking skip must reproduce.
    fn full_sweep(
        preds: &[Vec<usize>],
        widen_at: &[bool],
        widen_delay: u32,
        transfer: impl Fn(usize, u32) -> u32,
        max_iters: u32,
    ) -> Fixpoint<Vec<u32>> {
        let mut state = vec![0u32; preds.len()];
        let mut iterations = 0;
        let mut converged = false;
        for r in 0..max_iters {
            iterations += 1;
            let mut stable = true;
            for node in 0..preds.len() {
                let ins: Vec<u32> = preds[node]
                    .iter()
                    .filter_map(|&p| state.get(p).copied())
                    .collect();
                let in_state = if preds[node].is_empty() {
                    1
                } else {
                    ins.iter().copied().max().unwrap_or(0)
                };
                let cand = transfer(node, in_state);
                let next = if r >= widen_delay && widen_at[node] && cand > state[node] {
                    u32::MAX
                } else {
                    cand
                };
                if next != state[node] {
                    stable = false;
                    state[node] = next;
                }
            }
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

    #[test]
    fn test_forward_dataflow_widened_skipping_unmoved_nodes_equals_the_full_sweep() {
        // Random graphs with back edges and self-loops, a transfer that is not
        // monotone, and every widening delay: the states, the round count and the
        // convergence verdict must all be the full sweep's. Purity is the only
        // property the skip rests on, so a non-monotone transfer is the harder test.
        let mut seed: u64 = 0x9E3779B97F4A7C15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..300 {
            let n = (next() % 9) as usize + 1;
            let preds: Vec<Vec<usize>> = (0..n)
                .map(|node| {
                    if node == 0 {
                        return Vec::new();
                    }
                    let mut ps = vec![(next() as usize) % node];
                    if next().is_multiple_of(3) {
                        ps.push((next() as usize) % n);
                    }
                    ps
                })
                .collect();
            let widen_at = back_edge_targets(&preds);
            let salt: Vec<u32> = (0..n).map(|_| (next() % 7) as u32).collect();
            let transfer = |node: usize, i: u32| match salt[node] {
                0 => i.saturating_add(1),
                1 => i.saturating_add(2).min(9),
                2 => (i / 2).saturating_add(3),
                3 => 9u32.saturating_sub(i.min(9)),
                _ => i,
            };
            for delay in [0, 1, 3, 40] {
                let want = full_sweep(&preds, &widen_at, delay, transfer, 24);
                let got = forward_dataflow_widened(WidenedSolve {
                    preds: &preds,
                    entry: 1u32,
                    init: 0u32,
                    widen_at: &widen_at,
                    widen_delay: delay,
                    meet: |_, ins: &[(usize, &u32)]| {
                        ins.iter().map(|&(_, &s)| s).max().unwrap_or(0)
                    },
                    widen: |_, prev: &u32, cand: &u32| if cand > prev { u32::MAX } else { *cand },
                    transfer,
                    max_iters: 24,
                });
                assert_eq!(
                    (got.state, got.iterations, got.converged),
                    (want.state, want.iterations, want.converged),
                    "preds={preds:?} salt={salt:?} delay={delay}"
                );
            }
        }
    }

    #[test]
    fn test_forward_dataflow_widened_solves_a_diamond_by_meeting_both_arms() {
        // The nominal shape, so the guard above is not read as the whole
        // contract: 0 → {1, 2} → 3, and the merge keeps only what both arms
        // carry.
        let preds = vec![vec![], vec![0], vec![0], vec![1, 2]];
        let widen_at = back_edge_targets(&preds);
        let fx = forward_dataflow_widened(WidenedSolve {
            preds: &preds,
            entry: facts(0),
            init: Lifted::Unreached,
            widen_at: &widen_at,
            widen_delay: 1,
            meet: |_, ins: &[(usize, &S)]| {
                let states: Vec<&S> = ins.iter().map(|&(_, s)| s).collect();
                meet_all(&states)
            },
            widen: |_, prev: &S, cand: &S| prev.widen(cand),
            transfer: |node, s: S| match node {
                1 => facts(1),
                2 => facts(5),
                _ => s,
            },
            max_iters: 8,
        });
        assert!(fx.converged);
        assert_eq!(fx.state[3], meet_all(&[facts(1), facts(5)]));
    }

    #[test]
    fn test_back_edge_targets_marks_a_header_whose_back_edge_is_a_self_loop() {
        let preds = vec![vec![], vec![1], vec![0]];
        assert_eq!(back_edge_targets(&preds), vec![false, true, false]);
    }

    #[test]
    fn test_in_state_from_an_unknown_node_is_bottom_on_the_back_selection_only() {
        let preds = vec![vec![], vec![0]];
        let out = vec![facts(0), facts(4)];
        assert_eq!(
            in_state_from(&preds, &out, &facts(99), 7, EdgeKind::Back),
            Lifted::Unreached
        );
        assert_eq!(
            in_state_from(&preds, &out, &facts(99), 7, EdgeKind::Entry),
            facts(99)
        );
    }

    #[test]
    fn test_forward_dataflow_widened_never_hands_the_meet_an_empty_input_list() {
        let preds = preds_with_a_fabricated_id();
        let widen_at = back_edge_targets(&preds);
        let fx = forward_dataflow_widened(WidenedSolve {
            preds: &preds,
            entry: facts(7),
            init: Lifted::Unreached,
            widen_at: &widen_at,
            widen_delay: 1,
            meet: |_, ins: &[(usize, &S)]| {
                assert!(
                    !ins.is_empty(),
                    "a node reached only by a fabricated id takes the seed"
                );
                let states: Vec<&S> = ins.iter().map(|&(_, s)| s).collect();
                meet_all(&states)
            },
            widen: |_, prev: &S, cand: &S| prev.widen(cand),
            transfer: |_, s: S| s,
            max_iters: 8,
        });
        assert_eq!(fx.state[2], Lifted::Unreached);
    }

    #[test]
    fn test_forward_dataflow_widened_a_zero_budget_returns_the_bottom_state_unconverged() {
        let preds = vec![vec![], vec![0]];
        let widen_at = back_edge_targets(&preds);
        let fx = forward_dataflow_widened(WidenedSolve {
            preds: &preds,
            entry: facts(7),
            init: Lifted::Unreached,
            widen_at: &widen_at,
            widen_delay: 0,
            meet: |_, ins: &[(usize, &S)]| {
                let states: Vec<&S> = ins.iter().map(|&(_, s)| s).collect();
                meet_all(&states)
            },
            widen: |_, prev: &S, cand: &S| prev.widen(cand),
            transfer: |_, s: S| s,
            max_iters: 0,
        });
        assert!(!fx.converged);
        assert_eq!(fx.iterations, 0);
        assert_eq!(fx.state, vec![Lifted::Unreached, Lifted::Unreached]);
    }
}
