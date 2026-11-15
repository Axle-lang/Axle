//! Transitive weight accumulation over a directed graph.
//!
//! Some analyses budget a node against a weight that is not its own: what a
//! call site *costs* includes the callee's body when that body is folded into
//! it, and what that body costs includes its own folded callees. A per-node
//! weight answers the wrong question, and the two diverge without limit.
//!
//! [`accumulate_transitive`] is the mechanism: iterative post-order, memoised,
//! with the caller deciding per successor — from the successor's own accumulated
//! weight — whether it contributes. That decision is where the domain lives; the
//! traversal here names nothing (R-09).
//!
//! **Cycles and bad ids contribute nothing.** A successor already on the walked
//! path, or out of range, is skipped rather than followed. So a graph whose
//! cycles the caller failed to exclude loses an accumulation instead of spinning,
//! and every weight stays at least the node's own — the direction that costs a
//! caller its optimisation rather than its correctness.

/// Accumulate a transitive weight per node.
///
/// `own[n]` is the node's own weight and `succ[n]` its out-edges;
/// `contributes(s, total(s))` decides whether successor `s` adds its accumulated
/// weight to its predecessor's. A successor is settled before the question is
/// asked, so `contributes` always sees a final weight.
///
/// The returned vector is indexed like `own`. `succ` shorter than `own` simply
/// leaves those nodes edgeless.
pub fn accumulate_transitive<F>(
    own: &[usize],
    succ: &[Vec<usize>],
    mut contributes: F,
) -> Vec<usize>
where
    F: FnMut(usize, usize) -> bool,
{
    let mut w = Walk {
        // Every node starts at its own weight, so a node the walk never reaches
        // still holds a meaningful answer.
        total: own.to_vec(),
        done: vec![false; own.len()],
        on_path: vec![false; own.len()],
        stack: Vec::new(),
    };
    for start in 0..own.len() {
        if w.done[start] {
            continue;
        }
        w.enter(start);
        while let Some(&(node, next)) = w.stack.last() {
            match w.classify(succ, node, next) {
                Edge::Exhausted => w.settle(node),
                Edge::Skip => w.advance(),
                // The only arm that does **not** advance: the edge is re-read on
                // the way back up, once the successor it names is settled.
                Edge::Descend(s) => w.enter(s),
                Edge::Charge(s) => {
                    w.advance();
                    if contributes(s, w.total[s]) {
                        w.total[node] = w.total[node].saturating_add(w.total[s]);
                    }
                }
            }
        }
    }
    w.total
}

/// What the frame on top of the stack should do with the edge it is looking at.
/// Named rather than left to a chain of guards, so the four cases are read off
/// the type instead of reconstructed by elimination.
enum Edge {
    /// No edge left at this frame: the node's weight is final.
    Exhausted,
    /// A successor that contributes nothing — out of range, or a back edge into
    /// the path currently being walked.
    Skip,
    /// A successor whose own weight is not settled yet.
    Descend(usize),
    /// A settled successor, ready to be charged to its predecessor.
    Charge(usize),
}

struct Walk {
    total: Vec<usize>,
    done: Vec<bool>,
    /// Nodes on the path from the current root, so a back edge is recognised
    /// without a separate cycle search.
    on_path: Vec<bool>,
    /// (node, index of the next out-edge to consider). Explicit, so a deep graph
    /// cannot overflow the process stack.
    stack: Vec<(usize, usize)>,
}

impl Walk {
    fn classify(&self, succ: &[Vec<usize>], node: usize, next: usize) -> Edge {
        let edges: &[usize] = succ.get(node).map_or(&[], |v| v.as_slice());
        match edges.get(next) {
            None => Edge::Exhausted,
            Some(&s) if s >= self.total.len() || self.on_path[s] => Edge::Skip,
            Some(&s) if self.done[s] => Edge::Charge(s),
            Some(&s) => Edge::Descend(s),
        }
    }

    fn enter(&mut self, node: usize) {
        self.on_path[node] = true;
        self.stack.push((node, 0));
    }

    fn settle(&mut self, node: usize) {
        self.done[node] = true;
        self.on_path[node] = false;
        self.stack.pop();
    }

