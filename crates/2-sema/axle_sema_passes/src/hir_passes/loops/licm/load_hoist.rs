//! Load-hoistability predicates for LICM invariance analysis.
//!
//! Split out of `invariance` so the trap-safety decision — "does this
//! read-only subtree hold a load that can abort or segfault if speculated
//! ahead of a possibly-zero-trip loop?" — reads as one focused unit,
//! distinct from the invariance walk that consumes it.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// `true` when `e`'s subtree holds a load that can trap on an invalid
/// address — an `Index` (out-of-bounds bounds-check abort) or a `Deref`
/// (null / dangling raw pointer). Recursive over the whole read-only tree
/// so a trapping load buried under a field access or a cast
/// (`arr[k].scale`, `(*p) as f64`) is caught too. Field / cast / length /
/// arithmetic reads over an already-valid receiver do not trap and stay
/// hoistable.
pub(super) fn contains_trapping_load(e: &HirExpr) -> bool {
    struct Finder {
        found: bool,
    }
    impl HirVisit for Finder {
        fn visit_expr(&mut self, e: &HirExpr) {
            if self.found {
                return;
            }
            if matches!(e.kind, HirExprKind::Index(_) | HirExprKind::Deref(_)) {
                self.found = true;
                return;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut f = Finder { found: false };
    f.visit_expr(e);
    f.found
}

/// `true` when `e` is more than a bare leaf. A `let x = y` or `let x = 3`
/// costs nothing to keep in the loop, and hoisting it only churns the HIR.
pub(super) fn computes_something(e: &HirExpr) -> bool {
    match e.trivial_leaf_children() {
        // An arithmetic node: it computes iff it has operands.
        Some(children) => !children.is_empty(),
        // Outside the arithmetic whitelist — a load, a cast. It computes.
        None => true,
    }
}
