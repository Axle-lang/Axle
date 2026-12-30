//! The walk the program inventories share ([`HirProgram::indexed_accesses`],
//! [`HirProgram::guard_sites`]): every function body codegen emits, each node
//! handed over with the function that holds it and the loops around it.
//!
//! A generic template body is skipped: codegen emits its instances, not it.

use axle_hir_core::ids::FunctionId;

use crate::expr::HirExpr;
use crate::program::HirProgram;
use crate::stmt::HirStmt;
use crate::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

/// Where a node of an emitted body sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyPosition {
    /// The function whose body holds the node.
    pub function: FunctionId,
    /// How many loops enclose the node. A loop statement is counted at the
    /// depth it is written at; its condition and its body sit one deeper,
    /// because a guard there costs once per iteration.
    pub loop_depth: u32,
}

/// What an inventory reads at each node of an emitted body; the walk keeps the
/// position and the inventory never tracks it.
pub(crate) trait BodyInventory {
    /// A statement, before the walk enters it.
    fn at_stmt(&mut self, at: BodyPosition, stmt: &HirStmt);

    /// An expression, before the walk enters it.
    fn at_expr(&mut self, at: BodyPosition, expr: &HirExpr);
}

impl HirProgram {
    /// Hands every node of every emitted body to `inventory`, function by
    /// function and, within a body, in walk order.
    pub(crate) fn walk_emitted_bodies(&self, inventory: &mut impl BodyInventory) {
        let emitted = self.functions.iter().filter(|f| !f.is_template_body);
        for function in emitted {
            let mut walk = Walk {
                at: BodyPosition {
                    function: function.id,
                    loop_depth: 0,
                },
                inventory: &mut *inventory,
            };
            walk.visit_function(function);
        }
    }
}

/// The visitor behind [`HirProgram::walk_emitted_bodies`].
struct Walk<'i, I> {
    at: BodyPosition,
    inventory: &'i mut I,
}

impl<I: BodyInventory> HirVisit for Walk<'_, I> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.inventory.at_stmt(self.at, stmt);
        let outer = self.at;
        self.at.loop_depth = match stmt.kind.as_loop() {
            Some(_) => outer.loop_depth + 1,
            None => outer.loop_depth,
        };
        walk_hir_stmt(self, stmt);
        self.at = outer;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.inventory.at_expr(self.at, expr);
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirExprKind;
    use crate::program::HirFunction;
    use crate::stmt::{HirBlock, HirLoopMeta, HirStmtKind, HirWhileStmt};

    const TEMPLATE_NODE: u32 = 1;
    const INNER_NODE: u32 = 2;
    const AFTER_NODE: u32 = 3;

    /// The node ids and depths an inventory saw.
    #[derive(Default)]
    struct Seen {
        expressions: Vec<(u32, u32)>,
    }

    impl BodyInventory for Seen {
        fn at_stmt(&mut self, _: BodyPosition, _: &HirStmt) {}

        fn at_expr(&mut self, at: BodyPosition, expr: &HirExpr) {
            self.expressions.push((u32::from(expr.id), at.loop_depth));
        }
    }

    fn literal(node: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(node),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(0),
        )
    }

    fn statement(node: u32) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(literal(node)), Span::dummy())
    }

    /// `while (true) { <inner>; } <after>;`
    fn looped_then_after() -> HirBlock {
        let looped = HirWhileStmt {
            condition: HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::Bool,
                HirExprKind::BoolLiteral(true),
            ),
            body: HirBlock::new(vec![statement(INNER_NODE)], Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        };
        let stmts = vec![
            HirStmt::new(HirStmtKind::While(looped), Span::dummy()),
            statement(AFTER_NODE),
        ];
        HirBlock::new(stmts, Span::dummy())
    }

    #[test]
    fn test_walk_emitted_bodies_counts_the_loop_and_falls_back_after_it() {
        let mut program = HirProgram::default();
        program.push_function(HirFunction {
            name: "f".into(),
            body: looped_then_after(),
            ..Default::default()
        });
        let mut seen = Seen::default();
        program.walk_emitted_bodies(&mut seen);
        assert_eq!(
            seen.expressions,
            vec![(0, 1), (INNER_NODE, 1), (AFTER_NODE, 0)]
        );
    }

    #[test]
    fn test_walk_emitted_bodies_skips_a_template_body() {
        let mut program = HirProgram::default();
        program.push_function(HirFunction {
            name: "template".into(),
            body: HirBlock::new(vec![statement(TEMPLATE_NODE)], Span::dummy()),
            is_template_body: true,
            ..Default::default()
        });
        let mut seen = Seen::default();
        program.walk_emitted_bodies(&mut seen);
        assert!(seen.expressions.is_empty());
    }
}
