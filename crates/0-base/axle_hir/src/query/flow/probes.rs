//! Boolean subtree probes — short-circuiting `HirVisit` walks that answer
//! "does this block contain shape X?". Shared so the same probe isn't
//! re-spelled per consumer.
//!
//! Lives in `axle_hir` (L1): pure HIR walks, usable by any consumer.

use axle_hir_core::ids::LocalId;

use super::search::Probe;
use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::HirBlock;

/// `true` when `block` allocates into the arena: an `ArenaAlloc` object, or a
/// `new T[n]` buffer that lives in the arena ([`crate::expr::HirNewArray::lives_in_arena`]).
/// Short-circuits at the first hit (arena-heavy code bails immediately).
///
/// The buffer is asked for its verdict, not its stamped tier, so the answer is
/// the same before `alloc_routing` runs as after: `arena_usage` and the
/// `branch_outline` candidate filter both run ahead of it, and a frame that
/// bumps a buffer without its mark and rewind would never hand the bytes back.
/// The verdict covers every buffer the router sends to `ArenaBump` and, for a
/// shared holder the router keeps on its own tier, one more — an unneeded
/// rewind, which restores a cursor that never moved.
pub fn block_contains_arena_alloc(block: &HirBlock) -> bool {
    block.any_expr(|expr| {
        let bumps = matches!(expr.kind, HirExprKind::ArenaAlloc(_))
            || matches!(&expr.kind, HirExprKind::NewArray(buffer) if buffer.lives_in_arena());
        Probe::found_when(bumps)
    })
}

/// Whether `block` allocates into the arena an object whose teardown the
/// rewind has to run — an `ArenaAlloc` carrying a stamped `finalizer`.
///
/// The gate for the watermark pair codegen brackets an arena scope with, and a
/// strictly narrower question than [`block_contains_arena_alloc`] —
/// [`crate::program::HirFunction::uses_arena_finalizers`] carries the argument for
/// keeping the two apart.
pub fn block_registers_arena_finalizer(block: &HirBlock) -> bool {
    block.any_expr(|expr| {
        let has_finalizer =
            matches!(&expr.kind, HirExprKind::ArenaAlloc(a) if a.finalizer.is_some());
        Probe::found_when(has_finalizer)
    })
}

impl HirExpr {
    /// `true` when evaluating `self` runs a call anywhere inside it. A lambda
    /// body is not entered: creating a closure calls nothing.
    pub fn contains_call(&self) -> bool {
        self.any_expr(|expr| Probe::found_when(matches!(expr.kind, HirExprKind::Call(_))))
    }

    /// `true` when `self` is `local`, or reads it anywhere inside.
    ///
    /// A store *into* `local` is not a read, and neither is a capture: a closure
    /// holds its sources beside its operands. [`HirExpr::mentions_local`] counts
    /// all three.
    pub fn contains_read_of(&self, local: LocalId) -> bool {
        self.any_expr(|expr| Probe::found_when(expr.is_local(local)))
    }

    /// `true` when `self` is `self`, or reads the receiver anywhere inside.
    pub fn contains_self_read(&self) -> bool {
        self.any_expr(|expr| Probe::found_when(matches!(expr.kind, HirExprKind::SelfExpr)))
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{ArenaId, HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirAllocStrategy;

    use super::*;
    use crate::expr::HirArenaAllocation;
    use crate::stmt::{HirStmt, HirStmtKind};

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
                ctor: Default::default(),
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

    fn new_array_stmt(confinement: axle_hir_core::verdict::FrameConfinement) -> HirStmt {
        let count = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)),
        );
        expr_stmt(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::NewArray(crate::expr::HirNewArray {
                elem: HirType::I64,
                count: Box::new(count),
                strategy: HirAllocStrategy::default(),
                count_proof: Box::default(),
                data_init: Default::default(),
                supersedes: None,
                confinement,
            }),
        ))
    }

    /// A buffer bumped in the arena needs the frame's mark and rewind as much
    /// as an object does; one that escapes takes the heap and needs neither.
    #[test]
    fn test_a_buffer_living_in_the_arena_is_found() {
        let arena = HirBlock::new(
            vec![new_array_stmt(
                axle_hir_core::verdict::FrameConfinement::Confined,
            )],
            Span::dummy(),
        );
        assert!(block_contains_arena_alloc(&arena));
        let heap = HirBlock::new(
            vec![new_array_stmt(
                axle_hir_core::verdict::FrameConfinement::Escapes,
            )],
            Span::dummy(),
        );
        assert!(!block_contains_arena_alloc(&heap));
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
