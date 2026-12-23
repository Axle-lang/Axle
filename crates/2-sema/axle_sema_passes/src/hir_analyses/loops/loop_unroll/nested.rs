//! Nested-loop detector — caps unroll on small-trip outer loops whose
//! body holds a heavy inner loop (unrolling a loop already heavy with inner
//! iterations only bloats code without hiding latency).
//!
//! An inner loop is heavy unless its stamped trip count is provably within
//! [`SMALL_TRIP_MAX`] and nothing heavy sits inside it. A tiny inner loop is
//! not a cost the outer unroll duplicates: the back end flattens the whole nest
//! and folds the induction values into constants, which the cap would forbid.
//! An inner loop whose count is not proven stays heavy, so a trip-count pass
//! that gave up leaves the cap exactly where it was.

use axle_common::limits::SMALL_TRIP_MAX;
use axle_hir_core::verdict::HirTripCount;

use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

/// `true` when `trip_count` proves the loop runs at most [`SMALL_TRIP_MAX`] times.
fn is_provably_small(trip_count: HirTripCount) -> bool {
    match trip_count {
        HirTripCount::Unknown => false,
        HirTripCount::AtMost(n) => i64::from(n.get()) <= SMALL_TRIP_MAX,
    }
}

/// `true` when `body` contains a nested loop that is heavy, at any depth.
pub(super) fn contains_heavy_inner_loop(body: &HirBlock) -> bool {
    fn block(b: &HirBlock) -> bool {
        b.stmts.iter().any(stmt)
    }
    fn loop_is_heavy(trip_count: HirTripCount, body: &HirBlock) -> bool {
        !is_provably_small(trip_count) || block(body)
    }
    fn stmt(s: &HirStmt) -> bool {
        match &s.kind {
            HirStmtKind::ForLoop(l) => loop_is_heavy(l.meta.trip_count, &l.body),
            HirStmtKind::ForOf(l) => loop_is_heavy(l.meta.trip_count, &l.body),
            HirStmtKind::While(l) => loop_is_heavy(l.meta.trip_count, &l.body),
            HirStmtKind::DoWhile(l) => loop_is_heavy(l.meta.trip_count, &l.body),
            HirStmtKind::If(i) => {
                block(&i.then_block)
                    || i.else_block().map(block).unwrap_or(false)
                    || i.else_if().map(stmt).unwrap_or(false)
            }
            HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => block(b),
            // Variants this detector does not descend into: a loop nested inside a
            // `TryCatch` / `Synchronized` / `Defer` body is not counted, so the outer
            // loop is not declared heavy and `Disable` is withheld — unrolling stays on.
            // Enumerated (no wildcard) so a new `HirStmtKind` forces a decision here.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => false,
        }
    }
    block(body)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::stmt::{HirElse, HirIfStmt, HirLoopMeta, HirWhileStmt};

    use super::*;

    fn empty_block() -> HirBlock {
        HirBlock::new(vec![], Span::dummy())
    }

    fn bool_lit() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn while_stmt() -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: bool_lit(),
                body: empty_block(),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        )
    }

    fn block_with(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn counted_while(count: u32, body: HirBlock) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: bool_lit(),
                body,
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta {
                    trip_count: HirTripCount::AtMost(
                        NonZeroU32::new(count).expect("test count is non-zero"),
                    ),
                    ..Default::default()
                },
            }),
            Span::dummy(),
        )
    }

    #[test]
    fn test_contains_heavy_inner_loop_small_counted_inner_is_false() {
        let inner = counted_while(SMALL_TRIP_MAX as u32, empty_block());
        assert!(!contains_heavy_inner_loop(&block_with(vec![inner])));
    }

    #[test]
    fn test_contains_heavy_inner_loop_counted_above_window_is_true() {
        let inner = counted_while(SMALL_TRIP_MAX as u32 + 1, empty_block());
        assert!(contains_heavy_inner_loop(&block_with(vec![inner])));
    }

    #[test]
    fn test_contains_heavy_inner_loop_small_inner_holding_unproven_loop_is_true() {
        let innermost = while_stmt();
        let inner = counted_while(2, block_with(vec![innermost]));
        assert!(contains_heavy_inner_loop(&block_with(vec![inner])));
    }

    #[test]
    fn test_contains_heavy_inner_loop_small_nest_of_small_loops_is_false() {
        let innermost = counted_while(3, empty_block());
        let inner = counted_while(3, block_with(vec![innermost]));
        assert!(!contains_heavy_inner_loop(&block_with(vec![inner])));
    }

    #[test]
    fn test_contains_heavy_inner_loop_direct_while_is_true() {
        assert!(contains_heavy_inner_loop(&block_with(vec![while_stmt()])));
    }

    #[test]
    fn test_contains_heavy_inner_loop_inside_if_then_is_true() {
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: block_with(vec![while_stmt()]),
                else_arm: None,
            }),
            Span::dummy(),
        );
        assert!(contains_heavy_inner_loop(&block_with(vec![if_stmt])));
    }

    #[test]
    fn test_contains_heavy_inner_loop_inside_else_if_is_true() {
        // A loop reachable only through an `else if` arm still counts.
        let nested_if = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: block_with(vec![while_stmt()]),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let outer = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(),
                then_block: empty_block(),
                else_arm: Some(HirElse::ElseIf(Box::new(nested_if))),
            }),
            Span::dummy(),
        );
        assert!(contains_heavy_inner_loop(&block_with(vec![outer])));
    }

    #[test]
    fn test_contains_heavy_inner_loop_no_loop_is_false() {
        let expr_stmt = HirStmt::new(HirStmtKind::Break, Span::dummy());
        assert!(!contains_heavy_inner_loop(&block_with(vec![expr_stmt])));
    }

    #[test]
    fn test_contains_heavy_inner_loop_inside_synchronized_is_false() {
        use axle_hir_core::verdict::MonitorExclusion;

        // The detector deliberately does not descend into a
        // `Synchronized` body — locks the documented non-descent.
        use axle_hir::stmt::HirSynchronizedStmt;
        let sync = HirStmt::new(
            HirStmtKind::Synchronized(HirSynchronizedStmt {
                lock: bool_lit(),
                body: block_with(vec![while_stmt()]),
                exclusion: MonitorExclusion::default(),
            }),
            Span::dummy(),
        );
        assert!(!contains_heavy_inner_loop(&block_with(vec![sync])));
    }
}
