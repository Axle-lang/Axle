//! `return c ? a : b;` becomes one `return` per arm, and so does a returned
//! `match`.
//!
//! An exit releases every object it does not hand out. A `return` that picks
//! between two objects is one exit with two answers, so whatever it releases is
//! wrong for one of them: `a` leaves on one path and is owed a release on the
//! other. Split, each path is an exit of its own, and the rules that decide an
//! `if` with two `return`s decide it with nothing to add.
//!
//! ```text
//! return c ? a : b;          if (c) { return a; } else { return b; }
//!        │                            │                   │
//!   one exit: keeps a and b      releases b           releases a
//! ```
//!
//! An arm that is a choice is split in turn. A function that ends on a value
//! rather than on a `return` leaves by that value, and is read the same way.
//!
//! Two choices are left whole:
//!
//! - one whose result names no storage: no exit owes anything for it, and one
//!   expression is what the arithmetic folds and the vectoriser read;
//! - a `match` an arm of which hands out what its pattern bound
//!   (`Full(node) => node`): as the value of the arm it takes the payload out of
//!   its enum, and as a `return` it would be a payload the enum still owns.
//!
//! Entry: the program as lowered, with the copy of a function a `spawn` runs
//! beside the function. Exit: every other choice either one returns has one
//! `return` per arm. Runs ahead of every row that reads a function's
//! return paths, so all of them read the same ones.

use std::mem;

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchArm};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function_mut, walk_hir_stmt_mut, HirVisitMut};

/// Give every arm of a returned choice its own `return`.
pub(crate) fn run(program: &mut HirProgram) {
    let mut functions = mem::take(&mut program.functions);
    let mut ids = program.take_node_id_allocator();

    let mut choices = ReturnedChoices {
        program,
        ids: &mut ids,
    };
    for function in functions.iter_mut().filter(|f| f.reads_as_written()) {
        choices.visit_function(function);
    }
    program.functions = functions;
    program.restore_node_id_allocator(ids);
}

struct ReturnedChoices<'a> {
    /// The types, which say whether a result names storage. Its function table is
    /// out while the bodies are rewritten.
    program: &'a HirProgram,
    /// Names the block a `match` arm becomes.
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for ReturnedChoices<'_> {
    fn visit_function(&mut self, function: &mut HirFunction) {
        let body = &mut function.body;

        if let Some(value) = body.result.take_if(|value| self.is_split(value)) {
            body.stmts.push(returned(*value));
        }
        walk_hir_function_mut(self, function);
    }

    /// The rewritten statement is walked, not the written one: an arm that is a
    /// choice has become a `return` of its own.
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::Return(value) = &mut stmt.kind {
            if let Some(value) = value.take_if(|value| self.is_split(value)) {
                stmt.kind = self.one_return_per_arm(value);
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

impl ReturnedChoices<'_> {
    fn is_split(&self, value: &HirExpr) -> bool {
        let is_choice = match &value.kind {
            HirExprKind::Ternary(_) => true,
            HirExprKind::Match(matched) => !matched.arms.iter().any(hands_out_what_it_bound),
            _ => false,
        };
        is_choice && !self.program.names_no_storage(&value.ty)
    }

    /// The statement that leaves by each arm of `value`; a value that is no
    /// choice leaves whole.
    fn one_return_per_arm(&mut self, value: HirExpr) -> HirStmtKind {
        match value.kind {
            HirExprKind::Ternary(choice) => HirStmtKind::If(HirIfStmt {
                condition: *choice.cond,
                then_block: returning(*choice.then_expr),
                else_arm: Some(HirElse::Block(returning(*choice.else_expr))),
            }),
            HirExprKind::Match(matched) => HirStmtKind::Expression(HirExpr {
                ty: HirType::Unit,
                kind: HirExprKind::Match(self.returning_from_each_arm(matched)),
                ..value
            }),
            kind => HirStmtKind::Return(Some(HirExpr { kind, ..value })),
        }
    }

    fn returning_from_each_arm(&mut self, matched: HirMatch) -> HirMatch {
        let arms = matched.arms.into_iter().map(|arm| HirMatchArm {
            body: HirExpr::new(
                self.ids.fresh(),
                arm.body.span,
                HirType::Unit,
                HirExprKind::Block(Box::new(returning(arm.body))),
            ),
            ..arm
        });

        HirMatch {
            arms: arms.collect(),
            scrutinee: matched.scrutinee,
        }
    }
}

/// Whether the value of `arm` is, or lies in, a payload its pattern bound.
fn hands_out_what_it_bound(arm: &HirMatchArm) -> bool {
    let bound = arm.pattern.bound_locals();

    arm.body
        .value_leaves_through_casts()
        .into_iter()
        .filter_map(|value| value.root_binding()?.local())
        .any(|local| bound.contains(&local))
}

/// The statement that leaves by `value`. An arm that never gives one
/// (`0 => exit(2)`) has nothing to return: it is run, and leaves by itself.
fn returned(value: HirExpr) -> HirStmt {
    let span = value.span;
    let leaving = match value.leaves_join() {
        true => HirStmtKind::Expression(value),
        false => HirStmtKind::Return(Some(value)),
    };
    HirStmt::new(leaving, span)
}

fn returning(arm: HirExpr) -> HirBlock {
    let span = arm.span;
    HirBlock::new(vec![returned(arm)], span)
}

#[cfg(test)]
#[path = "returned_choice_tests.rs"]
mod tests;
