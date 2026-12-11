//! Program-wide [`HirNodeId`] uniqueness — the interrogation that proves it.
//!
//! Ten `HirNodeId`-keyed tables on [`HirProgram`] hold a fact proven *about
//! one node*: the interval `range` proved for an argument, the fault
//! `relational` discharged at a call, the ctor `ctor_inline` spliced at an
//! allocation, the cleanups `drop_insertion` owes a call's unwind edge. Two
//! live nodes carrying one id make each of those tables answer one node's
//! question with the other's fact — a bound proven for one index applied to
//! another, a constructor skipped on an object nobody initialised. Nothing
//! downstream reports it; the binary simply stops honouring the semantics
//! sema verified.
//!
//! [`duplicate_node_ids`] names the ids that carry that hazard. It is
//! compiled in every profile, not behind `debug_assertions`: it is a question
//! a caller chooses to ask (a test, an audit of a dumped HIR), not a cost the
//! pipeline pays on every run.

use std::collections::HashMap;

use axle_hir_core::ids::HirNodeId;

use crate::expr::HirExpr;
use crate::program::HirProgram;
use crate::visitor::HirVisit;

/// Every [`HirNodeId`] carried by more than one expression node of `program`,
/// reported once each in ascending order. Empty is the invariant holding.
///
/// # Scope
///
/// The expression trees [`HirVisit::visit_program`] reaches — every function
/// body and every lambda body. That is the whole of the id space the
/// id-keyed analyses stamp into and codegen reads back from. Statements carry
/// no node id, so they contribute nothing to it; a global's initialiser and a
/// field default are outside the walker's documented reach and outside this
/// count with it.
///
/// A duplicate found here is a fact already ambiguous, not a fact about to
/// become so: the tables were keyed by these ids while they were being
/// stamped.
pub fn duplicate_node_ids(program: &HirProgram) -> Vec<HirNodeId> {
    let mut census = IdCensus::default();
    census.visit_program(program);
    let mut duplicates: Vec<HirNodeId> = census
        .occurrences
        .into_iter()
        .filter_map(|(id, count)| (count > 1).then_some(id))
        .collect();
    duplicates.sort_unstable();
    duplicates
}

/// Counts how many nodes carry each id. Overrides only the post-order hook,
/// which the default [`HirVisit::visit_expr`] fires for every node its
/// exhaustive descent reaches — so a new `HirExprKind` cannot add a node the
/// census silently misses.
#[derive(Default)]
struct IdCensus {
    occurrences: HashMap<HirNodeId, u32>,
}

impl HirVisit for IdCensus {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        *self.occurrences.entry(expr.id).or_insert(0) += 1;
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::LambdaId;
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use super::*;
    use crate::expr::{HirArithBinary, HirExprKind};
    use crate::program::{HirFunction, HirLambda};
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

    fn literal(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(i128::from(id)),
        )
    }

    /// `lhs + rhs` — a parent node over two leaves, so the census has to
    /// descend to see the whole tree rather than count roots.
    fn sum(id: u32, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                exactness: Default::default(),
            }),
        )
    }

    fn body_of(expr: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(expr), Span::dummy())],
            Span::dummy(),
        )
    }

    fn program_with(body: HirBlock) -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "main".into(),
            body,
            ..Default::default()
        });
        p
    }

    #[test]
    fn test_duplicate_node_ids_distinct_tree_reports_none() {
        let p = program_with(body_of(sum(3, literal(1), literal(2))));
        assert!(
            duplicate_node_ids(&p).is_empty(),
            "three nodes with three distinct ids hold the invariant"
        );
    }

    /// The same tree shape as the nominal case with one leaf's id changed to
    /// its parent's — so a detector that walked nothing, or only roots, would
    /// disagree with the nominal test here instead of passing both.
    #[test]
    fn test_duplicate_node_ids_child_sharing_parent_id_is_reported() {
        let p = program_with(body_of(sum(3, literal(3), literal(2))));
        assert_eq!(duplicate_node_ids(&p), vec![HirNodeId::new(3)]);
    }

    /// A block's tail expression is part of the body, not decoration: the
    /// census must reach it, or the `result` slot becomes a blind spot where
    /// a collision hides.
    #[test]
    fn test_duplicate_node_ids_spans_statements_and_block_result() {
        let mut body = body_of(literal(7));
        body.result = Some(Box::new(literal(7)));
        let p = program_with(body);
        assert_eq!(duplicate_node_ids(&p), vec![HirNodeId::new(7)]);
    }

    /// Uniqueness is program-wide, not per-body: a lambda body and a function
    /// body draw from one id space, and the tables keyed by it cannot tell
    /// which body a node came from.
    #[test]
    fn test_duplicate_node_ids_crosses_function_and_lambda_bodies() {
        let mut p = program_with(body_of(literal(11)));
        p.push_lambda(HirLambda {
            id: LambdaId::new(0),
            params: Vec::new(),
            return_type: HirType::I64,
            body: body_of(literal(11)),
            is_async: false,
            span: Span::dummy(),
        });
        assert_eq!(duplicate_node_ids(&p), vec![HirNodeId::new(11)]);
    }

    /// Several collisions are all reported, ascending — an audit gets the
    /// full list in one pass rather than the first offender.
    #[test]
    fn test_duplicate_node_ids_reports_every_collision_sorted() {
        let mut body = body_of(sum(9, literal(4), literal(4)));
        body.result = Some(Box::new(sum(8, literal(9), literal(2))));
        assert_eq!(
            duplicate_node_ids(&program_with(body)),
            vec![HirNodeId::new(4), HirNodeId::new(9)]
        );
    }
}
