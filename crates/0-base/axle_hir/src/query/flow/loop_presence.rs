//! Whether a body holds a loop at all: the question a loop pass asks first, so
//! a body without one costs a walk and nothing else.

use crate::stmt::{HirBlock, HirStmt};
use crate::visitor::{walk_hir_stmt, HirVisit};

impl HirBlock {
    /// Whether some statement of `self`, at any depth, is a loop.
    pub fn holds_loop(&self) -> bool {
        let mut finder = LoopFinder { found: false };
        finder.visit_block(self);
        finder.found
    }
}

struct LoopFinder {
    found: bool,
}

impl HirVisit for LoopFinder {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.found {
            return;
        }

        if stmt.kind.as_loop().is_some() {
            self.found = true;
            return;
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirExpr, HirExprKind};
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind, HirWhileStmt};

    fn truth() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    #[test]
    fn test_holds_loop_sees_a_loop_nested_in_a_block() {
        let inner = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: truth(),
                body: HirBlock::new(Vec::new(), Span::dummy()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            Span::dummy(),
        );
        let outer = HirStmt::new(
            HirStmtKind::Block(HirBlock::new(vec![inner], Span::dummy())),
            Span::dummy(),
        );
        assert!(HirBlock::new(vec![outer], Span::dummy()).holds_loop());
    }

    #[test]
    fn test_holds_loop_refuses_a_body_without_one() {
        let stmt = HirStmt::new(HirStmtKind::Expression(truth()), Span::dummy());
        assert!(!HirBlock::new(vec![stmt], Span::dummy()).holds_loop());
    }
}
