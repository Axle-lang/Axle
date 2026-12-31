//! Which values of one function are a text its caller may release.
//!
//! Entry: one body, and what the round knows of its callees. Exit: [`OwningValues`], asked of
//! each returned value.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, StorageOrigin};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use super::callees::Callees;
use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_analyses::memory::string_accumulator::{accumulator_locals, StringCallees};

/// The texts of one function that are its own to hand over.
pub(super) struct OwningValues<'a> {
    callees: Callees<'a>,
    /// The tasks that resolve to a text made for whoever awaits them.
    awaited: AwaitedValues<'a>,
    /// The `own : string` parameters nobody writes. A written one may hold somebody else's
    /// text at the `return`.
    handed_back: HashSet<ParamId>,
    /// The accumulators, and the locals filled once with a text of their own.
    held: HashSet<LocalId>,
}

impl<'a> OwningValues<'a> {
    pub(super) fn of(function: &HirFunction, callees: Callees<'a>) -> Self {
        let writes = function.body.binding_writes();
        let handed_back = function
            .own_params()
            .filter(|p| matches!(p.ty, HirType::String) && !writes.params.contains(&p.id))
            .map(|p| p.id)
            .collect();

        let mut filled = FilledOnce {
            rewritten: writes.locals,
            values: Self {
                callees,
                awaited: AwaitedValues::of(function, callees.result_proofs()),
                handed_back,
                held: accumulator_locals(function, &callees),
            },
        };
        walk_hir_block(&mut filled, &function.body);
        filled.values
    }

    /// Whether every value `value` may be is the caller's to release.
    pub(super) fn produces(&self, value: &HirExpr) -> bool {
        let choices = value.value_leaves();
        choices.into_iter().all(|choice| self.is_owned(choice))
    }

    /// [`Self::produces`] for one value and no choice.
    fn is_owned(&self, value: &HirExpr) -> bool {
        if value.ty.is_future_handle() {
            return self.awaited.hands_over(value);
        }
        match value.storage_origin() {
            StorageOrigin::StringConcat | StorageOrigin::StringLiteral => true,
            StorageOrigin::Call(call) => self.callees.mints(&call.target),
            StorageOrigin::Awaited => self.awaited.awaited_owned(value),
            StorageOrigin::LocalRead(local) => self.held.contains(&local),
            StorageOrigin::ParamRead(param) => self.handed_back.contains(&param),
            _ => false,
        }
    }
}

/// The walk that adds to [`OwningValues::held`] the locals filled once. It follows the
/// declarations in order, so an initialiser reads locals already judged.
struct FilledOnce<'a> {
    values: OwningValues<'a>,
    /// The locals written after their declaration.
    rewritten: HashSet<LocalId>,
}

impl FilledOnce<'_> {
    fn holds_its_own_text(&self, decl: &HirVariableDecl) -> bool {
        let Some(init) = &decl.init else {
            return false;
        };
        let is_text = matches!(decl.ty, HirType::String);
        is_text && !self.rewritten.contains(&decl.local) && self.values.produces(init)
    }
}

impl HirVisit for FilledOnce<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if self.holds_its_own_text(decl) {
                self.values.held.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
