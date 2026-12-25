//! The forward solver with delayed widening at the loop headers, so an
//! infinite-height lattice terminates by construction.
//!
//! Entry: a [`WidenedSolve`]. Exit: a [`Fixpoint`] of every node's out-state, whose
//! convergence flag a **must**-analysis reads before trusting anything.

use std::ops::Range;

use crate::dataflow::Fixpoint;

/// Everything [`forward_dataflow_widened`] solves over, named so no call site
/// has to remember an argument order.
pub struct WidenedSolve<'a, S, M, W, T> {
    /// Predecessor lists; `preds[n]` feeds node `n`.
    pub preds: &'a [Vec<usize>],
    /// The state of a node with no predecessors.
    pub entry: S,
    /// The round-zero state of every node: the lattice bottom.
    pub init: S,
    /// Which nodes widen (see [`back_edge_targets`](super::back_edge_targets)).
    pub widen_at: &'a [bool],
    /// Rounds of plain join, per stretch, before widening starts.
    pub widen_delay: u32,
    /// Merge of the incoming `(pred, state)` pairs at a node.
    pub meet: M,
    /// `widen(node, previous, candidate)` at a widening node.
    pub widen: W,
    /// Out-state of a node from its in-state.
    pub transfer: T,
    /// Round cap, per stretch.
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
/// # A loop settles before the code after it is read
///
/// The nodes are cut wherever no back edge crosses, and each stretch is swept
/// until it stops moving before the next one is entered. A bound that climbs
/// round after round inside a loop would otherwise carry everything downstream
/// along with it, to states that are all thrown away. Rounds, the widening delay
/// and the cap are therefore counted per stretch: a loop reached late has the
/// whole delay to converge, whatever the loops before it spent.
///
/// [`Fixpoint::iterations`] is the count of the stretch that took the most, and a
/// stretch that hits the cap ends the solve there.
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
/// `widen_at[node]` selects the widening points (see [`back_edge_targets`](super::back_edge_targets)); a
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
/// skipped — the rounds, the verdict and every state are those of a sweep that
/// skips nothing.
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
    let stretches = Stretches::of(solve.preds);
    let mut sweep = Sweep::of(solve);
    let mut iterations = 0;
    for stretch in stretches {
        let settled = sweep.settle(stretch);
        iterations = iterations.max(settled.iterations);
        if !settled.converged {
            return Fixpoint {
                state: sweep.state,
                iterations,
                converged: false,
            };
        }
    }
    Fixpoint {
        state: sweep.state,
        iterations,
        converged: true,
    }
}

/// The node sequence cut wherever no back edge crosses: each stretch is one node
/// outside every loop, or an outermost loop with everything it holds.
///
/// Control never returns from a stretch to an earlier one, so once a stretch is
/// settled no later one can move it.
struct Stretches<'a> {
    preds: &'a [Vec<usize>],
    /// The first node of the stretch to hand out next.
    start: usize,
}

impl<'a> Stretches<'a> {
    fn of(preds: &'a [Vec<usize>]) -> Self {
        Self { preds, start: 0 }
    }

    /// The end of the stretch `first` opens: past every latch that jumps back
    /// into a node already in it.
    fn end_of_stretch(&self, first: usize) -> usize {
        let mut last = first;
        let mut node = first;
        while node <= last {
            last = last.max(self.latch_of(node));
            node += 1;
        }
        node
    }

    /// The last node a back edge into `node` leaves from, `node` itself without one.
    fn latch_of(&self, node: usize) -> usize {
        self.preds[node]
            .iter()
            .copied()
            .filter(|&pred| pred < self.preds.len())
            .fold(node, usize::max)
    }
}

impl Iterator for Stretches<'_> {
    type Item = Range<usize>;

    fn next(&mut self) -> Option<Range<usize>> {
        let first = self.start;
        if first >= self.preds.len() {
            return None;
        }
        self.start = self.end_of_stretch(first);
        Some(first..self.start)
    }
}

/// A solve under way: the out-states so far, and when each last moved.
struct Sweep<'a, S, M, W, T> {
    solve: WidenedSolve<'a, S, M, W, T>,
    state: Vec<S>,
    moves: Moves,
}

