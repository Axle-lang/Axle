//! The parameters a body can move into a place without a second holder.
//!
//! A parameter the caller gives up holds a value nothing else owns, provided one
//! run of the body names it only once. A second mention (`a.f = r; b.g = r;`, or a
//! read after the store) is a second holder of one buffer, and releasing what a
//! later store displaces would free storage the other still reads.
//!
//! Mentions are counted per run, not as written:
//!
//! ```text
//!  if (odd) { self.c = c; } else { self.c = c; }     one: either branch runs
//!  if (odd) { self.c = c; } read(c);                 two: both may run
//!  while (more) { self.c = c; }                      two: the body runs again
//! ```
//!
//! Entry: one function. Exit: the ids of its surrendered parameters no run
//! mentions twice, which errs towards a leak for every other shape.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::ParamId;
use axle_hir_core::verdict::ContainerMove;

use axle_hir::expr::{HirConditional, HirExpr, HirExprKind, HirMatch};
use axle_hir::program::{HirFunction, HirParameter};
use axle_hir::stmt::{HirElseRef, HirIfStmt, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

/// The parameters of one body its caller gave up and no run names twice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SoleUseParams {
    ids: HashSet<ParamId>,
}

impl SoleUseParams {
    /// Among the `own` parameters of `function`.
    pub fn owned(function: &HirFunction) -> Self {
        Self::named_once(function, function.own_params())
    }

    /// Among those and the ones a container's body consumes by contract.
    pub fn owned_or_consumed(function: &HirFunction) -> Self {
        let consumed = function
            .params
            .iter()
            .filter(|param| param.container_move == ContainerMove::Consumes);
        Self::named_once(function, function.own_params().chain(consumed))
    }

    fn named_once<'f>(
        function: &HirFunction,
        surrendered: impl Iterator<Item = &'f HirParameter>,
    ) -> Self {
        let mentions = Mentions::in_part(|body| walk_hir_function(body, function));
        let ids = surrendered
            .map(|param| param.id)
            .filter(|id| mentions.counts.get(id) == Some(&1))
            .collect();
        Self { ids }
    }

    /// The parameters, by id.
    pub fn ids(&self) -> &HashSet<ParamId> {
        &self.ids
    }
}

/// How often one run of a part of the body may name each parameter, at most.
#[derive(Default)]
struct Mentions {
    counts: HashMap<ParamId, u32>,
}

impl Mentions {
    /// The mentions of the part `walk` visits, apart from the rest.
    fn in_part(walk: impl FnOnce(&mut Self)) -> Self {
        let mut part = Self::default();
        walk(&mut part);
        part
    }

    /// `later` runs too, after what is counted here.
    fn then(&mut self, later: &Self) {
        for (param, count) in &later.counts {
            *self.counts.entry(*param).or_insert(0) += count;
        }
    }

    /// Either this part runs or `other` does.
    #[must_use]
    fn or(mut self, other: Self) -> Self {
        for (param, count) in other.counts {
            let most = self.counts.entry(param).or_insert(0);
            *most = count.max(*most);
        }
        self
    }

    /// A part that may run again.
    fn repeated(&mut self, walk: impl FnOnce(&mut Self)) {
        let turn = Self::in_part(walk);
        self.then(&turn);
        self.then(&turn);
    }

    fn branch(&mut self, choice: &HirIfStmt) {
        self.visit_expr(&choice.condition);
        let taken = Self::in_part(|part| part.visit_block(&choice.then_block));
        let otherwise = Self::in_part(|part| match choice.else_branch() {
            Some(HirElseRef::Block(block)) => part.visit_block(block),
            Some(HirElseRef::ElseIf(chained)) => part.visit_stmt(chained),
            None => {}
        });
        self.then(&taken.or(otherwise));
    }

    fn ternary(&mut self, choice: &HirConditional) {
        self.visit_expr(&choice.cond);
        let taken = Self::in_part(|part| part.visit_expr(&choice.then_expr));
        let otherwise = Self::in_part(|part| part.visit_expr(&choice.else_expr));
        self.then(&taken.or(otherwise));
    }

    /// Every guard may run before the one arm that does.
    fn arms(&mut self, selection: &HirMatch) {
        self.visit_expr(&selection.scrutinee);
        let mut any_arm = Self::default();
        for arm in &selection.arms {
            if let Some(guard) = &arm.guard {
                self.visit_expr(guard);
            }
            any_arm = any_arm.or(Self::in_part(|part| part.visit_expr(&arm.body)));
        }
        self.then(&any_arm);
    }
}

impl HirVisit for Mentions {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::If(choice) = &stmt.kind {
            return self.branch(choice);
        }
        match stmt.kind.as_loop().is_some() {
            true => self.repeated(|turn| walk_hir_stmt(turn, stmt)),
            false => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(id) = &expr.kind {
            *self.counts.entry(*id).or_insert(0) += 1;
        }
        if let HirExprKind::Ternary(choice) = &expr.kind {
            return self.ternary(choice);
        }
        if let HirExprKind::Match(selection) = &expr.kind {
            return self.arms(selection);
        }
        match matches!(expr.kind, HirExprKind::Closure(_)) {
            true => self.repeated(|call| walk_hir_expr(call, expr)),
            false => walk_hir_expr(self, expr),
        }
    }
}

#[cfg(test)]
#[path = "sole_use_params_tests.rs"]
mod tests;
