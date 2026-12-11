//! Mutation visitor for `slot_class::run` — collects every
//! `ParamId` / `LocalId` that is the target of an assignment,
//! compound assignment, increment / decrement, or has its address
//! taken (`&param` / `&local`) in a body. The two sets are
//! independent so a single walk finds both.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{HirExpr, HirLValue, RootBinding, WriteReach};
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

#[derive(Default)]
pub(super) struct MutationVisitor {
    pub(super) params_mutated: HashSet<ParamId>,
    pub(super) locals_mutated: HashSet<LocalId>,
}

impl MutationVisitor {
    /// Records the binding whose slot bytes `expr` writes. `arr[i] = v` writes
    /// through the pointer in `arr` and leaves the slot `Direct`; an inline
    /// array or struct is marked because its bytes live in the slot.
    fn record_write(&mut self, expr: &HirExpr) {
        let Some(write) = expr.kind.write() else {
            return;
        };
        match write.binding(WriteReach::SlotBytes) {
            Some(RootBinding::Param(id)) => {
                self.params_mutated.insert(id);
            }
            Some(RootBinding::Local(id)) => {
                self.locals_mutated.insert(id);
            }
            None => {}
        }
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
        self.record_write(expr);
        walk_hir_expr(self, expr);
    }
}
