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
//! **Rule 6 is redundant today, deliberately.** Rule 5 already rejects that shape:
//! `nonneg_locals` drops any local the body writes, so removing rule 6 changes no
//! emitted guard. What it buys is that the coverage argument no longer *depends* on
//! that coincidence: a future refinement admitting a written-but-provably-positive
//! local would silently un-guard an overrun here.
//! `bounds_redundancy_rebound_index.axle` pins the behaviour; `access`'s
//! `test_affine_of_rejects_a_reassigned_index_variable` pins the line.

mod access;
mod scan;
mod spine;

use std::collections::HashSet;

use axle_hir::{collect_binding_writes, HirProgram, LocalId};

use axle_sema_kernel::graph::dominators::{BlockId, DomTree};

use access::Access;
use scan::Scan;

/// Entry point — stamp `BoundsCheckPolicy::Elided` on every dominated,
/// covered index guard across the program's rewritable bodies.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_rewritable_functions_mut() {
        // The proof `index_signedness` already established and stamped — read,
        // not recomputed. Its pass runs earlier in the same schedule, so the
        // field is fresh here.
        let nonneg = &f.nonneg_locals;
        let (written_locals, written_params) = collect_binding_writes(&f.body);

        let mut scan = Scan::new_build(&written_locals, &written_params);
        scan.walk(&mut f.body);
        if scan.bailed() {
            continue;
        }

        let dom = DomTree::from_preds(scan.preds(), BlockId(0));
        let elide = compute_elide(scan.accesses(), &dom, nonneg);
        if elide.is_empty() {
            continue;
        }
        scan.begin_stamp(elide);
        scan.walk(&mut f.body);
    }
}

/// The set of access sequence numbers whose guard is redundant: each is a
/// still-`Checked`, reachable access covered by a dominating earlier access.
/// A first match settles an access.
fn compute_elide(
    accesses: &[Option<Access>],
    dom: &DomTree,
    nonneg: &HashSet<LocalId>,
) -> HashSet<usize> {
    let mut elide = HashSet::new();
    for (a_seq, a) in accesses.iter().enumerate() {
        let Some(a) = a else { continue };
        if !a.checked || !dom.reachable(BlockId(a.node as u32)) {
            continue;
        }
        for (d_seq, d) in accesses.iter().enumerate() {
            if d_seq == a_seq {
                continue;
            }
            let Some(d) = d else { continue };
            // An elided dominator emits no predicate: there is nothing for
            // `a` to stand behind, and the stamp cannot say whether the guard
            // went because sema proved the bound or because an `unsafe`
            // waived it (rule 3).
            if !d.checked {
                continue;
            }
            if covers(d, a, nonneg) && runs_first(d, d_seq, a, a_seq, dom) {
                elide.insert(a_seq);
                break;
            }
        }
    }
    elide
}

/// `true` when `d`'s guard covers `a`'s bounds — same array base, same
/// affine variable, `d`'s offset at least `a`'s (upper bound), and `a`'s
/// index provably `>= 0` (lower bound). See the module `//!` for the full
/// derivation.
fn covers(d: &Access, a: &Access, nonneg: &HashSet<LocalId>) -> bool {
    d.base == a.base
        && d.var == a.var
        && a.off >= 0
        && d.off >= a.off
        && a.var.is_none_or(|v| nonneg.contains(&v))
}

/// `true` when `d` provably executes before `a`: earlier in the same basic
/// block (sequence order = evaluation order within a straight-line node), or
/// in a block that strictly dominates `a`'s.
fn runs_first(d: &Access, d_seq: usize, a: &Access, a_seq: usize, dom: &DomTree) -> bool {
    if d.node == a.node {
        d_seq < a_seq
    } else {
        dom.dominates(BlockId(d.node as u32), BlockId(a.node as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::access::Base;
    use super::*;

    /// An access on base local 0, index `var + off`, currently `Checked`, in
    /// the given CFG node.
    fn acc(var: Option<u32>, off: i128, node: usize) -> Access {
        Access {
            base: Base::Local(0),
            var: var.map(LocalId::new),
            off,
            checked: true,
            node,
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
}
