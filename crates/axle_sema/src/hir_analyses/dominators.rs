//! Immediate-dominator tree over a control-flow graph — the shared
//! dominance oracle a flow-sensitive sema analysis queries to prove
//! "block A always executes before block B".
//!
//! # Pipeline role
//!
//! A pure graph utility carrying no HIR type: it consumes the predecessor
//! lists a structured-CFG builder assembles with
//! [`axle_sema_kernel::cfg::CfgGraph`] and answers [`DomTree::idom`] /
//! [`DomTree::dominates`]. [`super::bounds_redundancy`] builds a function's
//! CFG that way and uses the tree to decide when one bounds check dominates
//! — and so can cover — another.
//!
//! # Method
//!
//! Cooper–Harvey–Kennedy ("A Simple, Fast Dominance Algorithm"): iterate the
//! immediate-dominator array over reverse-postorder until it settles. Simple
//! and correct at the block counts a single HIR body produces — no
//! Lengauer–Tarjan is needed.
//!
//! # Invariants
//!
//! The entry block has no immediate dominator, so [`DomTree::idom`] returns
//! `None` for it. A block not reachable from entry likewise has
//! `idom == None`, is reported unreachable by [`DomTree::reachable`], and is
//! dominated by nothing but itself. Predecessor ids must be `< preds.len()`
//! (the [`CfgGraph`](axle_sema_kernel::cfg::CfgGraph) contract), so no query
//! can index out of range.

/// A control-flow-graph block id — a newtype over the dense node index a
/// [`CfgGraph`](axle_sema_kernel::cfg::CfgGraph) mints, so a block id can
/// never be confused with any other `u32` id (CONV-016).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct BlockId(pub u32);

impl BlockId {
    /// The dense index this id addresses.
    fn ix(self) -> usize {
        self.0 as usize
    }
}

/// An immediate-dominator tree: `idom[b]` is `b`'s immediate dominator, or
/// `None` for the entry and for any block unreachable from it.
pub(crate) struct DomTree {
    /// Immediate dominator per block; `None` = entry or unreachable.
    idom: Vec<Option<u32>>,
    /// Whether each block is reachable from the entry.
    reachable: Vec<bool>,
}

/// The "no dominator computed yet" sentinel used inside the fixpoint — a
/// value no real block index can take.
const UNDEF: usize = usize::MAX;

impl DomTree {
    /// Build the dominator tree of the CFG given by its predecessor
    /// adjacency (`preds[b]` = the blocks whose control flows into `b`) and
    /// its `entry` block. Blocks unreachable from `entry` are left without an
    /// immediate dominator.
    pub(crate) fn from_preds(preds: &[Vec<usize>], entry: BlockId) -> DomTree {
        let n = preds.len();
        let entry = entry.ix();
        if n == 0 || entry >= n {
            return DomTree {
                idom: vec![None; n],
                reachable: vec![false; n],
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
                    if idom[p] == UNDEF {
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
        DomTree { idom, reachable }
    }

    /// The immediate dominator of `b`, or `None` when `b` is the entry or is
    /// unreachable from it.
    pub(crate) fn idom(&self, b: BlockId) -> Option<BlockId> {
        self.idom.get(b.ix()).copied().flatten().map(BlockId)
    }

    /// `true` when `b` is reachable from the entry block.
    pub(crate) fn reachable(&self, b: BlockId) -> bool {
        self.reachable.get(b.ix()).copied().unwrap_or(false)
    }

    /// `true` when `a` dominates `b` — every path from the entry to `b`
    /// passes through `a`. Reflexive (`a` dominates `a`). An unreachable `b`
    /// is dominated by nothing but itself.
    pub(crate) fn dominates(&self, a: BlockId, b: BlockId) -> bool {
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
}

/// Invert a predecessor adjacency into a successor adjacency.
fn invert(preds: &[Vec<usize>], n: usize) -> Vec<Vec<usize>> {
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

/// Cooper–Harvey–Kennedy `intersect`: climb the two fingers up their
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
    fn test_from_preds_empty_graph_is_inert() {
        let dom = DomTree::from_preds(&[], b(0));
        assert!(!dom.reachable(b(0)), "there is no block to reach");
        assert_eq!(dom.idom(b(0)), None);
    }
}
