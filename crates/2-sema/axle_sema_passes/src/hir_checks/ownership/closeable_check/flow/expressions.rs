//! Expressions of the path walk.
//!
//! An expression is walked for what it releases and for the control flow it
//! hides: a `match`, a `?:`, a `&&`, a `??` and a block in value position each
//! split the path and join it again, and a `return` inside one is an exit like
//! any other. Every other expression is walked by the exhaustive visitor, and
//! the releases its own node makes are applied after its operands ran.

use std::mem;

use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;

use axle_hir::expr::{
    ControlFlowRef, HirExpr, HirExprKind, HirLValue, HirMatch, HirMatchType, MutationRef,
};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::{Path, Resource, Walk};

impl Walk<'_> {
    pub(super) fn expr(&mut self, expr: &HirExpr) {
        if let Some(flow) = expr.as_control_flow() {
            self.control_flow(flow);
            return;
        }
        if let HirExprKind::LogicBinary(logic) = &expr.kind {
            self.optional_operand(&logic.lhs, &logic.rhs);
            return;
        }
        if let HirExprKind::AsyncBlock(body) = &expr.kind {
            self.release_leniently(body);
            return;
        }
        walk_hir_expr(self, expr);
        self.note_effects(expr);
    }

    fn control_flow(&mut self, flow: ControlFlowRef<'_>) {
        match flow {
            ControlFlowRef::Block(block) => self.block(block),
            ControlFlowRef::Ternary(choice) => {
                self.expr(&choice.cond);
                let entry = self.path.clone();
                self.expr(&choice.then_expr);
                let after_then = mem::replace(&mut self.path, entry);
                self.expr(&choice.else_expr);
                self.path = self.path.join(&after_then);
            }
            ControlFlowRef::Match(selection) => self.arms(selection),
            ControlFlowRef::NullCoalesce(fallback) => {
                self.optional_operand(&fallback.lhs, &fallback.rhs);
            }
            ControlFlowRef::MatchType(selection) => self.type_arms(selection),
        }
    }

    /// Each arm runs from the state after the scrutinee; the arms join.
    fn arms(&mut self, selection: &HirMatch) {
        self.expr(&selection.scrutinee);
        let entry = self.path.clone();
        let mut joined = Path::unreached();
        for arm in &selection.arms {
            self.path = entry.clone();
            if let Some(guard) = &arm.guard {
                self.expr(guard);
            }
            self.expr(&arm.body);
            joined = joined.join(&self.path);
        }
        if !selection.arms.is_empty() {
            self.path = joined;
        }
    }

    /// A `match type` has no scrutinee value to evaluate: each arm runs from the
    /// entry state and the arms join, so a `return` in one arm cannot hide a
    /// leak in another.
    fn type_arms(&mut self, selection: &HirMatchType) {
        let entry = self.path.clone();
        let mut joined = Path::unreached();
        for arm in &selection.arms {
            self.path = entry.clone();
            self.expr(&arm.body);
            joined = joined.join(&self.path);
        }
        if !selection.arms.is_empty() {
            self.path = joined;
        }
    }

    /// `lhs` runs, `rhs` runs only on some of the paths out of it.
    fn optional_operand(&mut self, lhs: &HirExpr, rhs: &HirExpr) {
        self.expr(lhs);
        let after_lhs = self.path.clone();
        self.expr(rhs);
        self.path = self.path.join(&after_lhs);
    }

    /// A block that runs on another task, which the walk cannot order against
    /// its surroundings: what it releases counts, wherever it runs.
    fn release_leniently(&mut self, block: &HirBlock) {
        for resource in self.flat_releases_in(block) {
            self.path.release(resource);
        }
    }

    fn note_effects(&mut self, expr: &HirExpr) {
        let rules = self.rules;
        for handed in rules.handed_over_by(expr) {
            self.hand_over(handed);
        }
        if let Some(MutationRef::Assign(assign)) = expr.as_mutation() {
            self.rebind(&assign.target);
        }
    }

    /// A store into a tracked binding gives it a new value to close, and
    /// drops the old one: a value still open at the store is never closed.
    fn rebind(&mut self, target: &HirLValue) {
        let resource = match target {
            HirLValue::Local(id) => Resource::Local(*id),
            HirLValue::Param(id) => Resource::Param(*id),
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => return,
        };
        if self.owed.contains_key(&resource) {
            if self.path.holds(resource) {
                self.unreleased.insert(resource);
            }
            self.path.declare(resource);
        }
    }

    /// `operand` is handed to someone who takes the duty to close it.
    pub(super) fn hand_over(&mut self, operand: &HirExpr) {
        if let Some(resource) = self.resolver().resource_read_by(operand) {
            self.path.release(resource);
        }
    }

    /// Follows a compiler temporary bound to a read of an owed binding, so a
    /// `return` of the temporary hands over the binding it holds.
    pub(super) fn note_alias(&mut self, local: LocalId, name: &str, init: &HirExpr) {
        if !naming::is_compiler_temporary(name) {
            return;
        }
        if let Some(source) = self.resolver().resource_read_by(init) {
            self.aliases.insert(local, source);
        }
    }
}

impl HirVisit for Walk<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.stmt(stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.expr(expr);
    }
}
