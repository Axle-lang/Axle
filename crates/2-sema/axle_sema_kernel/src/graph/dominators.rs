//! Immediate-dominator tree over a control-flow graph — the shared
//! dominance oracle a flow-sensitive analysis queries to prove "block A
//! always executes before block B".
//!
//! # Role
//!
//! A pure graph utility carrying no domain type: it consumes the predecessor
//! lists a structured-CFG builder assembles with [`crate::graph::cfg::CfgGraph`] and
//! answers [`DomTree::idom`] / [`DomTree::dominates`]. A consumer builds a
//! function's CFG that way and uses the tree to decide when one control point
//! dominates — and so can cover — another.
//!
//! # Method
//!
//! Cooper–Harvey–Kennedy ("A Simple, Fast Dominance Algorithm"): iterate the
//! immediate-dominator array over reverse-postorder until it settles. Simple
//! and correct at the block counts a single procedure body produces — no
//! Lengauer–Tarjan is needed.
//!
//! # Invariants
//!
//! The entry block has no immediate dominator, so [`DomTree::idom`] returns
//! `None` for it. A block not reachable from entry likewise has `idom == None`,
//! is reported unreachable by [`DomTree::reachable`], and is dominated by
//! nothing but itself.
//!
//! Predecessor ids are `< preds.len()` —
//! [`CfgGraph`](crate::graph::cfg::CfgGraph) validates every id as it enters a
//! predecessor list — and an adjacency assembled some other way is read the
//! same way regardless: an id outside the graph names no block, so it
//! contributes no dominator and no query indexes out of range.

use crate::error::defaults;

/// A control-flow-graph block id — a newtype over the dense node index a
/// [`CfgGraph`](crate::graph::cfg::CfgGraph) mints, so a block id can never be
/// confused with any other bare integer id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub u32);

impl BlockId {
    /// The dense index this id addresses.
    pub fn index(self) -> usize {
        self.0 as usize
    }

    /// The dense index this id addresses.
    fn ix(self) -> usize {
        self.index()
    }
}

/// An immediate-dominator tree: `idom[b]` is `b`'s immediate dominator, or
/// `None` for the entry and for any block unreachable from it.
///
/// The tree is materialised in both directions. `idom` answers "who dominates
/// me"; [`children`](DomTree::children), [`preorder`](DomTree::preorder) and
/// [`depth`](DomTree::depth) answer "whom do I dominate", which is the shape a
/// fact propagated *downward* needs and which climbing the idom chain once per
/// query cannot give cheaply.
pub struct DomTree {
    /// Immediate dominator per block; `None` = entry or unreachable.
    idom: Vec<Option<u32>>,
    /// Whether each block is reachable from the entry.
    reachable: Vec<bool>,
    /// The downward edge: `children[b]` are the blocks whose immediate
    /// dominator is `b`, in ascending index order.
    children: Vec<Vec<BlockId>>,
    /// Every reachable block, each visited after its immediate dominator.
    preorder: Vec<BlockId>,
    /// Distance from the entry in the tree; 0 for the entry and for any
    /// unreachable block.
    depth: Vec<u32>,
    /// The root, or `None` when the graph is empty or the entry names no block.
    entry: Option<BlockId>,
}

/// The "no dominator computed yet" sentinel used inside the fixpoint — a
/// value no real block index can take.
const UNDEF: usize = defaults::NO_IDOM;

