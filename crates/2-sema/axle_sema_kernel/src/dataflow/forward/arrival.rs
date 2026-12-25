//! What arrives at a node: the merge of its predecessors' out-states, and which
//! edges are back edges.
//!
//! Entry: predecessor lists of a structurally forward-numbered graph, and the
//! out-states solved so far. Exit: one in-state, ⊥ where nothing arrives.

use std::borrow::Borrow;

use crate::dataflow::lattice::Lattice;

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
    let selected: Vec<&S> = ps
        .iter()
        .filter(|&&p| edges.admits(p, node))
        .filter_map(|&p| out.get(p))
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
/// [`forward_dataflow_widened`](super::forward_dataflow_widened) must widen at.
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

#[cfg(test)]
mod tests {
    use axle_interval::Interval;

    use super::*;
    use crate::dataflow::lattice::Lifted;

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
}