impl<'a, S, M, W, T> Sweep<'a, S, M, W, T>
where
    S: Clone + PartialEq,
    M: Fn(usize, &[(usize, &S)]) -> S,
    W: Fn(usize, &S, &S) -> S,
    T: Fn(usize, S) -> S,
{
    fn of(solve: WidenedSolve<'a, S, M, W, T>) -> Self {
        let nodes = solve.preds.len();
        Self {
            state: vec![solve.init.clone(); nodes],
            moves: Moves::over(nodes),
            solve,
        }
    }

    /// Sweep `stretch` until a round moves none of its nodes, or the cap.
    ///
    /// Ascending node order, updating **in place** (Gauss–Seidel): a fact crosses a
    /// straight line in one round, where a snapshot per round (Jacobi) would advance
    /// it one node at a time. Only a back edge reads the previous round.
    fn settle(&mut self, stretch: Range<usize>) -> Fixpoint<()> {
        for round in 0..self.solve.max_iters {
            let widening = round >= self.solve.widen_delay;
            let mut moved = false;
            for node in stretch.clone() {
                moved |= self.revisit(node, widening);
            }
            if !moved {
                return Fixpoint {
                    state: (),
                    iterations: round + 1,
                    converged: true,
                };
            }
        }
        Fixpoint {
            state: (),
            iterations: self.solve.max_iters,
            converged: false,
        }
    }

    /// Recompute `node` if its answer can have changed; whether it did.
    fn revisit(&mut self, node: usize, widening: bool) -> bool {
        let widens = widening && self.solve.widen_at.get(node).copied().unwrap_or(false);
        if !widens && !self.moves.inputs_moved(node, &self.solve.preds[node]) {
            return false;
        }
        self.moves.evaluated(node);

        let candidate = (self.solve.transfer)(node, self.state_entering(node));
        // `state[node]` still holds the previous round's value.
        let next = match widens {
            true => (self.solve.widen)(node, &self.state[node], &candidate),
            false => candidate,
        };
        if next == self.state[node] {
            return false;
        }
        self.state[node] = next;
        self.moves.moved(node);
        true
    }

    fn state_entering(&self, node: usize) -> S {
        let preds = &self.solve.preds[node];
        if preds.is_empty() {
            return self.solve.entry.clone();
        }
        let incoming: Vec<(usize, &S)> = preds
            .iter()
            .filter_map(|&pred| Some((pred, self.state.get(pred)?)))
            .collect();
        match incoming.is_empty() {
            true => self.solve.init.clone(),
            false => (self.solve.meet)(node, &incoming),
        }
    }
}

/// When each node last read its inputs and when its out-state last moved, on one
/// logical clock.
struct Moves {
    now: u64,
    moved_at: Vec<u64>,
    /// `None` for a node never evaluated.
    evaluated_at: Vec<Option<u64>>,
}

impl Moves {
    fn over(nodes: usize) -> Self {
        Self {
            now: 0,
            moved_at: vec![0; nodes],
            evaluated_at: vec![None; nodes],
        }
    }

    /// Whether one of `preds` moved since `node` last read it, or `node` never did.
    fn inputs_moved(&self, node: usize, preds: &[usize]) -> bool {
        let Some(read_at) = self.evaluated_at[node] else {
            return true;
        };
        preds
            .iter()
            .filter_map(|&pred| self.moved_at.get(pred))
            .any(|&moved_at| moved_at > read_at)
    }

    fn evaluated(&mut self, node: usize) {
        self.now += 1;
        self.evaluated_at[node] = Some(self.now);
    }

    fn moved(&mut self, node: usize) {
        self.now += 1;
        self.moved_at[node] = self.now;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::iter;

    use axle_interval::Interval;

    use super::super::{back_edge_targets, meet_all};
    use super::*;
    use crate::dataflow::lattice::{Lattice, Lifted};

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

    /// The widening counter the random solves run: join is `max`, widening jumps to
    /// `u32::MAX`, the entry state is `1` and ⊥ is `0`.
    struct Counter<'a> {
        preds: &'a [Vec<usize>],
        widen_delay: u32,
        max_iters: u32,
    }

