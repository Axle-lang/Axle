//! Natural loops — which blocks are *inside* a loop, not merely where one
//! starts.
//!
//! # Role
//!
//! A back-edge target names a loop header. Everything a consumer wants to do
//! next — hoist, count nesting depth, decide whether a block runs on every
//! iteration, forget what the body writes — needs the **body**.
//!
//! That derivation (backward reachability from the latch, stopping at the
//! header) has one correct form, so it lives here.
//!
//! # Which edges close a loop, and which only look like it
//!
//! A retreating edge is one whose target is still on the depth-first stack when
//! it is followed. It closes a **natural** loop only when its target dominates
//! its source: then every path into the region passes the header, and an
//! analysis may assume the header holds whenever any body block does.
//!
//! When the target does *not* dominate the source, the region has two entries
//! and that assumption is false.
//!
//! Such an edge is put in [`LoopForest::irreducible_edges`] and in **no** loop.
//!
//! Treating it as a loop anyway is the failure this exists to prevent: a header
//! wrongly assumed to precede the body lets a bound proven at the header be
//! read as holding on a path that never reached it.
//!
//! A caller that needs soundness abandons the function when this list is
//! non-empty; one that only wants a heuristic may read the loops it did find,
//! which are genuine.

use crate::graph::dominators::{invert, BlockId, DomTree};

/// One natural loop: its header, the edges that close it, and its body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NaturalLoop {
    /// The single entry — every path into the body passes it.
    pub header: BlockId,
    /// The sources of the back edges into the header, ascending.
    pub latches: Vec<BlockId>,
    /// Every block in the loop, header included, ascending: the header plus
    /// everything that reaches a latch without passing it.
    ///
    /// Membership does **not** imply the header dominates the block. A
    /// predecessor of a latch that is unreachable from the entry reaches that
    /// latch like any other, so it lands in the body while no path from the
    /// entry passes the header to get to it. Anything that turns membership
    /// into "this runs on every iteration" — hoisting, a loop-carried fact —
    /// asks [`DomTree::dominates`] as well, or filters the unreachable blocks
    /// out of the graph before building the forest.
    pub body: Vec<BlockId>,
    /// The index in [`LoopForest::loops`] of the enclosing loop, or `None` at
    /// the outermost level.
    pub parent: Option<usize>,
}

/// The natural loops of a graph, and the edges that are in none of them.
pub struct LoopForest {
    loops: Vec<NaturalLoop>,
    irreducible: Vec<(BlockId, BlockId)>,
    /// The innermost loop containing each block, by index into `loops`.
    innermost: Vec<Option<usize>>,
    /// Nesting depth of each block; 0 outside every loop.
    depth: Vec<u32>,
}

impl LoopForest {
    /// Derive the loops of the graph `tree` was built over.
    pub fn of(preds: &[Vec<usize>], tree: &DomTree) -> LoopForest {
        let n = tree.block_count().min(preds.len());
        let succ = invert(preds, n);
        let (retreating, irreducible) = classify_retreating(&succ, tree, n);

        // Group the natural back edges by the header they close on: several
        // latches into one header are one loop, not several.
        let mut headers: Vec<usize> = retreating.iter().map(|&(_, h)| h).collect();
        headers.sort_unstable();
        headers.dedup();

        let mut loops: Vec<NaturalLoop> = headers
            .iter()
            .map(|&h| {
                let latches: Vec<usize> = retreating
                    .iter()
                    .filter(|&&(_, target)| target == h)
                    .map(|&(src, _)| src)
                    .collect();
                let body = natural_body(h, &latches, preds, n);
                NaturalLoop {
                    header: BlockId(h as u32),
                    latches: sorted_ids(latches),
                    body: sorted_ids(body),
                    parent: None,
                }
            })
            .collect();

        assign_parents(&mut loops);
        let (innermost, depth) = index_blocks(&loops, n);
        LoopForest {
            loops,
            irreducible,
            innermost,
            depth,
        }
    }

    /// Every natural loop, ordered by header index.
    pub fn loops(&self) -> &[NaturalLoop] {
        &self.loops
    }