impl DomTree {
    /// Build the dominator tree of the CFG given by its predecessor
    /// adjacency (`preds[b]` = the blocks whose control flows into `b`) and
    /// its `entry` block. Blocks unreachable from `entry` are left without an
    /// immediate dominator.
    pub fn from_preds(preds: &[Vec<usize>], entry: BlockId) -> DomTree {
        let n = preds.len();
        let entry = entry.ix();
        if n == 0 || entry >= n {
            return DomTree {
                idom: vec![None; n],
                reachable: vec![false; n],
                children: vec![Vec::new(); n],
                preorder: Vec::new(),
                depth: vec![0; n],
                entry: None,
            };
        }

        let succ = invert(preds, n);
        let (postorder, reachable) = postorder_from(entry, &succ, n);

        // Postorder index per block (entry ends up with the largest, since
        // the root is popped last); unreachable blocks keep `UNDEF`.
        let mut po = vec![UNDEF; n];
        for (i, &b) in postorder.iter().enumerate() {
            po[b] = i;
        }

        // Reverse postorder drives the fixpoint; entry leads it.
        let rpo: Vec<usize> = postorder.iter().rev().copied().collect();

        let mut idom = vec![UNDEF; n];
        idom[entry] = entry;
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &rpo {
                if b == entry {
                    continue;
                }
                let mut new_idom = UNDEF;
                for &p in &preds[b] {
                    // An id outside the graph names no block, so it carries no
                    // dominator — the same edge `invert` drops when it builds
                    // the successor adjacency. The two readings of `preds` must
                    // agree, or this loop indexes a block the reverse postorder
                    // never covered.
                    if idom.get(p).copied().unwrap_or(UNDEF) == UNDEF {
                        continue;
                    }
                    new_idom = if new_idom == UNDEF {
                        p
                    } else {
                        intersect(p, new_idom, &idom, &po)
                    };
                }
                if new_idom != UNDEF && idom[b] != new_idom {
                    idom[b] = new_idom;
                    changed = true;
                }
            }
        }

        let idom: Vec<Option<u32>> = (0..n)
            .map(|b| {
                if b == entry || idom[b] == UNDEF {
                    None
                } else {
                    Some(idom[b] as u32)
                }
            })
            .collect();

        // The downward edge, derived once. A fact propagated from a dominator to
        // everything it dominates walks this; re-deriving it per query is what
        // makes a downward pass quadratic.
        let mut children: Vec<Vec<BlockId>> = vec![Vec::new(); n];
        for (b, parent) in idom.iter().enumerate() {
            if let Some(p) = parent {
                if let Some(kids) = children.get_mut(*p as usize) {
                    kids.push(BlockId(b as u32));
                }
            }
        }

        // Preorder and depth by one iterative descent (no recursion, so a deep
        // tree cannot overflow the native stack). Children are pushed in reverse
        // so they are visited in ascending index order — the traversal is part
        // of the answer, and a compiler analysis must be reproducible.
        let root = BlockId(entry as u32);
        let mut preorder = Vec::with_capacity(n);
        let mut depth = vec![0u32; n];
        let mut stack = vec![root];
        while let Some(b) = stack.pop() {
            preorder.push(b);
            let d = depth.get(b.ix()).copied().unwrap_or(0);
            if let Some(kids) = children.get(b.ix()) {
                for &c in kids.iter().rev() {
                    if let Some(slot) = depth.get_mut(c.ix()) {
                        *slot = d.saturating_add(1);
                    }
                    stack.push(c);
                }
            }
        }

