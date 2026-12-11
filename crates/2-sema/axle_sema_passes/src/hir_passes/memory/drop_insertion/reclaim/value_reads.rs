//! Whether a stored value reads the local it is about to overwrite.
//!
//! Entry: the value of a `s = V` store. Exit: the answer that decides whether
//! the displaced buffer may be released before the store or only after it.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// `true` when `value` reads local `id` anywhere inside it.
///
/// A store whose value reads the local it overwrites cannot release the old
/// buffer first: `out = grow(out, used, cap)` would copy `used` bytes out of
/// storage that is already gone. The release then follows the store, from a
/// snapshot of the old pointer (`Walker::reclaim_reassigned_local`).
pub(super) fn value_reads_local(value: &HirExpr, id: LocalId) -> bool {
    struct Reads {
        id: LocalId,
        found: bool,
    }
    impl HirVisit for Reads {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(&e.kind, HirExprKind::Local(read) if *read == self.id) {
                self.found = true;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut r = Reads { id, found: false };
    r.visit_expr(value);
    r.found
}
