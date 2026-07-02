//! Boolean subtree probes — short-circuiting `HirVisit` walks that answer
//! "does this block contain shape X?". Shared so the same probe isn't
//! re-spelled per consumer.
//!
//! Lives in `axle_hir` (L1): pure HIR walks, usable by any consumer.

use crate::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use crate::{HirBlock, HirExpr, HirExprKind};

/// `true` when `block` contains at least one `ArenaAlloc` expression.
/// Short-circuits at the first hit (arena-heavy code bails immediately).
pub fn block_contains_arena_alloc(block: &HirBlock) -> bool {
    #[derive(Default)]
    struct Detector {
        found: bool,
    }
    impl HirVisit for Detector {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if matches!(expr.kind, HirExprKind::ArenaAlloc(_)) {
                self.found = true;
                return;
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut d = Detector::default();
    walk_hir_block(&mut d, block);
    d.found
}
