//! Post-dominance — "does `a` always run after `b`?", the question a cleanup or
//! a release placement is actually about.
//!
//! # Role
//!
//! Dominance says what has already happened.
//!
//! Its dual says what is still guaranteed to happen: `a` post-dominates `b`
//! when every path from `b` to an exit passes through `a`.
//!
//! A caller placing an obligation (a drop, a finalisation, a postcondition
//! check) needs the second, and computing it as dominance on the reversed graph
//! is where the subtlety is — a function has several exits, and dominance needs
//! one root.
//!
//! # One virtual exit behind however many real ones
//!
//! [`PostDomTree::from_preds`] reverses the edges and roots the tree at a
//! single synthetic block that every declared exit flows from.
//!
//! That block is not in the caller's numbering and never surfaces:
//! [`ipdom`](PostDomTree::ipdom) returns `None` rather than naming it, so
//! "nothing real always runs after me" and "the function ends" read the same,
//! which is what they mean.
//!
//! # A function with no reachable exit is inert, and says so
//!
//! An infinite loop, or a body whose exits were never recorded, has nothing
//! that always runs after anything.
//!
//! The tree is then empty and
//! [`post_dominates`](PostDomTree::post_dominates) answers `false` for every
//! pair but the reflexive one — the conservative reading, since a caller that
//! places an obligation on the strength of a post-dominance it does not have
//! would be placing it on a path that never runs.

use crate::graph::dominators::{invert, BlockId, DomTree};

/// The immediate-post-dominator tree of a graph, over the caller's own block
/// numbering.
pub struct PostDomTree {
    inner: DomTree,
    /// The index of the synthetic exit — one past the caller's last real block,
    /// so no real id can collide with it.
    virtual_exit: usize,
}

impl PostDomTree {
    /// Build the post-dominator tree of the graph given by its predecessor
    /// adjacency and its `exits` (the blocks control leaves the function from).
    ///
    /// An exit id outside the graph names no block and is dropped, exactly as a
    /// predecessor id outside the graph is.
    pub fn from_preds(preds: &[Vec<usize>], exits: &[BlockId]) -> PostDomTree {
        let n = preds.len();
        let succ = invert(preds, n);
        // In the reversed graph a block's predecessors are its successors, and
        // the synthetic exit feeds every real one.
        let mut reversed: Vec<Vec<usize>> = succ;
        reversed.push(Vec::new());
        for e in exits {
            let ix = e.index();
            if ix < n {
                if let Some(list) = reversed.get_mut(ix) {
                    list.push(n);
                }
            }
        }
        let root = BlockId(u32::try_from(n).unwrap_or(u32::MAX));
        PostDomTree {
            inner: DomTree::from_preds(&reversed, root),
            virtual_exit: n,
        }
    }

    /// The immediate post-dominator of `b` — the first block that always runs
    /// after it — or `None` when nothing does (the function ends, or no exit is
    /// reachable from `b`).
    pub fn ipdom(&self, b: BlockId) -> Option<BlockId> {
        if b.index() >= self.virtual_exit {
            return None;
        }
        self.inner.idom(b).filter(|p| p.index() < self.virtual_exit)
    }

    /// `true` when every path from `b` to an exit passes through `a`. Reflexive.
    #[must_use = "dropping the verdict discards whether the post-dominance holds"]
    pub fn post_dominates(&self, a: BlockId, b: BlockId) -> bool {
        if a.index() >= self.virtual_exit || b.index() >= self.virtual_exit {
            return false;
        }
        self.inner.dominates(a, b)
    }

