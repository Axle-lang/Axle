//! Phase 2 pass — annotate `HirParameter.slot_class` and
//! `HirLocal.slot_class` on every function and lambda body.
//!
//! Codegen consults the annotation to pick between `Direct` (LLVM
//! SSA value, no alloca) and `Alloca` (entry-block alloca, mem2reg-
//! friendly). The decision depends purely on whether the binding is
//! mutated or has its address taken — both facts the HIR walkers
//! already know how to extract.
//!
//! Locals follow the same rules as parameters: a `let x = expr;`
//! whose body never reassigns `x` and never takes `&x` is a
//! write-once binding, and the init's SSA value can replace every
//! read of `x` directly. With no `Assign(Local(x), …)` anywhere in
//! the function, dominance is automatic — sema's scoping rejects
//! use-before-decl, so the decl's def site dominates every later
//! read regardless of intervening control flow (loops, branches).
//! Mutated locals stay on the alloca path; the existing
//! `local_load_cache` already collapses straight-line reloads at
//! -O0 and mem2reg cleans the rest at -O1+.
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

/// Walk every function and lambda body, downgrade params and
/// locals that are **not** mutated and **not** address-taken from
/// the default `SlotClass::Alloca` to `SlotClass::Direct`.
///
/// The default-`Alloca` choice from
/// `HirParameter::slot_class` / `HirLocal::slot_class` `Default`
/// impls makes ad-hoc HIR fixtures (test code) compile correctly
/// without going through this pass; the pass only downgrades, never
/// upgrades.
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
    let mut v = MutationVisitor::default();
    v.visit_block(&f.body);
    apply_params(&mut f.params, &v.params_mutated);
    apply_locals(&mut f.locals, &v.locals_mutated);
}

fn annotate_lambda(l: &mut HirLambda) {
    let mut v = MutationVisitor::default();
    v.visit_block(&l.body);
    apply_params(&mut l.params, &v.params_mutated);
    // `HirLambda` has no `locals` Vec today (closure conversion is
    // pending); only params need annotation. When lambdas gain
    // locals, mirror the function path and call `apply_locals` here
    // too.
}

fn apply_params(params: &mut [axle_hir::HirParameter], mutated: &HashSet<u32>) {
    for p in params {
        p.slot_class = if mutated.contains(&p.id.0) {
            SlotClass::Alloca
        } else {
            SlotClass::Direct
        };
    }
}

fn apply_locals(locals: &mut [axle_hir::HirLocal], mutated: &HashSet<u32>) {
    for l in locals {
        // Only scalars and pointer-like wrappers get the `Direct`
        // treatment — codegen reads them as a single SSA value
        // with no addressable storage. Aggregates (`Array<T, N>`,
        // structs, classes embedded by value) need an alloca because
        // `arr[i]`, `obj.field` etc. lower to GEPs that require a
        // base pointer; the SSA-only shape can't satisfy them.
        l.slot_class = if mutated.contains(&l.id.0) || !l.ty.fits_in_ssa_value() {
            SlotClass::Alloca
        } else {
            SlotClass::Direct
        };
    }
}

// Predicate for "fits in a single SSA value" lives on `HirType` —
// see `axle_hir::HirType::fits_in_ssa_value`.

/// Collect every `ParamId.0` and `LocalId.0` that is the target of
/// an assignment, compound assignment, increment / decrement, or
/// has its address taken (`&param` / `&local`) in a body. The two
/// sets are independent so a single walk finds both.
#[derive(Default)]
struct MutationVisitor {
    params_mutated: HashSet<u32>,
    locals_mutated: HashSet<u32>,
}

use super::super::util::root_binding::{root_binding_of_expr, RootBinding};

