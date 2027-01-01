//! Whether something that runs while a name is alive loses the view the name holds.
//!
//! ```text
//!  CallerReach   the function may replace the field at all?     no ──► the view is safe
//!                      │ yes
//!  NameLives     is it at a step where the name is alive?       no ──► the view is safe
//!                      │ yes
//!                      ▼
//!                the view is lost: the field is left alone
//! ```
//!
//! A pointer into what the name leads to may be read once the name no longer is, and no
//! life follows it: `&p.value` loses the view `p` holds. The address of any other name
//! says nothing of this one.
//!
//! The first question reads the call graph and settles most views; the second walks the
//! body, only for the functions that may lose one.
//!
//! Entry: every body and what each may do ([`CallerReach`]). Exit: one answer per name
//! and way to lose it. A function the program does not hold is a doubt, and a doubt
//! answers yes.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, LocalId, TypeId};
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{Binding, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::field_writers::{FieldPart, FieldWriters};
use super::name_lives::{BodySteps, Life, NameLives};
use super::reach::CallerReach;

/// What takes the storage away from under a view.
#[derive(Clone, Copy)]
enum Loss {
    /// A store into this part of a field, which releases what it held.
    Rebound(FieldPart),
    /// The release of an object the function did not allocate: it may be the one the
    /// view was read from.
    HolderReleased,
}

/// The bodies of a program, asked about the views their names hold.
pub(in crate::hir_passes::memory) struct ViewLife<'a> {
    program: &'a HirProgram,
    facts: &'a OwnershipFacts,
    reach: CallerReach<'a>,
    /// The lives of the names of each body asked about.
    lives: HashMap<FunctionId, NameLives>,
}

impl<'a> ViewLife<'a> {
    pub(in crate::hir_passes::memory) fn of(
        writers: &'a FieldWriters,
        program: &'a HirProgram,
        facts: &'a OwnershipFacts,
    ) -> Self {
        Self {
            program,
            facts,
            reach: CallerReach::of(writers, program),
            lives: HashMap::new(),
        }
    }

    /// Whether an object of class `class` has the field `field`, its own or inherited.
    pub(in crate::hir_passes::memory) fn has_field(&self, class: TypeId, field: FieldSlot) -> bool {
        self.program
            .base_chain(class)
            .any(|level| level == field.origin)
    }

    /// Whether running `function` may run code nobody can name here, which reaches every
    /// object.
    pub(in crate::hir_passes::memory) fn may_run_unseen_code(&self, function: FunctionId) -> bool {
        self.reach.may_do_anything(function)
    }

    /// Whether running `function` may store into `part`, whatever it names.
    pub(in crate::hir_passes::memory) fn may_rebind(
        &mut self,
        function: FunctionId,
        part: FieldPart,
    ) -> bool {
        self.reach.may_rebind(function, part)
    }

    /// Whether `part` may be stored into while `local` of `function` is alive.
    pub(in crate::hir_passes::memory) fn may_rebind_under(
        &mut self,
        function: FunctionId,
        local: LocalId,
        part: FieldPart,
    ) -> bool {
        self.reach.may_rebind(function, part)
            && self.happens_under(function, local, Loss::Rebound(part))
    }

    /// Whether running `function` may release an object it did not allocate.
    pub(in crate::hir_passes::memory) fn may_release_a_holder(
        &mut self,
        function: FunctionId,
    ) -> bool {
        self.reach.may_release_a_holder(function)
    }

    /// Whether an object `function` did not allocate may be released while its `local`
    /// is alive.
    pub(in crate::hir_passes::memory) fn may_release_a_holder_under(
        &mut self,
        function: FunctionId,
        local: LocalId,
    ) -> bool {
        self.reach.may_release_a_holder(function)
            && self.happens_under(function, local, Loss::HolderReleased)
    }

    fn happens_under(&mut self, function: FunctionId, local: LocalId, loss: Loss) -> bool {
        let Some(body) = self.program.try_function(function) else {
            return true;
        };
        let lives = self
            .lives
            .entry(function)
            .or_insert_with(|| NameLives::of(body));
        let mut run = RunUnderAName {
            reach: &mut self.reach,
            facts: self.facts,
            name: local,
            life: lives.of_name(local),
            loss,
            steps: BodySteps::default(),
            happens: false,
        };
        run.answer(body)
    }
}

/// The walk of one body, stopped at the first node that loses the view.
struct RunUnderAName<'w, 'a> {
    reach: &'w mut CallerReach<'a>,
    facts: &'a OwnershipFacts,
    /// The name holding the view.
    name: LocalId,
    life: Life,
    loss: Loss,
    steps: BodySteps,
    happens: bool,
}

impl RunUnderAName<'_, '_> {
    fn answer(&mut self, body: &HirFunction) -> bool {
        walk_hir_function(self, body);
        self.happens
    }

    fn is_alive(&self) -> bool {
        self.life.covers(self.steps.current())
    }

    /// Whether `stmt` alone, what it holds aside, loses the view.
    fn stmt_loses(&self, stmt: &HirStmt) -> bool {
        FieldWriters::runs_unseen_code_itself(stmt)
            || match self.loss {
                Loss::Rebound(_) => false,
                Loss::HolderReleased => stmt.kind.releases_what_a_place_holds(),
            }
    }

    /// Whether `expr` is the address of the name, or of something read through it.
    fn takes_an_address_in_the_name(&self, expr: &HirExpr) -> bool {
        match &expr.kind {
            HirExprKind::AddrOf(place) => place.root_binding() == Some(Binding::Local(self.name)),
            _ => false,
        }
    }

    /// Whether evaluating `expr` alone, its operands aside, loses the view.
    fn expr_loses(&mut self, expr: &HirExpr) -> bool {
        expr.kind.runs_code_the_walk_cannot_follow()
            || self.takes_an_address_in_the_name(expr)
            || match self.loss {
                Loss::Rebound(part) => self.reach.node_rebinds(expr, part, self.facts),
                Loss::HolderReleased => self.reach.node_releases_a_holder(expr, self.facts),
            }
    }
}

impl HirVisit for RunUnderAName<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.happens {
            return;
        }
        self.steps.enter_stmt(stmt);
        self.happens = self.is_alive() && self.stmt_loses(stmt);
        if !self.happens {
            walk_hir_stmt(self, stmt);
        }
        if stmt.kind.is_loop() {
            self.steps.leave_loop();
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.happens {
            return;
        }
        self.steps.enter_expr(expr);
        self.happens = self.is_alive() && self.expr_loses(expr);
        if !self.happens {
            walk_hir_expr(self, expr);
        }
        self.steps.leave_expr(expr);
    }
}

#[cfg(test)]
#[path = "view_life_tests.rs"]
mod tests;