    /// Move the top frame past the edge it just handled.
    fn advance(&mut self) {
        if let Some(frame) = self.stack.last_mut() {
            frame.1 += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chain `0 → 1 → 2` where every successor contributes: each node carries
    /// its own weight plus everything below it.
    #[test]
    fn test_accumulate_transitive_chain_sums_the_whole_tail() {
        let own = [1, 2, 4];
        let succ = vec![vec![1], vec![2], vec![]];
        assert_eq!(
            accumulate_transitive(&own, &succ, |_, _| true),
            vec![7, 6, 4]
        );
    }

    /// The same graph with a successor refused: its weight stops there, and its
    /// own accumulation is unaffected — the predicate governs the edge, not the
    /// node.
    #[test]
    fn test_accumulate_transitive_refused_successor_contributes_nothing() {
        let own = [1, 2, 4];
        let succ = vec![vec![1], vec![2], vec![]];
        assert_eq!(
            accumulate_transitive(&own, &succ, |s, _| s != 1),
            vec![1, 6, 4]
        );
    }

    /// A successor reached twice is charged twice: the edges carry multiplicity,
    /// which is the point for a caller counting folded call sites.
    #[test]
    fn test_accumulate_transitive_repeated_edge_is_charged_twice() {
        let own = [1, 5];
        let succ = vec![vec![1, 1], vec![]];
        assert_eq!(accumulate_transitive(&own, &succ, |_, _| true), vec![11, 5]);
    }

    /// The predicate sees the successor's **settled** weight, not its own — the
    /// property a caller thresholding on transitive size depends on.
    ///
    /// `1` owns 2 and accumulates to 6, so a ceiling of 5 refuses it at `0`
    /// while its own weight would have passed: reading `own` there would give
    /// `[3, 6, 4]`.
    #[test]
    fn test_accumulate_transitive_predicate_sees_the_settled_weight() {
        let own = [1, 2, 4];
        let succ = vec![vec![1], vec![2], vec![]];
        assert_eq!(
            accumulate_transitive(&own, &succ, |_, total| total <= 5),
            vec![1, 6, 4]
        );
    }

    /// A shared successor is settled once and charged to both predecessors — the
    /// memoisation is what keeps a diamond linear instead of exponential.
    #[test]
    fn test_accumulate_transitive_shared_successor_is_charged_to_each_predecessor() {
        let own = [1, 1, 1, 10];
        let succ = vec![vec![1, 2], vec![3], vec![3], vec![]];
        assert_eq!(
            accumulate_transitive(&own, &succ, |_, _| true),
            vec![23, 11, 11, 10]
        );
    }

    /// A cycle contributes nothing and terminates: every node keeps at least its
    /// own weight.
    #[test]
    fn test_accumulate_transitive_cycle_terminates_without_accumulating() {
        let own = [1, 2, 4];
        let succ = vec![vec![1], vec![2], vec![0]];
        let total = accumulate_transitive(&own, &succ, |_, _| true);
        assert!(
            total.iter().zip(own.iter()).all(|(t, o)| t >= o),
            "a weight is never below the node's own: {total:?}"
        );
    }

    /// A self-loop is a back edge like any other.
    #[test]
    fn test_accumulate_transitive_self_loop_contributes_nothing() {
        let own = [3];
        let succ = vec![vec![0]];
        assert_eq!(accumulate_transitive(&own, &succ, |_, _| true), vec![3]);
    }

    /// An out-of-range successor is skipped rather than dereferenced.
    #[test]
    fn test_accumulate_transitive_out_of_range_successor_is_skipped() {
        let own = [1, 2];
        let succ = vec![vec![9, 1], vec![]];
        assert_eq!(accumulate_transitive(&own, &succ, |_, _| true), vec![3, 2]);
    }

    /// A `succ` shorter than `own` leaves the missing nodes edgeless.
    #[test]
    fn test_accumulate_transitive_short_successor_list_is_edgeless() {
        let own = [1, 2, 3];
        let succ = vec![vec![1]];
        assert_eq!(
            accumulate_transitive(&own, &succ, |_, _| true),
            vec![3, 2, 3]
        );
    }

    /// No nodes: no work, no panic.
    #[test]
    fn test_accumulate_transitive_empty_graph_is_empty() {
        assert!(accumulate_transitive(&[], &[], |_, _| true).is_empty());
    }

    #[test]
    fn test_accumulate_transitive_a_two_cycle_charges_the_forward_edge_and_skips_the_back_edge() {
        let own = [1, 2];
        let succ = vec![vec![1], vec![0]];
        assert_eq!(accumulate_transitive(&own, &succ, |_, _| true), vec![3, 2]);
    }

    #[test]
    fn test_accumulate_transitive_saturates_at_the_largest_weight() {
        let own = [usize::MAX, 1];
        let succ = vec![vec![1], vec![]];
        assert_eq!(
            accumulate_transitive(&own, &succ, |_, _| true),
            vec![usize::MAX, 1]
        );
    }

    #[test]
    fn test_accumulate_transitive_asks_the_predicate_once_per_edge_of_a_shared_diamond() {
        let own = [1, 1, 1, 1];
        let succ = vec![vec![1, 2], vec![3], vec![3], vec![]];
        let mut asked = 0;
        let total = accumulate_transitive(&own, &succ, |_, _| {
            asked += 1;
            true
        });
        assert_eq!(asked, 4, "one question per edge, not per path");
        assert_eq!(total, vec![5, 2, 2, 1]);
    }

    #[test]
    fn test_accumulate_transitive_a_deep_chain_totals_every_node_on_the_tail() {
        const DEPTH: usize = 50_000;
        let own = vec![1usize; DEPTH];
        let succ: Vec<Vec<usize>> = (0..DEPTH)
            .map(|n| {
                if n + 1 < DEPTH {
                    vec![n + 1]
                } else {
                    Vec::new()
                }
            })
            .collect();
        let total = accumulate_transitive(&own, &succ, |_, _| true);
        assert_eq!(total[0], DEPTH);
        assert_eq!(total[DEPTH - 1], 1);
    }
}
