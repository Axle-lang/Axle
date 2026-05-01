//! Per-function analysis: which parameters are mutated or have
//! their address taken.
//!
//! `bind_parameters` consults this set to decide whether each
//! parameter needs a real entry-block alloca (mutable / address-
//! taken) or can be kept as a direct SSA value (read-only,
//! never spilled). The latter shape is what mem2reg eventually
//! produces at -O1+ — pre-emitting it keeps the -O0 IR small and
//! cuts down on per-call alloca + store + load triples for trivial
//! helpers (`fn lcg(state) { state * 1664525 + 1013904223 }` is
//! the canonical example).

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt};
use std::collections::HashSet;

/// Collect every `ParamId.0` that is the target of an assignment,
/// compound assignment, increment / decrement, or `&param` operator
/// inside `f`'s body. Read-only params (the complement) can be
/// stored as direct SSA values without spilling to the entry block.
pub(super) fn mutated_param_ids(f: &HirFunction) -> HashSet<u32> {
    let mut visitor = ParamMutationVisitor::default();
    visitor.visit_block(&f.body);
    visitor.mutated
}

#[derive(Default)]
struct ParamMutationVisitor {
    mutated: HashSet<u32>,
}

impl ParamMutationVisitor {
    /// `lv` is the destination of an assignment-like operation.
    /// Mark its terminal `Param` (if any) as mutated.
    fn record_lvalue_mutation(&mut self, lv: &HirLValue) {
        if let HirLValue::Param(id) = lv {
            self.mutated.insert(id.0);
        }
    }
}

impl HirVisit for ParamMutationVisitor {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        walk_hir_stmt(self, stmt);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // The walker only descends through composite lvalues —
        // direct `Param(_)` writes show up here at the lvalue
        // level. Recording them on every `visit_lvalue` is safe:
        // sub-trees walked from index / field receivers reach this
        // function as `HirExpr::Param(_)`, not `HirLValue::Param`.
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => self.record_lvalue_mutation(&a.target),
            HirExprKind::Compound(c) => self.record_lvalue_mutation(&c.target),
            HirExprKind::IncDec(d) => self.record_lvalue_mutation(&d.target),
            HirExprKind::AddrOf(inner) => {
                if let HirExprKind::Param(id) = inner.kind {
                    self.mutated.insert(id.0);
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunctionKind, HirNodeId,
        HirParameter, HirStmtKind, HirType, ParamId,
    };

    fn dummy_fn(body: HirBlock) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                ownership: axle_common::OwnershipKind::Borrowed,
                span: Span::dummy(),
                noalias: false,
            }],
            return_type: HirType::I32,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    #[test]
    fn read_only_param_is_not_in_set() {
        // fn f(x : i32) : i32 { return x; }
        let body = HirBlock::new(
            vec![axle_hir::HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Param(ParamId::new(0)),
                ))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let f = dummy_fn(body);
        assert!(mutated_param_ids(&f).is_empty());
    }

    #[test]
    fn assigned_param_is_flagged() {
        // fn f(x : i32) : i32 { x = 7; return x; }
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(ParamId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IntLiteral(7),
                )),
            }),
        );
        let body = HirBlock::new(
            vec![axle_hir::HirStmt::new(
                HirStmtKind::Expression(assign),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let f = dummy_fn(body);
        assert!(mutated_param_ids(&f).contains(&0));
    }

    #[test]
    fn addr_of_param_is_flagged() {
        let addr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::AddrOf(Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Param(ParamId::new(0)),
            ))),
        );
        let body = HirBlock::new(
            vec![axle_hir::HirStmt::new(
                HirStmtKind::Expression(addr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let f = dummy_fn(body);
        assert!(mutated_param_ids(&f).contains(&0));
    }
}
