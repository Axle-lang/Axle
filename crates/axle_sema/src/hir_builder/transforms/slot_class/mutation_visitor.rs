//! Mutation visitor for `slot_class::run` — collects every
//! `ParamId.0` / `LocalId.0` that is the target of an assignment,
//! compound assignment, increment / decrement, or has its address
//! taken (`&param` / `&local`) in a body. The two sets are
//! independent so a single walk finds both.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirStmt};

use super::super::super::util::root_binding::{root_binding_of_expr, RootBinding};

#[derive(Default)]
pub(super) struct MutationVisitor {
    pub(super) params_mutated: HashSet<u32>,
    pub(super) locals_mutated: HashSet<u32>,
}

impl MutationVisitor {
    /// Mark every binding whose **slot value** the lvalue mutates.
    /// `arr[i] = v` writes through the pointer in `arr` but does not
    /// change `arr` itself when the receiver type is pointer-like
    /// (`HeapOwned<…>`, `Borrow<…>`, …) — so the slot stays
    /// `SlotClass::Direct` candidate. Inline arrays / structs by
    /// value still get marked because their bytes live inside the
    /// alloca that the slot maps to.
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