    impl Counter<'_> {
        /// Every node of `stretches` recomputed every round — the oracle the
        /// input-tracking skip must reproduce.
        fn sweep_without_skipping(
            &self,
            stretches: impl IntoIterator<Item = Range<usize>>,
            transfer: impl Fn(usize, u32) -> u32,
        ) -> Fixpoint<Vec<u32>> {
            let widen_at = back_edge_targets(self.preds);
            let mut state = vec![0u32; self.preds.len()];
            let mut iterations = 0;
            for stretch in stretches {
                let mut converged = false;
                for round in 0..self.max_iters {
                    iterations = iterations.max(round + 1);
                    let before = state.clone();
                    for node in stretch.clone() {
                        let entering = self.entering(node, &state);
                        let candidate = transfer(node, entering);
                        let widens = round >= self.widen_delay && widen_at[node];
                        state[node] = match widens && candidate > state[node] {
                            true => u32::MAX,
                            false => candidate,
                        };
                    }
                    converged = state == before;
                    if converged {
                        break;
                    }
                }
                if !converged {
                    return Fixpoint {
                        state,
                        iterations,
                        converged,
                    };
                }
            }
            Fixpoint {
                state,
                iterations,
                converged: true,
            }
        }

        fn entering(&self, node: usize, state: &[u32]) -> u32 {
            match self.preds[node].is_empty() {
                true => 1,
                false => self.preds[node]
                    .iter()
                    .filter_map(|&pred| state.get(pred).copied())
                    .max()
                    .unwrap_or(0),
            }
        }

