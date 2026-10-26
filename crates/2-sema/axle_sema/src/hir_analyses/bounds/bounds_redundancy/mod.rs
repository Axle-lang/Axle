//! Dominance-based bounds-check redundancy elision — stamp
//! `BoundsCheckPolicy::Elided` on an `arr[i + k]` access whose guard is already
//! covered by an earlier, dominating guard on the same array base.
//!
//! # Pipeline role
//!
//! Read-only, runs after `range` / `bounds_dom`, so it only ever upgrades a
//! still-`Checked` access. Where `bounds_dom` elides a *textually identical* guard on
//! a straight-line path, this targets the monotonic-index shape a stencil / sweep
//! produces — `dst[b + 2] = src… ; a[b] ; a[b + 1]` — where the widest index's guard,
//! evaluated first, dominates and covers the narrower ones. LLVM cannot see this
//! across the runtime guards; sema, with the induction's proven non-negativity and the
//! CFG dominance, can. Codegen reads the stamped `check` at `mem/index/gep.rs` exactly
//! as for `range`.
//!
//! # The dominance + coverage rule (soundness is paramount)
//!
//! A later access `A = base[v + kA]` is elided **only** when some access
//! `D = base[v + kD]` satisfies every one of:
//!
//!   1. **Same array, provably unchanged.** `A` and `D` name the same base binding,
//!      never reassigned or address-taken in the function, so both index the same
//!      array object and the guard length is identical at both.
//!   2. **Same induction variable.** `A` and `D` share the affine index variable `v`
//!      (or both are constant-indexed).
//!   3. **`D` runs first, and `D` was itself checked.** `D` precedes `A` in the same
//!      basic block, or `D`'s block strictly dominates `A`'s — and `D` carries a guard
//!      of its own. An access already `Elided` emits no predicate, so "`D` ran" says
//!      nothing was checked; and the stamp does not record *why* a guard is gone, so
//!      an `unsafe { getUnchecked(a, v + kD) }` reads exactly like a bound sema proved.
//!      Neither is safe to inherit, so neither is.
//!   4. **`D` covers `A`'s upper bound.** `kD >= kA`, so `v + kA <= v + kD`.
//!   5. **`A`'s lower bound holds independently.** `kA >= 0` and `v` is proven `>= 0`
//!      (stamped by `index_signedness`), so `v + kA >= 0`.
//!   6. **`v` holds the same value at both.** The index variable is never reassigned
//!      or address-taken, so the `v` `D`'s guard validated is the `v` `A` indexes with.
//!
//! Then, since `D` ran with the *same* `v`, `0 <= v + kA <= v + kD < len`, so `A`'s
//! guard is redundant. The pass only ever writes `Elided`; any access it cannot prove
//! covered keeps the conservative `Checked`. Rule 6 is what makes
//! `a[v + 2]; v = 100000; a[v];` fail, checked where the access is recorded.
//!
//! **Rule 6 is redundant, deliberately.** Rule 5 already rejects that shape:
//! `nonneg_locals` drops any local the body writes, so removing rule 6 changes no
//! emitted guard. What it buys is that the coverage argument no longer *depends* on
//! that coincidence: a future refinement admitting a written-but-provably-positive
//! local would silently un-guard an overrun here.
//! `bounds_redundancy_rebound_index.axle` pins the behaviour; `access`'s
//! `test_affine_of_rejects_a_reassigned_index_variable` pins the line.
//!
//! # What it tells the journal
//!
//! Every access the walk considered files one verdict through
//! `compute_elide`: the covering rule when a dominating guard discharged it,
//! otherwise the closest condition `cover_gap` fielded — a different array, a
//! different index variable, an unchecked dominator, a negative offset, an
//! offset too narrow, or an index not proven non-negative.
//! The filing sits where the elision is decided, not in the `Stamp` walk, so a
//! function the pass applies nothing to still answers "why is this guard here".
//! A body the structured walk bailed on files one refusal of its own, since no
//! access inside it ever reached a verdict.

mod access;
mod miss;
mod run;
mod scan;
mod spine;