        DomTree {
            idom,
            reachable,
            children,
            preorder,
            depth,
            entry: Some(root),
        }
    }

    /// The immediate dominator of `b`, or `None` when `b` is the entry or is
    /// unreachable from it.
    #[must_use = "dropping the answer discards the dominance fact it carries"]
    pub fn idom(&self, b: BlockId) -> Option<BlockId> {
        self.idom.get(b.ix()).copied().flatten().map(BlockId)
    }

    /// `true` when `b` is reachable from the entry block.
    pub fn reachable(&self, b: BlockId) -> bool {
        self.reachable.get(b.ix()).copied().unwrap_or(false)
    }

    /// `true` when `a` dominates `b` — every path from the entry to `b`
    /// passes through `a`. Reflexive (`a` dominates `a`). An unreachable `b`
    /// is dominated by nothing but itself.
    #[must_use = "dropping the verdict discards whether the dominance holds"]
    pub fn dominates(&self, a: BlockId, b: BlockId) -> bool {
        if a == b {
            return true;
        }
        // Walk `b`'s immediate-dominator chain toward the entry; `a` dominates
        // `b` iff it lies on that chain. The chain strictly ascends and
        // terminates at the entry (idom `None`), so the loop is bounded.
        let mut cur = b;
        while let Some(parent) = self.idom(cur) {
            cur = parent;
            if cur == a {
                return true;
            }
        }
        false
    }

    /// The number of blocks the tree was built over.
    pub fn block_count(&self) -> usize {
        self.idom.len()
    }

    /// The root — the entry block — or `None` when the tree is inert (empty
    /// graph, or an entry naming no block).
    pub fn entry(&self) -> Option<BlockId> {
        self.entry
    }

    /// The blocks whose immediate dominator is `b`, in ascending index order —
    /// the downward edge [`idom`](Self::idom) only gives upward.
    pub fn children(&self, b: BlockId) -> &[BlockId] {
        self.children.get(b.ix()).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Every reachable block, each yielded **after** its immediate dominator.
    ///
    /// The order a downward propagation runs in: a fact established at a block
    /// is known to hold at every block that follows it in this sequence and
    /// descends from it, so one pass suffices where climbing the idom chain per
    /// block costs the tree's depth each time.
    pub fn preorder(&self) -> impl Iterator<Item = BlockId> + '_ {
        self.preorder.iter().copied()
    }

    /// Distance from the entry in the tree. The entry is 0, and so is any
    /// unreachable block — it is in no tree, and 0 is the reading that claims
    /// the least about it.
    pub fn depth(&self, b: BlockId) -> u32 {
        self.depth.get(b.ix()).copied().unwrap_or(0)
    }
}

/// Invert a predecessor adjacency into a successor adjacency. An id outside
/// `0..n` names no block, so the edge it would carry is dropped — the same
/// reading every other consumer of a malformed adjacency gives it.
pub(crate) fn invert(preds: &[Vec<usize>], n: usize) -> Vec<Vec<usize>> {
    let mut succ = vec![Vec::new(); n];
    for (b, ps) in preds.iter().enumerate() {
        for &p in ps {
            if p < n {
                succ[p].push(b);
            }
        }
    }
    succ
}

/// Iterative (stack-based, so a deep graph cannot overflow the native
/// stack) postorder DFS from `entry` over `succ`. Returns the postorder
/// block sequence and the reachable-from-entry mask.
fn postorder_from(entry: usize, succ: &[Vec<usize>], n: usize) -> (Vec<usize>, Vec<bool>) {
    let mut visited = vec![false; n];
    let mut postorder = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    visited[entry] = true;
    stack.push((entry, 0));
    while let Some(&(node, cursor)) = stack.last() {
        if cursor < succ[node].len() {
            if let Some(top) = stack.last_mut() {
                top.1 = cursor + 1;
            }
            let s = succ[node][cursor];
            if !visited[s] {
                visited[s] = true;
                stack.push((s, 0));
            }
        } else {
            postorder.push(node);
            stack.pop();
        }
    }
    (postorder, visited)
}