    /// The innermost loop `b` belongs to, or `None` when it is in none.
    pub fn innermost_containing(&self, b: BlockId) -> Option<&NaturalLoop> {
        self.innermost
            .get(b.index())
            .copied()
            .flatten()
            .and_then(|i| self.loops.get(i))
    }

    /// The retreating edges that close no natural loop — the graph is
    /// irreducible through each of them. Reported, never treated as a loop.
    pub fn irreducible_edges(&self) -> &[(BlockId, BlockId)] {
        &self.irreducible
    }

    /// How many loops `b` is inside; 0 outside every loop.
    pub fn depth_of(&self, b: BlockId) -> u32 {
        self.depth.get(b.index()).copied().unwrap_or(0)
    }
}

/// Retreating edges split by whether the target dominates the source: the
/// natural ones seed a [`NaturalLoop`], the rest are reported as irreducible
/// rather than absorbed into a loop that does not exist.
type RetreatingEdges = (Vec<(usize, usize)>, Vec<(BlockId, BlockId)>);

/// Split the retreating edges into those whose target dominates their source
/// (natural back edges) and those whose target does not (irreducible).
///
/// Depth-first from the tree's root, with a block grey while it is on the
/// stack — the only way to tell a retreating edge from a plain forward or cross
/// edge. Iterative, so a deep graph cannot overflow the native stack.
fn classify_retreating(succ: &[Vec<usize>], tree: &DomTree, n: usize) -> RetreatingEdges {
    const WHITE: u8 = 0;
    const GREY: u8 = 1;
    const BLACK: u8 = 2;

    let mut natural: Vec<(usize, usize)> = Vec::new();
    let mut irreducible: Vec<(BlockId, BlockId)> = Vec::new();
    let Some(root) = tree.entry() else {
        return (natural, irreducible);
    };
    let root = root.index();
    if root >= n {
        return (natural, irreducible);
    }

    let mut colour = vec![WHITE; n];
    colour[root] = GREY;
    let mut stack: Vec<(usize, usize)> = vec![(root, 0)];
    while let Some(&(node, cursor)) = stack.last() {
        let next = succ.get(node).and_then(|outs| outs.get(cursor)).copied();
        let Some(target) = next else {
            if let Some(slot) = colour.get_mut(node) {
                *slot = BLACK;
            }
            stack.pop();
            continue;
        };
        if let Some(top) = stack.last_mut() {
            top.1 = cursor + 1;
        }
        match colour.get(target).copied() {
            Some(GREY) => {
                let (src, dst) = (BlockId(node as u32), BlockId(target as u32));
                if tree.dominates(dst, src) {
                    natural.push((node, target));
                } else {
                    irreducible.push((src, dst));
                }
            }
            Some(WHITE) => {
                if let Some(slot) = colour.get_mut(target) {
                    *slot = GREY;
                }
                stack.push((target, 0));
            }
            _ => {}
        }
    }
    (natural, irreducible)
}

/// The blocks of the natural loop closed by `latches` on `header`: `header`
/// itself, plus everything that reaches a latch without passing the header.
fn natural_body(header: usize, latches: &[usize], preds: &[Vec<usize>], n: usize) -> Vec<usize> {
    let mut inside = vec![false; n];
    if let Some(slot) = inside.get_mut(header) {
        *slot = true;
    }
    let mut stack: Vec<usize> = Vec::new();
    for &l in latches {
        match inside.get_mut(l) {
            Some(slot) if !*slot => {
                *slot = true;
                stack.push(l);
            }
            _ => {}
        }
    }
    while let Some(m) = stack.pop() {
        for &p in preds.get(m).into_iter().flatten() {
            match inside.get_mut(p) {
                Some(slot) if !*slot => {
                    *slot = true;
                    stack.push(p);
                }
                _ => {}
            }
        }
    }
    (0..n).filter(|&b| inside[b]).collect()
}

/// Sort and wrap a set of dense indices as block ids.
fn sorted_ids(mut ids: Vec<usize>) -> Vec<BlockId> {
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter().map(|i| BlockId(i as u32)).collect()
}