pub(crate) use run::run;

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir::{HirNodeId, LocalId};

    use axle_sema_kernel::graph::dominators::{BlockId, DomTree};

    use axle_hir::decision::{Blocker, Outcome};
    use axle_hir::Reason;

    use super::access::{Access, Base};
    use super::miss::CoverMiss;
    use super::run::{compute_elide, cover_gap, covers};

    /// An access on base local 0, index `var + off`, currently `Checked`, in
    /// the given CFG node.
    fn acc(var: Option<u32>, off: i128, node: usize) -> Access {
        Access {
            base: Base::Local(0),
            var: var.map(LocalId::new),
            off,
            checked: true,
            node,
            node_id: HirNodeId::new(node as u32),
        }
    }

    /// A single-node (straight-line) dominator tree: node 0 is the entry.
    fn one_block() -> DomTree {
        DomTree::from_preds(&[vec![]], BlockId(0))
    }

    /// `nonneg` set containing local 7 (the induction variable used below).
    fn nonneg_v7() -> HashSet<LocalId> {
        HashSet::from([LocalId::new(7)])
    }

    #[test]
    fn test_covers_wider_offset_with_nonneg_var_covers_narrower() {
        // `a[b+2]` covers `a[b]` when `b >= 0`: 0 <= b <= b+2 < len.
        let nonneg = nonneg_v7();
        let wide = acc(Some(7), 2, 0);
        let narrow = acc(Some(7), 0, 0);
        assert!(covers(&wide, &narrow, &nonneg));
    }

    #[test]
    fn test_covers_narrower_does_not_cover_wider() {
        // `a[b]` does NOT cover `a[b+2]`: b < len says nothing of b+2.
        let nonneg = nonneg_v7();
        let narrow = acc(Some(7), 0, 0);
        let wide = acc(Some(7), 2, 0);
        assert!(!covers(&narrow, &wide, &nonneg));
    }

    #[test]
    fn test_covers_negative_lower_offset_is_not_covered() {
        // `a[b-1]` has offset -1: b-1 may be -1 when b == 0, so its lower
        // bound is not established — never covered.
        let nonneg = nonneg_v7();
        let wide = acc(Some(7), 2, 0);
        let below = acc(Some(7), -1, 0);
        assert!(
            !covers(&wide, &below, &nonneg),
            "a negative offset breaks the lower bound"
        );
    }

    #[test]
    fn test_covers_var_not_proven_nonneg_is_not_covered() {
        // Same shape but the index variable is not in the nonneg set, so the
        // lower bound `v + kA >= 0` cannot be established.
        let empty = HashSet::new();
        let wide = acc(Some(7), 2, 0);
        let narrow = acc(Some(7), 0, 0);
        assert!(
            !covers(&wide, &narrow, &empty),
            "an unproven index has no lower bound"
        );
    }

    #[test]
    fn test_covers_different_variable_is_not_covered() {
        // `a[c]` cannot cover `a[b]` — a different induction variable.
        let nonneg = HashSet::from([LocalId::new(7), LocalId::new(8)]);
        let with_c = acc(Some(8), 5, 0);
        let with_b = acc(Some(7), 0, 0);
        assert!(!covers(&with_c, &with_b, &nonneg));
    }

    #[test]
    fn test_covers_different_base_is_not_covered() {
        // `a[b+2]` never covers `x[b]` — a different array, a different guard
        // length.
        let nonneg = nonneg_v7();
        let a_wide = acc(Some(7), 2, 0);
        let mut x_narrow = acc(Some(7), 0, 0);
        x_narrow.base = Base::Local(1);
        assert!(!covers(&a_wide, &x_narrow, &nonneg));
    }

    #[test]
    fn test_compute_elide_dominating_wide_access_elides_narrow() {
        // In one block: `a[b+2]` (seq 0) then `a[b]` (seq 1). The narrow
        // read, dominated, is elided; the wide one stays.
        let nonneg = nonneg_v7();
        let accesses = vec![Some(acc(Some(7), 2, 0)), Some(acc(Some(7), 0, 0))];
        let elide = compute_elide(&accesses, &one_block(), &nonneg);
        assert!(elide.contains(&1), "the dominated narrow access is elided");
        assert!(
            !elide.contains(&0),
            "the covering wide access keeps its guard"
        );
    }

    #[test]
    fn test_compute_elide_narrow_first_does_not_elide_the_later_wide() {
        // `a[b]` (seq 0) then `a[b+2]` (seq 1): the earlier narrow access
        // cannot cover the later wide one, so nothing is elided.
        let nonneg = nonneg_v7();
        let accesses = vec![Some(acc(Some(7), 0, 0)), Some(acc(Some(7), 2, 0))];
        let elide = compute_elide(&accesses, &one_block(), &nonneg);
        assert!(elide.is_empty(), "a narrow-first order covers nothing");
    }

    #[test]
    fn test_compute_elide_across_dominating_block_elides() {
        // Diamond 0 → {1,2} → 3. `a[b+1]` in the head (node 0), `a[b]` at the
        // merge (node 3): the head dominates the merge, so the merge read is
        // covered and elided.
        let nonneg = nonneg_v7();
        let preds = vec![vec![], vec![0], vec![0], vec![1, 2]];
        let dom = DomTree::from_preds(&preds, BlockId(0));
        let accesses = vec![Some(acc(Some(7), 1, 0)), Some(acc(Some(7), 0, 3))];
        let elide = compute_elide(&accesses, &dom, &nonneg);
        assert!(elide.contains(&1), "the dominated merge access is elided");
    }

    #[test]
    fn test_compute_elide_non_dominating_arm_does_not_elide() {
        // Diamond 0 → {1,2} → 3. `a[b+1]` in one arm (node 1) does NOT
        // dominate the other arm (node 2), so `a[b]` there keeps its guard.
        let nonneg = nonneg_v7();
        let preds = vec![vec![], vec![0], vec![0], vec![1, 2]];
        let dom = DomTree::from_preds(&preds, BlockId(0));
        let accesses = vec![Some(acc(Some(7), 1, 1)), Some(acc(Some(7), 0, 2))];
        let elide = compute_elide(&accesses, &dom, &nonneg);
        assert!(elide.is_empty(), "a sibling arm does not dominate");
    }

    #[test]
    fn test_compute_elide_already_uncovered_stays_checked() {
        // A lone access with no covering dominator is never elided.
        let nonneg = nonneg_v7();
        let accesses = vec![Some(acc(Some(7), 0, 0))];
        let elide = compute_elide(&accesses, &one_block(), &nonneg);
        assert!(elide.is_empty());
    }

    /// Each condition `cover_gap` tests is reported as its own premise, so a
    /// refusal a reader sees names what a dominating guard lacked rather than
    /// collapsing every miss into one word.
    #[test]
    fn test_cover_gap_names_each_failing_premise() {
        let nonneg = nonneg_v7();
        let empty = HashSet::new();
        assert!(matches!(
            cover_gap(&acc(Some(7), 2, 0), &acc(Some(7), 0, 0), &empty),
            Some(CoverMiss::IndexNotProvenNonNegative)
        ));
        assert!(matches!(
            cover_gap(&acc(Some(7), 0, 0), &acc(Some(7), 2, 0), &nonneg),
            Some(CoverMiss::DominatingOffsetTooNarrow)
        ));
        assert!(matches!(
            cover_gap(&acc(Some(7), 2, 0), &acc(Some(7), -1, 0), &nonneg),
            Some(CoverMiss::IndexOffsetNegative)
        ));
        let two_vars = HashSet::from([LocalId::new(7), LocalId::new(8)]);
        assert!(matches!(
            cover_gap(&acc(Some(8), 5, 0), &acc(Some(7), 0, 0), &two_vars),
            Some(CoverMiss::DominatingIndexVariableDiffers)
        ));
        let mut another = acc(Some(7), 0, 0);
        another.base = Base::Local(1);
        assert!(matches!(
            cover_gap(&acc(Some(7), 2, 0), &another, &nonneg),
            Some(CoverMiss::DominatingGuardOnAnotherArray)
        ));
        assert!(
            cover_gap(&acc(Some(7), 2, 0), &acc(Some(7), 0, 0), &nonneg).is_none(),
            "a wider dominating guard on the same array and variable covers the access"
        );
    }

    /// Every access the walk considered files one verdict — the covering rule,
    /// or the premise that stopped one. A refusal is reachable at all only
    /// because the filing sits where the elision is decided, not in the Stamp
    /// walk that runs only when something was elided.
    #[test]
    fn test_compute_elide_files_one_verdict_per_considered_access() {
        let nonneg = nonneg_v7();
        let accesses = vec![Some(acc(Some(7), 2, 0)), Some(acc(Some(7), 0, 0))];
        let r = axle_hir::decision::recorder().expect("a fresh thread is not recording");
        let elide = compute_elide(&accesses, &one_block(), &nonneg);
        let log = r.take();
        assert_eq!(elide.len(), 1, "the narrow covered access is elided");
        assert_eq!(log.len(), 2, "one verdict per considered access");
        assert!(log
            .iter()
            .any(|d| d.outcome == Outcome::Applied(Reason::DominatingGuard)));
        assert!(log
            .iter()
            .any(|d| matches!(d.outcome, Outcome::Declined(Blocker::NoUpperRelation))));
    }
}
