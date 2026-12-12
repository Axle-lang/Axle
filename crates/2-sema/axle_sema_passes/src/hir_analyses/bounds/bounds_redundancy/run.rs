//! The pass body: scans each rewritable body into accesses, then elides every
//! access whose guard a dominating, wider guard on the same array covers.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::program::HirProgram;
use axle_hir::query::BindingWrites;

use axle_sema_kernel::graph::dominators::{BlockId, DomTree};

use super::access::Access;
use super::miss::{file_access, file_whole_body, AccessCover, CoverMiss};
use super::scan::Scan;
use crate::hir_analyses::relational::{proven_nonneg_locals, NonnegPremise};

/// Entry point — stamp `BoundsCheckPolicy::Elided` on every dominated,
/// covered index guard across the program's rewritable bodies.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_rewritable_functions_mut() {
        // The lower-bound witness every other consumer reads: the literal seeds
        // with the relational proof on top.
        let nonneg = &proven_nonneg_locals(&f.body, NonnegPremise::BoundedExecution);
        let BindingWrites {
            locals: written_locals,
            params: written_params,
        } = f.body.binding_writes();

        let mut scan = Scan::new_build(&written_locals, &written_params);
        scan.walk(&mut f.body);
        if scan.bailed() {
            // The structured walk refused a shape, so no access was considered
            // and the per-access verdicts below never run. A reader asking why a
            // guard survived in this body would otherwise hear nothing from this
            // pass — the silence the journal exists to end. A body with no index
            // access at all is left unreported: nothing was ever at stake.
            if scan.saw_access() {
                file_whole_body(f.id);
            }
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
/// A first match settles an access. Every access considered files one verdict —
/// the rule that covered it, or the closest premise that stopped one.
pub(super) fn compute_elide(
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
        // The closest miss across every dominating candidate, so a refusal names
        // the premise a reader can act on rather than the first one tested.
        let mut miss: Option<CoverMiss> = None;
        for (d_seq, d) in accesses.iter().enumerate() {
            if d_seq == a_seq {
                continue;
            }
            let Some(d) = d else { continue };
            if !runs_first(d, d_seq, a, a_seq, dom) {
                continue;
            }
            // An elided dominator emits no predicate: there is nothing for
            // `a` to stand behind, and the stamp cannot say whether the guard
            // went because sema proved the bound or because an `unsafe`
            // waived it (rule 3).
            if !d.checked {
                if d.base == a.base && d.var == a.var {
                    miss = Some(keep_closest(miss, CoverMiss::DominatingGuardWasElided));
                }
                continue;
            }
            match cover_gap(d, a, nonneg) {
                None => {
                    elide.insert(a_seq);
                    break;
                }
                Some(gap) => miss = Some(keep_closest(miss, gap)),
            }
        }
        let cover = if elide.contains(&a_seq) {
            AccessCover::Elided
        } else {
            AccessCover::Kept { miss }
        };
        file_access(a.node_id, cover);
    }
    elide
}

/// Keep the closer of two misses, so the verdict reports the premise the
/// covering rule got furthest toward satisfying.
fn keep_closest(current: Option<CoverMiss>, gap: CoverMiss) -> CoverMiss {
    current.map_or(gap, |m| m.closest(gap))
}

/// The condition that stopped `d`'s guard from covering `a`'s bounds, or `None`
/// when it covers them. Same array base and affine variable, `d`'s offset at
/// least `a`'s (upper bound), and `a`'s index provably `>= 0` (lower bound). A
/// `None` return is exactly the old `covers` verdict — the reporting half is
/// split from the boolean so it cannot drift from it. See the module `//!`.
pub(super) fn cover_gap(d: &Access, a: &Access, nonneg: &HashSet<LocalId>) -> Option<CoverMiss> {
    if d.base != a.base {
        return Some(CoverMiss::DominatingGuardOnAnotherArray);
    }
    if d.var != a.var {
        return Some(CoverMiss::DominatingIndexVariableDiffers);
    }
    if a.off < 0 {
        return Some(CoverMiss::IndexOffsetNegative);
    }
    if d.off < a.off {
        return Some(CoverMiss::DominatingOffsetTooNarrow);
    }
    if a.var.is_some_and(|v| !nonneg.contains(&v)) {
        return Some(CoverMiss::IndexNotProvenNonNegative);
    }
    None
}

/// `true` when `d`'s guard covers `a`'s bounds — the boolean `cover_gap`
/// states, kept for the tests that pin the coverage rule.
#[cfg(test)]
pub(super) fn covers(d: &Access, a: &Access, nonneg: &HashSet<LocalId>) -> bool {
    cover_gap(d, a, nonneg).is_none()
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