/// Link each loop to the smallest other loop whose body contains its header.
///
/// Natural loops sharing a block are nested rather than overlapping, so "the
/// smallest one that contains my header" is the enclosing loop.
fn assign_parents(loops: &mut [NaturalLoop]) {
    let bodies: Vec<Vec<BlockId>> = loops.iter().map(|l| l.body.clone()).collect();
    for (i, loop_i) in loops.iter_mut().enumerate() {
        let header = loop_i.header;
        let mut best: Option<usize> = None;
        for (j, body) in bodies.iter().enumerate() {
            if i == j || !body.contains(&header) {
                continue;
            }
            let smaller = match best.and_then(|k| bodies.get(k)) {
                Some(prev) => body.len() < prev.len(),
                None => true,
            };
            if smaller {
                best = Some(j);
            }
        }
        loop_i.parent = best;
    }
}

/// Per-block innermost loop and nesting depth, derived once so a query costs
/// nothing.
fn index_blocks(loops: &[NaturalLoop], n: usize) -> (Vec<Option<usize>>, Vec<u32>) {
    let mut innermost: Vec<Option<usize>> = vec![None; n];
    for (i, l) in loops.iter().enumerate() {
        for b in &l.body {
            let Some(slot) = innermost.get_mut(b.index()) else {
                continue;
            };
            let tighter = match slot.and_then(|k| loops.get(k)) {
                Some(prev) => l.body.len() < prev.body.len(),
                None => true,
            };
            if tighter {
                *slot = Some(i);
            }
        }
    }
    let depth = innermost
        .iter()
        .map(|slot| {
            let mut d = 0u32;
            let mut cur = *slot;
            while let Some(i) = cur {
                d = d.saturating_add(1);
                cur = loops.get(i).and_then(|l| l.parent);
            }
            d
        })
        .collect();
    (innermost, depth)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(i: u32) -> BlockId {
        BlockId(i)
    }

    fn forest(preds: &[Vec<usize>]) -> LoopForest {
        let tree = DomTree::from_preds(preds, b(0));
        LoopForest::of(preds, &tree)
    }

    #[test]
    fn test_a_single_loop_reports_its_header_latch_and_body() {
        // 0 → 1 → 2 → 1, 1 → 3.
        let preds = vec![vec![], vec![0, 2], vec![1], vec![1]];
        let f = forest(&preds);
        assert_eq!(f.loops().len(), 1);
        let l = &f.loops()[0];
        assert_eq!(l.header, b(1));
        assert_eq!(l.latches, vec![b(2)]);
        assert_eq!(l.body, vec![b(1), b(2)], "the exit is outside the loop");
        assert_eq!(l.parent, None);
        assert!(f.irreducible_edges().is_empty());
    }

    #[test]
    fn test_a_straight_line_has_no_loop() {
        let preds = vec![vec![], vec![0], vec![1]];
        let f = forest(&preds);
        assert!(f.loops().is_empty());
        assert!(f.irreducible_edges().is_empty());
        assert_eq!(f.depth_of(b(1)), 0);
        assert!(f.innermost_containing(b(1)).is_none());
    }

    #[test]
    fn test_an_empty_graph_has_no_loop() {
        let f = forest(&[]);
        assert!(f.loops().is_empty());
        assert!(f.irreducible_edges().is_empty());
        assert_eq!(f.depth_of(b(0)), 0);
    }

    #[test]
    fn test_a_self_loop_is_a_one_block_loop() {
        let preds = vec![vec![], vec![0, 1]];
        let f = forest(&preds);
        assert_eq!(f.loops().len(), 1);
        assert_eq!(f.loops()[0].body, vec![b(1)]);
        assert_eq!(f.loops()[0].latches, vec![b(1)]);
        assert_eq!(f.depth_of(b(1)), 1);
    }

    #[test]
    fn test_nested_loops_carry_their_parent_and_depth() {
        // Outer 1..4 with latch 4 → 1; inner 2..3 with latch 3 → 2.
        //   0 → 1 → 2 → 3 → 2, 3 → 4 → 1, 1 → 5
        let preds = vec![vec![], vec![0, 4], vec![1, 3], vec![2], vec![3], vec![1]];
        let f = forest(&preds);
        assert_eq!(f.loops().len(), 2);
        let outer = f
            .loops()
            .iter()
            .position(|l| l.header == b(1))
            .expect("the outer header is 1");
        let inner = f
            .loops()
            .iter()
            .position(|l| l.header == b(2))
            .expect("the inner header is 2");
        assert_eq!(f.loops()[inner].parent, Some(outer));
        assert_eq!(f.loops()[outer].parent, None);
        assert_eq!(f.loops()[outer].body, vec![b(1), b(2), b(3), b(4)]);
        assert_eq!(f.loops()[inner].body, vec![b(2), b(3)]);

        assert_eq!(f.depth_of(b(0)), 0);
        assert_eq!(f.depth_of(b(1)), 1);
        assert_eq!(f.depth_of(b(3)), 2, "the inner body is two loops deep");
        assert_eq!(f.depth_of(b(5)), 0, "the exit is outside both");
        assert_eq!(
            f.innermost_containing(b(3)).map(|l| l.header),
            Some(b(2)),
            "the innermost loop wins"
        );
    }

    #[test]
    fn test_two_latches_on_one_header_are_one_loop() {
        // 0 → 1 → {2, 3} → 1.
        let preds = vec![vec![], vec![0, 2, 3], vec![1], vec![1]];
        let f = forest(&preds);
        assert_eq!(f.loops().len(), 1, "one header, one loop");
        assert_eq!(f.loops()[0].latches, vec![b(2), b(3)]);
        assert_eq!(f.loops()[0].body, vec![b(1), b(2), b(3)]);
    }

    #[test]
    fn test_an_irreducible_region_is_reported_and_forms_no_loop() {
        // 0 → {1, 2}; 1 ↔ 2. The cycle has two entries, so neither block
        // dominates the other and neither retreating edge closes a loop.
        // Claiming a header here would let a fact proven at it be read on a path
        // that entered the region the other way.
        let preds = vec![vec![], vec![0, 2], vec![0, 1]];
        let f = forest(&preds);
        assert!(f.loops().is_empty(), "no natural loop: {:?}", f.loops());
        assert_eq!(
            f.irreducible_edges().len(),
            1,
            "the retreating edge is handed back, not absorbed: {:?}",
            f.irreducible_edges()
        );
        assert_eq!(f.depth_of(b(1)), 0);
    }

    #[test]
    fn test_a_cycle_unreachable_from_the_entry_is_not_walked() {
        // 0 → 1; 2 ↔ 3 sits apart. A depth-first search from the entry never
        // enters it, so it closes nothing.
        let preds = vec![vec![], vec![0], vec![3], vec![2]];
        let f = forest(&preds);
        assert!(f.loops().is_empty());
        assert!(f.irreducible_edges().is_empty());
    }

    /// The body of a natural loop, by forward search: `b` is inside when it is
    /// the header, or when some latch is reachable from it without passing the
    /// header. The independent reading of the same definition
    /// [`natural_body`] computes backwards.
    fn in_body_oracle(header: usize, latches: &[usize], succ: &[Vec<usize>], b: usize) -> bool {
        if b == header {
            return true;
        }
        let mut seen = vec![false; succ.len()];
        let mut stack = vec![b];
        while let Some(x) = stack.pop() {
            if x == header || seen[x] {
                continue;
            }
            seen[x] = true;
            if latches.contains(&x) {
                return true;
            }
            for &s in &succ[x] {
                stack.push(s);
            }
        }
        false
    }

    /// Enumerate every digraph on `N` nodes rooted at 0 and check the loop
    /// bodies against the definition, and the irreducible edges against theirs.
    fn check_loop_bodies_against_definition<const N: usize>() {
        let edges: Vec<(usize, usize)> = (0..N).flat_map(|i| (0..N).map(move |j| (i, j))).collect();
        let mut loops_found = 0;
        let mut irreducible_found = 0;
        for mask in 0u32..(1 << edges.len()) {
            let mut preds = vec![Vec::new(); N];
            let mut succ = vec![Vec::new(); N];
            for (k, &(i, j)) in edges.iter().enumerate() {
                if mask & (1 << k) != 0 {
                    preds[j].push(i);
                    succ[i].push(j);
                }
            }
            let tree = DomTree::from_preds(&preds, b(0));
            let f = LoopForest::of(&preds, &tree);
            for l in f.loops() {
                loops_found += 1;
                // A latch is a real edge whose target dominates it.
                for latch in &l.latches {
                    assert!(
                        succ[latch.index()].contains(&l.header.index()),
                        "latch {latch:?} has no edge to {:?} in {succ:?}",
                        l.header
                    );
                    assert!(
                        tree.dominates(l.header, *latch),
                        "a natural latch is dominated by its header"
                    );
                }
                // The body is exactly the header plus what reaches a latch
                // without passing the header.
                let latches: Vec<usize> = l.latches.iter().map(|x| x.index()).collect();
                let want: Vec<usize> = (0..N)
                    .filter(|&x| in_body_oracle(l.header.index(), &latches, &succ, x))
                    .collect();
                let got: Vec<usize> = l.body.iter().map(|x| x.index()).collect();
                assert_eq!(got, want, "body of {:?} for succ={succ:?}", l.header);
                assert!(
                    l.body.contains(&l.header),
                    "a loop always contains its header"
                );
            }
            for &(src, dst) in f.irreducible_edges() {
                irreducible_found += 1;
                assert!(
                    !tree.dominates(dst, src),
                    "an irreducible edge is precisely one whose target does not \
                     dominate its source"
                );
                assert!(
                    f.loops()
                        .iter()
                        .all(|l| l.header != dst || !l.latches.contains(&src)),
                    "an irreducible edge is in no loop"
                );
            }
        }
        assert!(loops_found > 0, "the sweep found real loops to check");
        assert!(
            irreducible_found > 0,
            "the sweep found real irreducible edges, so the second half of the \
             property is not quantified over nothing"
        );
    }

    #[test]
    fn prop_loop_bodies_match_the_definition_over_every_small_digraph() {
        check_loop_bodies_against_definition::<3>();
    }

    #[test]
    fn prop_loop_bodies_match_the_definition_over_every_four_node_digraph() {
        check_loop_bodies_against_definition::<4>();
    }

    /// An entry that loops on itself is a one-block loop: the back edge's target
    /// dominates its source trivially, so it is natural, not irreducible.
    #[test]
    fn test_an_entry_that_loops_on_itself_is_a_one_block_loop() {
        let f = forest(&[vec![0]]);
        assert_eq!(f.loops().len(), 1);
        assert_eq!(f.loops()[0].header, b(0));
        assert_eq!(f.loops()[0].body, vec![b(0)]);
        assert_eq!(f.depth_of(b(0)), 1);
    }

    /// Block 0 enters the cycle 1 → 2 → 3 → 1 at all three of its blocks, so no
    /// block dominates the rest of the cycle. The one retreating edge closes no
    /// loop and is reported as irreducible.
    #[test]
    fn test_a_cycle_with_three_entries_forms_no_loop_and_reports_its_retreating_edge() {
        let preds = vec![vec![], vec![0, 3], vec![0, 1], vec![0, 2]];
        let f = forest(&preds);
        assert!(f.loops().is_empty(), "no natural loop: {:?}", f.loops());
        assert_eq!(f.irreducible_edges(), &[(b(3), b(1))]);
    }

    /// Two loops at one depth come back in header order, neither nested in the
    /// other, so a consumer iterating them sees a stable sequence.
    #[test]
    fn test_sibling_loops_are_reported_in_header_order_with_no_parent() {
        let preds = vec![vec![], vec![0, 1], vec![0, 2]];
        let f = forest(&preds);
        let headers: Vec<BlockId> = f.loops().iter().map(|l| l.header).collect();
        assert_eq!(headers, vec![b(1), b(2)]);
        assert!(f.loops().iter().all(|l| l.parent.is_none()));
    }

    /// Queries about a block the forest was not built over answer "outside every
    /// loop" rather than indexing past the table.
    #[test]
    fn test_depth_and_membership_of_an_unknown_block_are_none_and_zero() {
        let f = forest(&[vec![], vec![0, 1]]);
        assert_eq!(
            f.depth_of(b(1)),
            1,
            "the self-loop on block 1 is a real loop"
        );
        assert_eq!(f.depth_of(b(9)), 0);
        assert!(f.innermost_containing(b(9)).is_none());
    }
}