/// Cooper–Harvey–Kennedy [`intersect`]: climb the two fingers up their
/// immediate-dominator chains until they meet, walking the one that is
/// deeper (smaller postorder index) each step. Both fingers are reachable
/// blocks with defined idom chains ending at the entry, so this terminates.
fn intersect(mut f1: usize, mut f2: usize, idom: &[usize], po: &[usize]) -> usize {
    while f1 != f2 {
        while po[f1] < po[f2] {
            f1 = idom[f1];
        }
        while po[f2] < po[f1] {
            f2 = idom[f2];
        }
    }
    f1
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn b(i: u32) -> BlockId {
        BlockId(i)
    }

    #[test]
    fn test_dominates_straight_line_chain_each_predecessor_dominates() {
        // 0 → 1 → 2. Every earlier block dominates every later one.
        let preds = vec![vec![], vec![0], vec![1]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(dom.idom(b(0)), None, "entry has no immediate dominator");
        assert_eq!(dom.idom(b(1)), Some(b(0)));
        assert_eq!(dom.idom(b(2)), Some(b(1)));
        assert!(dom.dominates(b(0), b(2)));
        assert!(dom.dominates(b(1), b(2)));
        assert!(dom.dominates(b(2), b(2)), "dominance is reflexive");
        assert!(
            !dom.dominates(b(2), b(0)),
            "a later block never dominates an earlier one"
        );
    }

    #[test]
    fn test_dominates_diamond_merge_dominated_by_head_not_arms() {
        // 0 → {1, 2} → 3. The merge is dominated by the head, never by a
        // single conditional arm.
        let preds = vec![vec![], vec![0], vec![0], vec![1, 2]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(dom.idom(b(1)), Some(b(0)));
        assert_eq!(dom.idom(b(2)), Some(b(0)));
        assert_eq!(dom.idom(b(3)), Some(b(0)), "the merge's idom is the head");
        assert!(dom.dominates(b(0), b(3)));
        assert!(
            !dom.dominates(b(1), b(3)),
            "an arm does not dominate the merge"
        );
        assert!(!dom.dominates(b(2), b(3)));
    }

    #[test]
    fn test_dominates_loop_header_dominates_body_and_exit() {
        // 0 → 1 → 2 → 1 (back edge); 1 → 3 (exit). The header dominates the
        // body and the exit; the body dominates neither the header nor the
        // exit (the loop may run zero times).
        let preds = vec![vec![], vec![0, 2], vec![1], vec![1]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(dom.idom(b(1)), Some(b(0)));
        assert_eq!(dom.idom(b(2)), Some(b(1)));
        assert_eq!(dom.idom(b(3)), Some(b(1)));
        assert!(dom.dominates(b(1), b(2)), "the header dominates the body");
        assert!(dom.dominates(b(1), b(3)), "the header dominates the exit");
        assert!(
            !dom.dominates(b(2), b(3)),
            "the body does not dominate the exit"
        );
        assert!(
            !dom.dominates(b(2), b(1)),
            "the body does not dominate the header"
        );
    }

    #[test]
    fn test_reachable_flags_unreachable_block_and_leaves_it_without_idom() {
        // 0 → 1; block 2 has no predecessors and is not the entry, so it is
        // unreachable. It gets no idom and dominates nothing.
        let preds = vec![vec![], vec![0], vec![]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert!(dom.reachable(b(0)));
        assert!(dom.reachable(b(1)));
        assert!(
            !dom.reachable(b(2)),
            "a no-predecessor non-entry block is unreachable"
        );
        assert_eq!(dom.idom(b(2)), None);
        assert!(
            !dom.dominates(b(0), b(2)),
            "the entry does not reach an unreachable block"
        );
    }

    #[test]
    fn test_from_preds_out_of_range_predecessor_contributes_nothing_instead_of_panicking() {
        // `invert` already drops an id outside the graph when it transposes, so
        // the fixpoint must drop it too: it runs over the reverse postorder that
        // transpose produced, and reading `preds` more literally than `invert`
        // did indexes the `idom` array past its end. Block 1 is in the RPO, so
        // the bogus predecessor is genuinely visited.
        let preds = vec![vec![], vec![0, 99]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(
            dom.idom(b(1)),
            Some(b(0)),
            "the in-range predecessor still decides the immediate dominator"
        );
        assert!(dom.reachable(b(1)));
        assert!(dom.dominates(b(0), b(1)));
    }

    #[test]
    fn test_from_preds_empty_graph_is_inert() {
        let dom = DomTree::from_preds(&[], b(0));
        assert!(!dom.reachable(b(0)), "there is no block to reach");
        assert_eq!(dom.idom(b(0)), None);
        assert_eq!(dom.entry(), None);
        assert_eq!(dom.block_count(), 0);
        assert_eq!(dom.preorder().count(), 0);
        assert!(dom.children(b(0)).is_empty());
        assert_eq!(dom.depth(b(0)), 0);
    }

    #[test]
    fn test_children_invert_the_immediate_dominator_edge() {
        // 0 → {1, 2} → 3: the head immediately dominates all three.
        let preds = vec![vec![], vec![0], vec![0], vec![1, 2]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(dom.children(b(0)), &[b(1), b(2), b(3)]);
        assert!(dom.children(b(1)).is_empty());
        for &child in dom.children(b(0)) {
            assert_eq!(dom.idom(child), Some(b(0)), "children invert idom exactly");
        }
    }

    #[test]
    fn test_preorder_yields_every_reachable_block_after_its_dominator() {
        // 0 → 1 → 2 → 3 with 1 → 3: block 4 is unreachable and absent.
        let preds = vec![vec![], vec![0], vec![1], vec![2, 1], vec![]];
        let dom = DomTree::from_preds(&preds, b(0));
        let order: Vec<BlockId> = dom.preorder().collect();
        assert_eq!(order.len(), 4, "the unreachable block is not in the tree");
        let position = |x: BlockId| {
            order
                .iter()
                .position(|&o| o == x)
                .expect("a reachable block appears in the preorder")
        };
        let mut checked = 0;
        for &block in &order {
            if let Some(parent) = dom.idom(block) {
                assert!(
                    position(parent) < position(block),
                    "{block:?} precedes its dominator {parent:?}"
                );
                checked += 1;
            }
        }
        assert!(checked > 0, "the order relates at least one pair");
        assert_eq!(order[0], b(0), "the entry leads");
    }

    #[test]
    fn test_depth_counts_tree_edges_and_reads_zero_for_an_unreachable_block() {
        let preds = vec![vec![], vec![0], vec![1], vec![]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(dom.depth(b(0)), 0);
        assert_eq!(dom.depth(b(1)), 1);
        assert_eq!(dom.depth(b(2)), 2);
        assert_eq!(dom.depth(b(3)), 0, "an unreachable block is in no tree");
        assert_eq!(dom.depth(b(99)), 0, "so is a block that does not exist");
    }

    #[test]
    fn test_preorder_of_a_deep_chain_does_not_overflow_the_stack() {
        const N: usize = 5000;
        let mut preds = vec![vec![]; N];
        for (i, p) in preds.iter_mut().enumerate().skip(1) {
            *p = vec![i - 1];
        }
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(dom.preorder().count(), N);
        assert_eq!(dom.depth(b((N - 1) as u32)), (N - 1) as u32);
    }

    #[test]
    fn test_from_preds_irreducible_two_entry_loop_dominated_only_by_entry() {
        // 0 → {1, 2}; 1 ↔ 2. The loop {1, 2} has two entries (both from 0),
        // so it is irreducible: neither of its blocks dominates the other,
        // and the entry is the sole dominator of each.
        //   preds: 1 ← {0, 2}, 2 ← {0, 1}
        let preds = vec![vec![], vec![0, 2], vec![0, 1]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(
            dom.idom(b(1)),
            Some(b(0)),
            "block 1's only dominator is entry"
        );
        assert_eq!(
            dom.idom(b(2)),
            Some(b(0)),
            "block 2's only dominator is entry"
        );
        assert!(
            !dom.dominates(b(1), b(2)),
            "the 0 → 2 path reaches 2 without 1"
        );
        assert!(
            !dom.dominates(b(2), b(1)),
            "the 0 → 1 path reaches 1 without 2"
        );
        assert!(dom.dominates(b(0), b(1)));
        assert!(dom.dominates(b(0), b(2)));
    }

    #[test]
    fn test_from_preds_nested_back_edges_converge_over_multiple_rounds() {
        // Two nested loops whose back edges feed predecessors that are only
        // resolved on a later fixpoint sweep, so the Cooper–Harvey–Kennedy
        // iteration must run more than one round before it settles.
        //   0 → 1 → 2 → 3 → 4 → 5, back edges 4 → 1 and 5 → 2.
        //   preds: 1 ← {0, 4}, 2 ← {1, 5}, 3 ← {2}, 4 ← {3}, 5 ← {4}
        let preds = vec![vec![], vec![0, 4], vec![1, 5], vec![2], vec![3], vec![4]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(dom.idom(b(1)), Some(b(0)));
        assert_eq!(dom.idom(b(2)), Some(b(1)));
        assert_eq!(dom.idom(b(3)), Some(b(2)));
        assert_eq!(dom.idom(b(4)), Some(b(3)));
        assert_eq!(dom.idom(b(5)), Some(b(4)));
        assert!(
            dom.dominates(b(1), b(5)),
            "the outer header dominates the tail"
        );
        assert!(
            dom.dominates(b(2), b(5)),
            "the inner header dominates the tail"
        );
    }

    #[test]
    fn test_from_preds_deep_chain_postorder_does_not_overflow() {
        // A straight-line chain of many blocks: the postorder DFS is
        // iterative, so a depth that would blow a recursive stack is fine.
        const N: usize = 5000;
        let mut preds = vec![vec![]; N];
        for (i, p) in preds.iter_mut().enumerate().skip(1) {
            *p = vec![i - 1];
        }
        let dom = DomTree::from_preds(&preds, b(0));
        assert!(dom.reachable(b((N - 1) as u32)), "the tail is reachable");
        assert_eq!(dom.idom(b((N - 1) as u32)), Some(b((N - 2) as u32)));
        assert!(
            dom.dominates(b(0), b((N - 1) as u32)),
            "the entry dominates the whole chain"
        );
        assert!(
            dom.dominates(b((N / 2) as u32), b((N - 1) as u32)),
            "a midpoint dominates every later block"
        );
    }

    /// Invert a successor adjacency into a predecessor adjacency — the shape
    /// [`DomTree::from_preds`] consumes.
    fn preds_of(succ: &[Vec<usize>]) -> Vec<Vec<usize>> {
        let n = succ.len();
        let mut preds = vec![Vec::new(); n];
        for (s, outs) in succ.iter().enumerate() {
            for &t in outs {
                preds[t].push(s);
            }
        }
        preds
    }

    /// The set of nodes reachable from `entry` while avoiding `blocked` (an
    /// avoided entry yields the empty set). The independent reference the
    /// dominance oracle is built on: `a` dominates `b` exactly when deleting
    /// `a` disconnects `b` from the entry.
    fn reachable_avoiding(entry: usize, blocked: usize, succ: &[Vec<usize>]) -> HashSet<usize> {
        let mut seen = HashSet::new();
        if entry == blocked {
            return seen;
        }
        let mut stack = vec![entry];
        while let Some(n) = stack.pop() {
            if !seen.insert(n) {
                continue;
            }
            for &s in &succ[n] {
                if s != blocked {
                    stack.push(s);
                }
            }
        }
        seen
    }

    /// Enumerate every directed graph on `N` nodes (each of the `N²` possible
    /// edges present or absent) and yield its successor adjacency.
    fn all_digraphs<const N: usize>() -> impl Iterator<Item = Vec<Vec<usize>>> {
        let edges: Vec<(usize, usize)> = (0..N).flat_map(|i| (0..N).map(move |j| (i, j))).collect();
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

    /// Cross-check [`DomTree::dominates`] against the delete-a-node oracle
    /// over every digraph on `N` nodes rooted at 0.
    fn check_dominance_against_oracle<const N: usize>() {
        for succ in all_digraphs::<N>() {
            let preds = preds_of(&succ);
            let dom = DomTree::from_preds(&preds, b(0));
            let reachable_all = reachable_avoiding(0, N, &succ); // N is never blocked
            for a in 0..N {
                for target in 0..N {
                    let got = dom.dominates(b(a as u32), b(target as u32));
                    let oracle = if a == target {
                        true
                    } else if !reachable_all.contains(&target) {
                        false
                    } else {
                        // `a` dominates `target` iff removing `a` cuts every
                        // path from the entry to `target`.
                        !reachable_avoiding(0, a, &succ).contains(&target)
                    };
                    assert_eq!(
                        got, oracle,
                        "dominates({a}, {target}) mismatch for succ={succ:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn prop_dominates_matches_delete_node_oracle_three_nodes() {
        check_dominance_against_oracle::<3>();
    }

    #[test]
    fn prop_dominates_matches_delete_node_oracle_four_nodes() {
        check_dominance_against_oracle::<4>();
    }

    #[test]
    fn test_from_preds_entry_naming_no_block_is_inert() {
        // The entry index is a caller's number; an out-of-range one must answer
        // "no tree" rather than index the visited mask past its end.
        let preds = vec![vec![], vec![0]];
        let dom = DomTree::from_preds(&preds, b(7));
        assert_eq!(dom.entry(), None);
        assert_eq!(dom.block_count(), 2, "the blocks are still counted");
        assert_eq!(dom.preorder().count(), 0);
        assert!(!dom.reachable(b(0)));
        assert_eq!(dom.idom(b(1)), None);
    }

    #[test]
    fn test_dominance_queries_about_blocks_that_do_not_exist_answer_no() {
        let preds = vec![vec![], vec![0]];
        let dom = DomTree::from_preds(&preds, b(0));
        let ghost = b(40);
        assert!(!dom.dominates(ghost, b(1)));
        assert!(!dom.dominates(b(0), ghost));
        assert_eq!(dom.idom(ghost), None);
        assert!(dom.children(ghost).is_empty());
    }

    #[test]
    fn test_entry_with_a_self_loop_keeps_no_immediate_dominator() {
        // The fixpoint skips the entry, but the published answer must also clear
        // it: a self-loop feeds the entry its own id as a predecessor.
        let preds = vec![vec![0], vec![0]];
        let dom = DomTree::from_preds(&preds, b(0));
        assert_eq!(dom.idom(b(0)), None, "the entry is not dominated by itself");
        assert_eq!(dom.idom(b(1)), Some(b(0)));
        assert!(dom.dominates(b(0), b(0)));
    }

    #[test]
    fn test_an_unreachable_cycle_gets_no_dominator_and_is_absent_from_the_preorder() {
        let preds = vec![vec![], vec![2], vec![1]];
        let dom = DomTree::from_preds(&preds, b(0));
        for block in [b(1), b(2)] {
            assert!(
                !dom.reachable(block),
                "{block:?} has no path from the entry"
            );
            assert_eq!(dom.idom(block), None);
            assert_eq!(dom.depth(block), 0);
        }
        assert_eq!(dom.preorder().collect::<Vec<_>>(), vec![b(0)]);
    }

    /// Over every digraph on four blocks: the preorder is exactly the reachable
    /// set, every reachable non-entry block is listed once under its immediate
    /// dominator, and its depth is one more than that dominator's.
    #[test]
    fn prop_children_and_depth_invert_the_immediate_dominator_on_every_four_node_digraph() {
        const N: usize = 4;
        for succ in all_digraphs::<N>() {
            let preds = preds_of(&succ);
            let dom = DomTree::from_preds(&preds, b(0));
            let reachable: Vec<BlockId> = (0..N)
                .map(|i| b(i as u32))
                .filter(|&x| dom.reachable(x))
                .collect();
            assert_eq!(
                dom.preorder().count(),
                reachable.len(),
                "the preorder is the reachable set in {succ:?}"
            );
            let child_total: usize = (0..N).map(|i| dom.children(b(i as u32)).len()).sum();
            // The entry is reachable in every graph, so the tree has one edge
            // fewer than it has blocks.
            assert_eq!(
                child_total,
                reachable.len() - 1,
                "one child edge per non-entry block in {succ:?}"
            );
            for &x in &reachable {
                match dom.idom(x) {
                    None => assert_eq!(x, b(0), "only the entry lacks an idom in {succ:?}"),
                    Some(parent) => {
                        let holders = dom.children(parent).iter().filter(|&&c| c == x).count();
                        assert_eq!(holders, 1, "{x:?} listed under {parent:?} in {succ:?}");
                        assert_eq!(
                            dom.depth(x),
                            dom.depth(parent) + 1,
                            "depth of {x:?} in {succ:?}"
                        );
                    }
                }
            }
        }
    }
}