        fn solve(&self, transfer: impl Fn(usize, u32) -> u32) -> Fixpoint<Vec<u32>> {
            forward_dataflow_widened(WidenedSolve {
                preds: self.preds,
                entry: 1u32,
                init: 0u32,
                widen_at: &back_edge_targets(self.preds),
                widen_delay: self.widen_delay,
                meet: |_, ins: &[(usize, &u32)]| ins.iter().map(|&(_, &s)| s).max().unwrap_or(0),
                widen: |_, prev: &u32, cand: &u32| if cand > prev { u32::MAX } else { *cand },
                transfer,
                max_iters: self.max_iters,
            })
        }
    }

    /// A reproducible stream of pseudo-random numbers.
    struct Stream {
        seed: u64,
    }

    impl Stream {
        fn next(&mut self) -> u64 {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            self.seed
        }

        /// A graph of up to nine nodes, every node reached from an earlier one, with
        /// back edges and self-loops.
        fn graph(&mut self) -> Vec<Vec<usize>> {
            let nodes = (self.next() % 9) as usize + 1;
            (0..nodes)
                .map(|node| {
                    if node == 0 {
                        return Vec::new();
                    }
                    let mut preds = vec![(self.next() as usize) % node];
                    if self.next().is_multiple_of(3) {
                        preds.push((self.next() as usize) % nodes);
                    }
                    preds
                })
                .collect()
        }
    }

    const GRAPHS: usize = 300;
    const SEED: u64 = 0x9E3779B97F4A7C15;
    /// A delay no solve of these graphs reaches.
    const NEVER_WIDENED: u32 = 200;

    #[test]
    fn test_forward_dataflow_widened_skipping_unmoved_nodes_changes_nothing() {
        // The transfer is not monotone: purity is the only property the skip rests
        // on, so the states, the rounds and the verdict must hold without it.
        let mut stream = Stream { seed: SEED };
        for _ in 0..GRAPHS {
            let preds = stream.graph();
            let salt: Vec<u64> = preds.iter().map(|_| stream.next() % 7).collect();
            let transfer = |node: usize, i: u32| match salt[node] {
                0 => i.saturating_add(1),
                1 => i.saturating_add(2).min(9),
                2 => (i / 2).saturating_add(3),
                3 => 9u32.saturating_sub(i.min(9)),
                _ => i,
            };
            for widen_delay in [0, 1, 3, 40] {
                let counter = Counter {
                    preds: &preds,
                    widen_delay,
                    max_iters: 24,
                };
                let want = counter.sweep_without_skipping(Stretches::of(&preds), transfer);
                let got = counter.solve(transfer);
                assert_eq!(
                    (got.state, got.iterations, got.converged),
                    (want.state, want.iterations, want.converged),
                    "preds={preds:?} salt={salt:?} delay={widen_delay}"
                );
            }
        }
    }

    /// Cutting the graph reaches the same least fixpoint as sweeping it whole: a
    /// monotone transfer of finite height has one, whatever the order.
    #[test]
    fn test_forward_dataflow_widened_settling_loop_by_loop_reaches_the_least_fixpoint() {
        let mut stream = Stream { seed: SEED };
        for _ in 0..GRAPHS {
            let preds = stream.graph();
            let salt: Vec<u32> = preds.iter().map(|_| (stream.next() % 4) as u32).collect();
            let transfer = |node: usize, i: u32| i.max((i + salt[node]).min(9));
            let counter = Counter {
                preds: &preds,
                widen_delay: NEVER_WIDENED,
                max_iters: NEVER_WIDENED,
            };
            let whole = counter.sweep_without_skipping(iter::once(0..preds.len()), transfer);
            let got = counter.solve(transfer);
            assert!(whole.converged && got.converged);
            assert_eq!(got.state, whole.state, "preds={preds:?} salt={salt:?}");
        }
    }

    /// A stretch ends after node `k` exactly when no edge runs from past `k` back
    /// to `k` or before.
    #[test]
    fn test_stretches_cut_wherever_no_back_edge_crosses() {
        let mut stream = Stream { seed: SEED };
        for _ in 0..GRAPHS {
            let preds = stream.graph();
            let crossed = |k: usize| (0..=k).any(|node| preds[node].iter().any(|&pred| pred > k));
            let want: Vec<usize> = (0..preds.len()).filter(|&k| !crossed(k)).collect();
            let got: Vec<usize> = Stretches::of(&preds).map(|s| s.end - 1).collect();
            assert_eq!(got, want, "preds={preds:?}");
        }
    }

    /// 0 → 1 ⇄ 2 → 3: the counter climbs in the loop until it is widened, and the
    /// node after the loop is read once, on the settled state.
    #[test]
    fn test_forward_dataflow_widened_reads_the_code_after_a_climbing_loop_once() {
        const AFTER: usize = 3;
        let preds = vec![vec![], vec![0, 2], vec![1], vec![1]];
        let visits = Cell::new(0);
        let counter = Counter {
            preds: &preds,
            widen_delay: 8,
            max_iters: 24,
        };
        let solved = counter.solve(|node, i| match node {
            2 => i.saturating_add(1),
            AFTER => {
                visits.set(visits.get() + 1);
                i
            }
            _ => i,
        });
        assert!(solved.converged);
        assert_eq!(solved.state[AFTER], u32::MAX);
        assert_eq!(visits.get(), 1);
    }

    /// Two loops in a row, the first climbing until it is widened: the second
    /// converges at its own pace and is not widened for the rounds the first spent.
    #[test]
    fn test_forward_dataflow_widened_gives_each_loop_the_whole_delay() {
        const CEILING: u32 = 4;
        const AFTER_THE_FIRST: usize = 3;
        const SECOND_HEADER: usize = 4;
        const SECOND_LATCH: usize = 5;
        let preds = vec![vec![], vec![0, 2], vec![1], vec![1], vec![3, 5], vec![4]];
        let counter = Counter {
            preds: &preds,
            widen_delay: 6,
            max_iters: 24,
        };
        let solved = counter.solve(|node, i| match node {
            2 => i.saturating_add(1),
            AFTER_THE_FIRST => u32::from(i == u32::MAX),
            // Climbs once the first loop has settled, and carries a widened bound round.
            SECOND_LATCH if (1..CEILING).contains(&i) => i + 1,
            _ => i,
        });
        assert!(solved.converged);
        assert_eq!(solved.state[SECOND_HEADER], CEILING);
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