    /// `true` when some exit is reachable from `b`. A block for which this is
    /// `false` runs forever or ends the process, and nothing post-dominates it.
    #[must_use = "dropping the verdict discards whether an exit is reachable"]
    pub fn reaches_an_exit(&self, b: BlockId) -> bool {
        b.index() < self.virtual_exit && self.inner.reachable(b)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn b(i: u32) -> BlockId {
        BlockId(i)
    }

    #[test]
    fn test_the_merge_post_dominates_both_arms_of_a_diamond() {
        // 0 → {1, 2} → 3, exiting at 3.
        let preds = vec![vec![], vec![0], vec![0], vec![1, 2]];
        let pd = PostDomTree::from_preds(&preds, &[b(3)]);
        assert!(pd.post_dominates(b(3), b(0)));
        assert!(pd.post_dominates(b(3), b(1)));
        assert!(pd.post_dominates(b(3), b(2)));
        assert!(!pd.post_dominates(b(1), b(0)), "an arm is not always taken");
        assert!(pd.post_dominates(b(1), b(1)), "post-dominance is reflexive");
        assert_eq!(pd.ipdom(b(1)), Some(b(3)));
        assert_eq!(pd.ipdom(b(3)), None, "nothing real runs after the exit");
    }

    #[test]
    fn test_with_two_exits_only_what_is_on_both_paths_post_dominates() {
        // 0 → {1, 2}; both 1 and 2 leave. Nothing but a block itself post-
        // dominates it, because the synthetic exit is where the paths rejoin.
        let preds = vec![vec![], vec![0], vec![0]];
        let pd = PostDomTree::from_preds(&preds, &[b(1), b(2)]);
        assert!(!pd.post_dominates(b(1), b(0)));
        assert!(!pd.post_dominates(b(2), b(0)));
        assert_eq!(
            pd.ipdom(b(0)),
            None,
            "the two exits share no real successor"
        );
        assert!(pd.reaches_an_exit(b(0)));
    }

    #[test]
    fn test_a_body_with_no_exit_post_dominates_nothing_but_itself() {
        // 0 → 1 → 0: an infinite loop. Placing an obligation on a post-dominance
        // here would place it on a path that never runs.
        let preds = vec![vec![1], vec![0]];
        let pd = PostDomTree::from_preds(&preds, &[]);
        assert!(!pd.post_dominates(b(0), b(1)));
        assert!(!pd.post_dominates(b(1), b(0)));
        assert!(pd.post_dominates(b(0), b(0)), "reflexivity survives");
        assert!(!pd.reaches_an_exit(b(0)));
        assert_eq!(pd.ipdom(b(0)), None);
    }

    #[test]
    fn test_an_empty_graph_is_inert() {
        let pd = PostDomTree::from_preds(&[], &[]);
        assert!(!pd.post_dominates(b(0), b(0)), "there is no block 0");
        assert_eq!(pd.ipdom(b(0)), None);
        assert!(!pd.reaches_an_exit(b(0)));
    }

    #[test]
    fn test_an_exit_naming_no_block_is_dropped_rather_than_indexed() {
        let preds = vec![vec![], vec![0]];
        let pd = PostDomTree::from_preds(&preds, &[b(1), b(42)]);
        assert!(pd.post_dominates(b(1), b(0)));
    }

    #[test]
    fn test_a_block_after_the_loop_post_dominates_the_header() {
        // 0 → 1 → 2 → 1, 1 → 3, exiting at 3. Whatever the loop does, 3 runs.
        let preds = vec![vec![], vec![0, 2], vec![1], vec![1]];
        let pd = PostDomTree::from_preds(&preds, &[b(3)]);
        assert!(pd.post_dominates(b(3), b(0)));
        assert!(pd.post_dominates(b(3), b(2)));
        assert!(
            !pd.post_dominates(b(2), b(1)),
            "the body may run zero times"
        );
    }

    /// The definition, by deletion: `a` post-dominates `b` when removing `a`
    /// leaves no path from `b` to any exit.
    fn oracle(succ: &[Vec<usize>], exits: &[usize], a: usize, b: usize) -> bool {
        if a == b {
            return true;
        }
        // `b` must reach an exit at all, or the claim is vacuous and the tree
        // reports `false`.
        if !reaches_exit(succ, exits, b, usize::MAX) {
            return false;
        }
        !reaches_exit(succ, exits, b, a)
    }

    /// `true` when an exit is reachable from `from` while avoiding `blocked`.
    fn reaches_exit(succ: &[Vec<usize>], exits: &[usize], from: usize, blocked: usize) -> bool {
        if from == blocked {
            return false;
        }
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack = vec![from];
        while let Some(n) = stack.pop() {
            if !seen.insert(n) {
                continue;
            }
            if exits.contains(&n) {
                return true;
            }
            for &s in &succ[n] {
                if s != blocked {
                    stack.push(s);
                }
            }
        }
        false
    }

    /// Every digraph on `N` blocks, checked against the deletion oracle with the
    /// given blocks as the exits.
    fn check_post_dominance_against_oracle<const N: usize>(exits: &[usize]) {
        let edges: Vec<(usize, usize)> = (0..N).flat_map(|i| (0..N).map(move |j| (i, j))).collect();
        let exit_ids: Vec<BlockId> = exits.iter().map(|&e| b(e as u32)).collect();
        let mut positives = 0;
        let mut pairs = 0;
        for mask in 0u32..(1 << edges.len()) {
            let mut succ = vec![Vec::new(); N];
            let mut preds = vec![Vec::new(); N];
            for (k, &(i, j)) in edges.iter().enumerate() {
                if mask & (1 << k) != 0 {
                    succ[i].push(j);
                    preds[j].push(i);
                }
            }
            let pd = PostDomTree::from_preds(&preds, &exit_ids);
            for a in 0..N {
                for target in 0..N {
                    let got = pd.post_dominates(b(a as u32), b(target as u32));
                    let want = oracle(&succ, exits, a, target);
                    assert_eq!(got, want, "post_dominates({a}, {target}) for succ={succ:?}");
                    pairs += 1;
                    if got && a != target {
                        positives += 1;
                    }
                }
            }
        }
        assert!(pairs > 0, "the sweep checked at least one pair");
        assert!(
            positives > 0,
            "at least one non-reflexive post-dominance was found, so the two \
             sides are not agreeing on nothing"
        );
    }

    #[test]
    fn prop_post_dominance_matches_the_delete_a_block_oracle_three_nodes() {
        check_post_dominance_against_oracle::<3>(&[2]);
    }

    #[test]
    fn prop_post_dominance_matches_the_delete_a_block_oracle_four_nodes() {
        check_post_dominance_against_oracle::<4>(&[3]);
    }

    #[test]
    fn prop_post_dominance_matches_the_delete_a_block_oracle_four_nodes_two_exits() {
        check_post_dominance_against_oracle::<4>(&[0, 3]);
    }

    /// A loop that can leave, beside the exit it leaves through: block 0 always
    /// reaches the exit 2, and block 1 always goes back through 0 first.
    #[test]
    fn test_a_loop_with_an_exit_post_dominates_along_its_own_chain() {
        let preds = vec![vec![1], vec![0], vec![0]];
        let pd = PostDomTree::from_preds(&preds, &[b(2)]);
        assert_eq!(pd.ipdom(b(0)), Some(b(2)));
        assert_eq!(pd.ipdom(b(1)), Some(b(0)));
        assert_eq!(pd.ipdom(b(2)), None);
    }

    /// A loop that never leaves, next to an exit it cannot reach: nothing in the
    /// loop reaches an exit, so nothing post-dominates it.
    #[test]
    fn test_a_loop_that_never_exits_is_not_post_dominated_by_an_unrelated_exit() {
        let preds = vec![vec![1], vec![0], vec![]];
        let pd = PostDomTree::from_preds(&preds, &[b(2)]);
        assert!(!pd.reaches_an_exit(b(0)));
        assert!(!pd.reaches_an_exit(b(1)));
        assert!(pd.reaches_an_exit(b(2)));
        assert!(!pd.post_dominates(b(2), b(0)));
    }

    /// An exit that is also the entry is post-dominated only by itself, and
    /// nothing real runs after it.
    #[test]
    fn test_an_entry_that_is_also_the_exit_post_dominates_only_itself() {
        let preds: Vec<Vec<usize>> = vec![Vec::new()];
        let pd = PostDomTree::from_preds(&preds, &[b(0)]);
        assert!(pd.post_dominates(b(0), b(0)));
        assert!(pd.reaches_an_exit(b(0)));
        assert_eq!(pd.ipdom(b(0)), None);
    }

    /// Post-dominance is about the paths that leave the block, not about how the
    /// block was entered: block 1 has no predecessor at all and still always runs
    /// into the exit 0.
    #[test]
    fn test_post_dominance_does_not_depend_on_the_block_being_reachable_from_the_entry() {
        let preds = vec![vec![1], vec![]];
        let pd = PostDomTree::from_preds(&preds, &[b(0)]);
        assert!(pd.post_dominates(b(0), b(1)));
        assert!(pd.reaches_an_exit(b(1)));
    }
}
