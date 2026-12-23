//! Per-loop "body reaches an outer continue" analysis.
//!
//! Sets [`axle_hir::stmt::HirForOfStmt::has_outer_continue`] (and the
//! `HirForInStmt` equivalent) so codegen's range-loop builder can
//! pick the right emission shape:
//!
//! * `has_outer_continue = true`  → emit a dedicated `update_bb` so
//!   the `continue` has a stable basic block to branch to before
//!   the induction increment.
//! * `has_outer_continue = false` → fold the increment into the
//!   body tail, saving a basic block and a latch branch.
//!
//! Running the analysis in sema (rather than during codegen) keeps
//! codegen a transcriber: every loop kind reads a single `bool`
//! instead of recursing through the body.

use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};

/// Run the loop-shape analysis over every function body in
/// `program`, mutating each `HirForOfStmt` / `HirForInStmt` in place
/// with the correct `has_outer_continue` value.
pub(crate) fn run(program: &mut HirProgram) {
    let mut annotator = LoopShapeAnnotator;
    for f in program.functions.iter_mut() {
        annotator.visit_block(&mut f.body);
    }
}

struct LoopShapeAnnotator;

impl HirVisitMut for LoopShapeAnnotator {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // Recurse first (post-order) so nested loops are annotated
        // before the enclosing one; the canonical walk also reaches a
        // for-loop buried in a tail-position block-expression diamond.
        walk_hir_stmt_mut(self, stmt);
        if let HirStmtKind::ForOf(fos) = &mut stmt.kind {
            let reaches_a_continue = fos.body.can_continue();
            fos.set_has_outer_continue(reaches_a_continue);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchArm};
    use axle_hir::pattern::HirPattern;
    use axle_hir::stmt::{
        HirBlock, HirDoWhileStmt, HirElse, HirForLoopStmt, HirForOfStmt, HirForPattern, HirIfStmt,
        HirWhileStmt,
    };

