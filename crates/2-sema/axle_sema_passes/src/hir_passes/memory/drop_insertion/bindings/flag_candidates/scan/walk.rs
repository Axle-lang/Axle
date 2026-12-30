//! The walk that feeds the scan: what each statement, block and expression of
//! the untouched body tells it.
//!
//! Role: the order the scan's notes are taken in. A statement's own value is
//! noted before the exit the statement is, and a block's result before the
//! block closes, so a move is never counted after the exit that skips it.

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::Scan;
use crate::hir_passes::memory::drop_insertion::bindings::flag_candidates::joins::CopyStore;
use crate::hir_passes::memory::drop_insertion::bindings::flag_candidates::parted::ValueExit;
use crate::hir_passes::memory::drop_insertion::bindings::release_by_name::ReleaseByName;

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.parting.enter_statement();
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.note_declaration(decl);
        }
        if let HirStmtKind::ForLoop(header) = &stmt.kind {
            self.note_loop_header(header);
        }
        if let HirStmtKind::Free(operand) = &stmt.kind {
            if let Some(local) = operand.peel_to_local() {
                self.dropped_at.entry(local).or_default().insert(self.depth);
            }
        }
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            self.note_statement(expr);
            self.note_statement_copy(expr);
            self.note_statement_store_depth(expr);
        }
        if let HirStmtKind::VariableDecl(HirVariableDecl {
            init: Some(init), ..
        }) = &stmt.kind
        {
            self.note_spine_moves(init);
        }
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.note_spine_moves(value);
            self.parting.note_exit_value(value);
            self.parting.note_value_leaving_by(value, ValueExit::Return);
        }
        if let HirStmtKind::Throw(thrown) = &stmt.kind {
            self.parting
                .note_value_leaving_by(&thrown.value, ValueExit::Throw);
        }
        self.note_exits_of_statement(stmt);
        walk_hir_stmt(self, stmt);
    }

    fn visit_block(&mut self, block: &HirBlock) {
        self.depth += 1;
        if let Some(result) = &block.result {
            self.note_statement(result);
            if self.depth == 1 {
                self.parting.note_exit_value(result);
            }
        }
        walk_hir_block(self, block);
        if let Some(result) = &block.result {
            self.note_exits_of_block_result(result);
        }
        self.depth -= 1;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        for door in self.doors.at(expr) {
            *self.moves_anywhere.entry(door.local).or_default() += 1;
        }
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(target) = &assign.target {
                *self.stores.entry(*target).or_default() += 1;
                self.note_store_under_a_choice(*target, &assign.value);
                if self.results.release_by_name(&assign.value) != ReleaseByName::ServesNothing {
                    self.unowned_starts.note_owned_store(*target);
                }
                let owner = self.owner_of_stored(&assign.value);
                self.parting.note_store(*target, owner);
                let lent = self.may_name_existing_storage(&assign.value);
                if lent {
                    self.borrowed_stores.insert(*target);
                }
                match self.results.local_that_is(&assign.value) {
                    Some(source) => self.copy_stores.push(CopyStore {
                        target: *target,
                        source,
                    }),
                    None if lent => {
                        self.loans.insert(*target);
                    }
                    None => {}
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}
