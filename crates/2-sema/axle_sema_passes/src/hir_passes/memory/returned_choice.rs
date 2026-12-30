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

use axle_hir::build::NodeBuilder;
use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function_mut, walk_hir_stmt_mut, HirVisitMut};

use super::arm_ends::ArmEnds;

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
            let leaving = self.end_of_arm(*value);
            body.stmts.push(leaving);
        }
        walk_hir_function_mut(self, function);
    }

    /// The rewritten statement is walked, not the written one: an arm that is a
    /// choice has become a `return` of its own.
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::Return(value) = &mut stmt.kind {
            if let Some(value) = value.take_if(|value| self.is_split(value)) {
                stmt.kind = self.take_from_each_arm(value);
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

impl NodeBuilder for ReturnedChoices<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl ArmEnds for ReturnedChoices<'_> {
    fn take(&mut self, value: HirExpr) -> HirStmtKind {
        HirStmtKind::Return(Some(value))
    }
}

impl ReturnedChoices<'_> {
    fn is_split(&self, value: &HirExpr) -> bool {
        value.arms_that_end_apart().is_some() && !self.program.names_no_storage(&value.ty)
    }
}

#[cfg(test)]
#[path = "returned_choice_tests.rs"]
mod tests;
