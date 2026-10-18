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

/// Whether `block` allocates into the arena an object whose teardown the
/// rewind has to run — an `ArenaAlloc` carrying a stamped `finalizer`.
///
/// The gate for the watermark pair codegen brackets an arena scope with, and a
/// strictly narrower question than [`block_contains_arena_alloc`] —
/// [`crate::HirFunction::uses_arena_finalizers`] carries the argument for
/// keeping the two apart.
pub fn block_registers_arena_finalizer(block: &HirBlock) -> bool {
    #[derive(Default)]
    struct Detector {
        found: bool,
    }
    impl HirVisit for Detector {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if matches!(&expr.kind, HirExprKind::ArenaAlloc(a) if a.finalizer.is_some()) {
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::{
        ArenaId, HirAllocStrategy, HirArenaAllocation, HirNodeId, HirStmt, HirStmtKind, HirType,
        TypeId,
    };

    fn arena_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: TypeId::new(0),
                args: vec![],
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: None,
                ctor_fid: None,
            }),
        )
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    #[test]
    fn test_empty_block_has_no_arena_alloc() {
        let block = HirBlock::new(vec![], Span::dummy());
        assert!(!block_contains_arena_alloc(&block));
    }

    #[test]
    fn test_top_level_arena_alloc_is_found() {
        let block = HirBlock::new(vec![expr_stmt(arena_expr())], Span::dummy());
        assert!(block_contains_arena_alloc(&block));
    }

    #[test]
    fn test_arena_alloc_nested_in_inner_block_is_found() {
        let inner = HirBlock::new(vec![expr_stmt(arena_expr())], Span::dummy());
        let outer = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Block(inner), Span::dummy())],
            Span::dummy(),
        );
        assert!(block_contains_arena_alloc(&outer));
    }
}
