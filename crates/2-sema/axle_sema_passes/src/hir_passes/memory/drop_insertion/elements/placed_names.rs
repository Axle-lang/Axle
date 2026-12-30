//! The names whose objects the slots of an array took over.
//!
//! ```text
//!  let n = make();
//!  let a = [n, make()];       a releases both objects: n releases nothing
//!  let b = [[n], [make()]];   as much through a row
//!  let c = [n, h.lent()];     c is not proven: n keeps its release
//! ```
//!
//! Whether a literal takes a name over is a fact about the array it fills: only one
//! proven the sole owner of its objects releases them.
//!
//! Entry: the arrays of one body proven to own what their slots hold. Exit: the locals
//! their literals name. Each leaves through the slot like through any other door
//! (`bindings::departure_doors`), so a path that never builds the array still releases
//! the object, behind a drop flag.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{BufferFill, HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// The locals of `f` whose objects lie in a slot of one of `sole_owners`.
pub(in super::super) fn names_placed_in_slots(
    f: &HirFunction,
    sole_owners: &HashSet<LocalId>,
    results: CalleeReturns<'_>,
) -> HashSet<LocalId> {
    let mut placed = PlacedNames {
        sole_owners,
        results,
        names: HashSet::new(),
    };
    walk_hir_function(&mut placed, f);
    placed.names
}

struct PlacedNames<'a> {
    sole_owners: &'a HashSet<LocalId>,
    /// Which locals a value may be, behind a branch or a call.
    results: CalleeReturns<'a>,
    names: HashSet<LocalId>,
}

impl PlacedNames<'_> {
    fn fill(&mut self, array: LocalId, value: &HirExpr) {
        if self.sole_owners.contains(&array) {
            self.take_slots_of(value);
        }
    }

    /// Note the names in the slots of `literal`, those of its rows included; nothing
    /// for a value that is no literal.
    fn take_slots_of(&mut self, literal: &HirExpr) {
        let BufferFill::Literal(values) = literal.buffer_fill() else {
            return;
        };
        for value in values {
            match value.ty.is_static_array() {
                true => self.take_slots_of(value),
                false => self.names.extend(self.results.names_given_to_slot(value)),
            }
        }
    }
}

impl CalleeReturns<'_> {
    /// The locals whose objects a slot given `value` would hold: those it may be, and
    /// those a struct literal of it holds. A counted handle is left out: the slot raises
    /// a count of its own.
    pub(in super::super) fn names_given_to_slot(&self, value: &HirExpr) -> Vec<LocalId> {
        if value.ty.is_strong_refcounted() {
            return Vec::new();
        }
        let mut names = self.locals_named_by(value);
        names.extend(value.locals_held_by_literals());
        names
    }
}

impl HirVisit for PlacedNames<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let Some(decl) = stmt.as_variable_decl() {
            if let Some(init) = &decl.init {
                self.fill(decl.local, init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(array),
            value,
        }) = &expr.kind
        {
            self.fill(*array, value);
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
#[path = "placed_names_tests.rs"]
mod tests;