impl MutationVisitor {
    /// Mark every binding whose **slot value** the lvalue mutates.
    /// `arr[i] = v` writes through the pointer in `arr` but does not
    /// change `arr` itself when the receiver type is pointer-like
    /// (`HeapOwned<…>`, `Borrow<…>`, …) — so the slot stays
    /// `SlotClass::Direct` candidate. Inline arrays / structs by
    /// value still get marked because their bytes live inside the
    /// alloca that the slot maps to. Audit
    /// `AXLE_OPT_GAPS_INTENSIVE.md` CRIT-02.
    fn record_lvalue_mutation(&mut self, lv: &HirLValue) {
        if let Some(root) = root_binding_of_slot_mutation(lv) {
            self.mark_root(root);
        }
    }

    fn mark_root(&mut self, root: RootBinding) {
        match root {
            RootBinding::Param(id) => {
                self.params_mutated.insert(id);
            }
            RootBinding::Local(id) => {
                self.locals_mutated.insert(id);
            }
        }
    }
}

/// Trace an lvalue down to the binding whose slot bytes the write
/// actually touches. Stops at the first pointer-like indirection
/// (`Index` / `Field` on a `HeapOwned<…>` / `Borrow<…>` / …,
/// `Deref`) since the slot only holds the pointer, not the
/// pointee — writes through the indirection do not change the slot.
fn root_binding_of_slot_mutation(lv: &HirLValue) -> Option<RootBinding> {
    match lv {
        HirLValue::Param(id) => Some(RootBinding::Param(id.0)),
        HirLValue::Local(id) => Some(RootBinding::Local(id.0)),
        HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
            if receiver.ty.is_pointer_like() {
                None
            } else {
                root_binding_of_expr(receiver)
            }
        }
        // `*p = v` writes through the pointer; `p` itself is unchanged.
        HirLValue::Deref(_) => None,
        HirLValue::Error => None,
    }
}

impl HirVisit for MutationVisitor {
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
                if let Some(root) = root_binding_of_expr(inner) {
                    self.mark_root(root);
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
                abi_attrs: axle_hir::ParamAbiAttrs::default(),
            }],
            return_type: HirType::I32,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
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

    /// `let x = 5; let y = x;` — neither local mutated, both
    /// downgrade to `Direct`. Mirrors the read-only-param case.
    #[test]
    fn read_only_local_is_downgraded_to_direct() {
        use axle_hir::{HirLocal, HirVariableDecl, LocalId};
        let int_lit = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(5),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int_lit),
                mutability: axle_ast::Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![decl], Span::dummy());
        let mut f = dummy_fn(body);
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            slot_class: SlotClass::default(),
        });
        annotate_function(&mut f);
        assert_eq!(f.locals[0].slot_class, SlotClass::Direct);
    }

    /// `let x = 5; x = 7;` — local mutated, stays `Alloca`.
    /// `&p[i]` (taking the address of an indexed receiver) marks the
    /// underlying `p` as addressed — the param must stay `Alloca`.
    #[test]
    fn addr_of_indexed_param_marks_root_alloca() {
        use axle_hir::{HirIndexExpr, TypeId};
        let recv = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: axle_hir::ArraySize::Static(4),
            },
            HirExprKind::Param(ParamId::new(0)),
        );
        let idx = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let index_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
            }),
        );
        let addr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::AddrOf(Box::new(index_expr)),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(addr), Span::dummy())],
            Span::dummy(),
        );
        let mut f = dummy_fn(body);
        // Suppress unused-import lint when TypeId isn't otherwise needed.
        let _ = TypeId::new(0);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    #[test]
    fn assigned_local_stays_alloca() {
        use axle_hir::{HirLocal, HirVariableDecl, LocalId};
        let int_lit = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(5),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int_lit),
                mutability: axle_ast::Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let assign_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: axle_hir::HirLValue::Local(LocalId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IntLiteral(7),
                )),
            }),
        );
        let assign_stmt = HirStmt::new(HirStmtKind::Expression(assign_expr), Span::dummy());
        let body = HirBlock::new(vec![decl, assign_stmt], Span::dummy());
        let mut f = dummy_fn(body);
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            slot_class: SlotClass::default(),
        });
        annotate_function(&mut f);
        assert_eq!(f.locals[0].slot_class, SlotClass::Alloca);
    }
}
