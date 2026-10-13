//! Nested-loop detector — caps unroll on small-trip outer loops whose
//! body holds an inner loop (unrolling a loop already heavy with inner
//! iterations only bloats code without hiding latency).

use axle_hir::{HirBlock, HirStmt, HirStmtKind};

/// `true` when `body` contains any nested loop.
pub(super) fn contains_heavy_inner_loop(body: &HirBlock) -> bool {
    fn block(b: &HirBlock) -> bool {
        b.stmts.iter().any(stmt)
    }
    fn stmt(s: &HirStmt) -> bool {
        match &s.kind {
            HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_) => true,
            HirStmtKind::If(i) => {
                block(&i.then_block)
                    || i.else_block().map(block).unwrap_or(false)
                    || i.else_if().map(stmt).unwrap_or(false)
            }
            HirStmtKind::Block(b) => block(b),
            // Variants this detector does not descend into: a loop nested inside a
            // `TryCatch` / `Synchronized` / `Defer` body is not counted, the conservative
            // direction. Enumerated (no wildcard) so a new `HirStmtKind` forces a decision here.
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
    use axle_diagnostics::Span;
    use axle_hir::{HirElse, HirExpr, HirExprKind, HirIfStmt, HirNodeId, HirType, HirWhileStmt};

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
        // The detector deliberately does not descend into a
        // `Synchronized` body — locks the documented non-descent.
        use axle_hir::{HirSynchronizedStmt, MonitorExclusion};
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