    use super::*;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn for_of(body: HirBlock) -> HirStmt {
        stmt(HirStmtKind::ForOf(HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(0)),
            iterable: expr(HirType::I64, HirExprKind::Local(LocalId::new(1))),
            body,
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        }))
    }

    /// Run the annotator on one for-of statement and read back the flag.
    fn annotated_flag(mut loop_stmt: HirStmt) -> bool {
        let mut annotator = LoopShapeAnnotator;
        annotator.visit_stmt(&mut loop_stmt);
        match &loop_stmt.kind {
            HirStmtKind::ForOf(fos) => fos.has_outer_continue,
            _ => panic!("expected ForOf"),
        }
    }

    #[test]
    fn test_loop_shape_bare_continue_sets_has_outer_continue() {
        // `for i of it { continue; }` — the continue targets THIS loop,
        // so codegen must get a dedicated update_bb to branch to.
        let body = block(vec![stmt(HirStmtKind::Continue)]);
        assert!(annotated_flag(for_of(body)));
    }

    /// The arm of a `match` is an expression, and its `continue` needs the same
    /// block to land on as one written as a statement.
    #[test]
    fn test_loop_shape_continue_in_a_match_arm_sets_has_outer_continue() {
        let arm = HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body: expr(
                HirType::Unit,
                HirExprKind::Block(Box::new(block(vec![continue_stmt()]))),
            ),
            span: Span::dummy(),
        };
        let choice = HirMatch {
            scrutinee: Box::new(bool_expr()),
            arms: vec![arm],
        };
        let choice = expr(HirType::Unit, HirExprKind::Match(choice));
        let body = block(vec![stmt(HirStmtKind::Expression(choice))]);
        assert!(annotated_flag(for_of(body)));
    }

    #[test]
    fn test_loop_shape_body_without_continue_stays_false() {
        // No continue anywhere → codegen may fold the increment into
        // the body tail.
        assert!(!annotated_flag(for_of(block(vec![]))));
    }

    #[test]
    fn test_loop_shape_continue_under_if_sets_has_outer_continue() {
        // `for i of it { if c { continue; } }` — the continue is buried
        // one level down but still targets the for-of. Missing it would
        // leave the continue with no stable branch target.
        let iff = stmt(HirStmtKind::If(HirIfStmt {
            condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
            then_block: block(vec![stmt(HirStmtKind::Continue)]),
            else_arm: None,
        }));
        assert!(annotated_flag(for_of(block(vec![iff]))));
    }

    #[test]
    fn test_loop_shape_continue_in_nested_while_stays_false() {
        // `for i of it { while c { continue; } }` — the continue belongs
        // to the inner while; counting it for the outer for-of would
        // force the dedicated update_bb shape for nothing.
        let inner = stmt(HirStmtKind::While(HirWhileStmt {
            condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
            body: block(vec![stmt(HirStmtKind::Continue)]),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }));
        assert!(!annotated_flag(for_of(block(vec![inner]))));
    }

    #[test]
    fn test_loop_shape_nested_for_of_annotates_inner_not_outer() {
        // The post-order walk must stamp the inner loop's flag while the
        // outer loop stays untouched by the inner's continue.
        let inner = for_of(block(vec![stmt(HirStmtKind::Continue)]));
        let mut outer = for_of(block(vec![inner]));
        let mut annotator = LoopShapeAnnotator;
        annotator.visit_stmt(&mut outer);
        let HirStmtKind::ForOf(outer_fos) = &outer.kind else {
            panic!("expected outer ForOf");
        };
        assert!(!outer_fos.has_outer_continue);
        let HirStmtKind::ForOf(inner_fos) = &outer_fos.body.stmts[0].kind else {
            panic!("expected inner ForOf");
        };
        assert!(inner_fos.has_outer_continue);
    }

    fn bool_expr() -> HirExpr {
        expr(HirType::Bool, HirExprKind::BoolLiteral(true))
    }

    fn continue_stmt() -> HirStmt {
        stmt(HirStmtKind::Continue)
    }

    #[test]
    fn test_loop_shape_continue_in_an_else_block_sets_has_outer_continue() {
        let branch = stmt(HirStmtKind::If(HirIfStmt {
            condition: bool_expr(),
            then_block: block(vec![]),
            else_arm: Some(HirElse::Block(block(vec![continue_stmt()]))),
        }));
        assert!(annotated_flag(for_of(block(vec![branch]))));
    }

    /// The `else if` arm is followed through its nested `if`.
    #[test]
    fn test_loop_shape_continue_in_an_else_if_arm_sets_has_outer_continue() {
        let nested = stmt(HirStmtKind::If(HirIfStmt {
            condition: bool_expr(),
            then_block: block(vec![continue_stmt()]),
            else_arm: None,
        }));
        let branch = stmt(HirStmtKind::If(HirIfStmt {
            condition: bool_expr(),
            then_block: block(vec![]),
            else_arm: Some(HirElse::ElseIf(Box::new(nested))),
        }));
        assert!(annotated_flag(for_of(block(vec![branch]))));
    }

    #[test]
    fn test_loop_shape_continue_in_a_plain_block_sets_has_outer_continue() {
        let nested = stmt(HirStmtKind::Block(block(vec![continue_stmt()])));
        assert!(annotated_flag(for_of(block(vec![nested]))));
    }

    /// The inner `do` loop swallows its own `continue`, so the outer loop's
    /// emission shape is not changed for it.
    #[test]
    fn test_loop_shape_continue_in_a_nested_do_while_stays_false() {
        let inner = stmt(HirStmtKind::DoWhile(HirDoWhileStmt {
            body: block(vec![continue_stmt()]),
            condition: bool_expr(),
            meta: Default::default(),
        }));
        assert!(!annotated_flag(for_of(block(vec![inner]))));
    }

    #[test]
    fn test_loop_shape_continue_in_a_nested_c_for_stays_false() {
        let inner = stmt(HirStmtKind::ForLoop(HirForLoopStmt {
            init: None,
            condition: None,
            update: None,
            body: block(vec![continue_stmt()]),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }));
        assert!(!annotated_flag(for_of(block(vec![inner]))));
    }
}
