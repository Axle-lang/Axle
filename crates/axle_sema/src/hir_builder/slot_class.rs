//! Phase 2 pass — annotate `HirParameter.slot_class` on every
//! function and lambda body.
//!
//! Codegen's `bind_parameters` consults the annotation to pick
//! between `Direct` (LLVM SSA value, no alloca) and `Alloca` (entry
//! block alloca, mem2reg-friendly). The decision depends purely on
//! whether the parameter is mutated or has its address taken — both
//! facts that sema's HIR walkers already know how to extract.
//!
//! Co-locating the analysis with sema (rather than re-walking the
//! HIR from codegen, as the now-deleted
//! `axle_codegen::hir_codegen::param_analysis` did) keeps the
//! "sema decides shapes, codegen consumes them" responsibility line
//! intact.

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirLValue, HirLambda, HirProgram, HirStmt, SlotClass,
};
use std::collections::HashSet;

/// Walk every function and lambda body, downgrade params that are
/// **not** mutated and **not** address-taken from the default
/// `SlotClass::Alloca` to `SlotClass::Direct`.
///
/// The default-`Alloca` choice from `HirParameter::slot_class`'s
/// `Default` impl makes ad-hoc HIR fixtures (test code) compile
/// correctly without going through this pass; the pass only
/// downgrades, never upgrades.
pub fn run(program: &mut HirProgram) {
    for f in &mut program.functions {
        if f.is_native {
            continue;
        }
        annotate_function(f);
    }
    for l in &mut program.lambdas {
        annotate_lambda(l);
    }
}

fn annotate_function(f: &mut HirFunction) {
    let mut v = ParamMutationVisitor::default();
    v.visit_block(&f.body);
    apply(&mut f.params, &v.mutated);
}

fn annotate_lambda(l: &mut HirLambda) {
    let mut v = ParamMutationVisitor::default();
    v.visit_block(&l.body);
    apply(&mut l.params, &v.mutated);
}

fn apply(params: &mut [axle_hir::HirParameter], mutated: &HashSet<u32>) {
    for p in params {
        p.slot_class = if mutated.contains(&p.id.0) {
            SlotClass::Alloca
        } else {
            SlotClass::Direct
        };
    }
}

/// Collect every `ParamId.0` that is the target of an assignment,
/// compound assignment, increment / decrement, or `&param` operator
/// in a body. Mirrors the logic the now-deleted
/// `axle_codegen::param_analysis` module used to do.
#[derive(Default)]
struct ParamMutationVisitor {
    mutated: HashSet<u32>,
}

impl ParamMutationVisitor {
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
        HirParameter, HirStmt, HirStmtKind, HirType, ParamId,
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
                slot_class: SlotClass::default(),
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
    fn read_only_param_is_downgraded_to_direct() {
        // fn f(x : i32) : i32 { return x; }
        let body = HirBlock::new(
            vec![HirStmt::new(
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
        let mut f = dummy_fn(body);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Direct);
    }

    #[test]
    fn assigned_param_stays_alloca() {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: axle_hir::HirLValue::Param(ParamId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IntLiteral(7),
                )),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())],
            Span::dummy(),
        );
        let mut f = dummy_fn(body);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    #[test]
    fn addr_of_param_stays_alloca() {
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
            vec![HirStmt::new(HirStmtKind::Expression(addr), Span::dummy())],
            Span::dummy(),
        );
        let mut f = dummy_fn(body);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }
}
