//! The parameters a body puts where the store-away scan does not follow them.
//!
//! The scan names what it recognises: a store, a hand-over, a launch. A value
//! thrown, captured or given back is none of these, nor is one put inside another
//! that stays in the frame (`let s = Slot::Full(n);`), and its row stays at
//! [`Keep::Nothing`]. That is the right answer for a borrowed parameter, whose caller
//! releases it either way, and a wrong one for whoever asks if an `own` parameter
//! **died in the call**.
//!
//! So this walk runs the other way round. It lists the positions that only read
//! a value, or that the scan has already recorded, and raises every parameter met
//! anywhere else to [`Keep::Unfollowed`].
//!
//! # Which way it errs
//!
//! A position missing from the list raises the rung, which withholds a
//! diagnostic. One listed wrongly would refuse a program that reads an object
//! still alive.

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

use super::{Keep, Scan};

/// The walk over one body, writing into the flows its [`Scan`] resolves.
pub(super) struct UnfollowedUses<'s, 'a> {
    pub(super) scan: &'s mut Scan<'a>,
}

impl UnfollowedUses<'_, '_> {
    /// `value` sits where it is only read, or where the scan recorded it: a bare
    /// name there raises nothing, and anything else is walked for what it holds.
    fn read_or_recorded(&mut self, value: &HirExpr) {
        match self.scan.is_a_slot(value) {
            true => value
                .peeled_statements()
                .into_iter()
                .for_each(|stmt| self.visit_stmt(stmt)),
            false => self.visit_expr(value),
        }
    }

    fn all_recorded(&mut self, values: &[HirExpr]) {
        for value in values {
            self.read_or_recorded(value);
        }
    }
}

impl HirVisit for UnfollowedUses<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let Some(released) = stmt.kind.released_object() {
            self.read_or_recorded(released);
            return;
        }
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    self.read_or_recorded(init);
                }
            }
            HirStmtKind::Expression(value) => self.read_or_recorded(value),
            HirStmtKind::FreeArray { ptr, .. } => self.read_or_recorded(ptr),
            HirStmtKind::SuperCall(call) => self.all_recorded(&call.args),
            HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.scan.is_a_slot(expr) {
            self.scan.keep(expr, Keep::Unfollowed);
            return;
        }
        match &expr.kind {
            HirExprKind::Field(field) | HirExprKind::SafeField(field) => {
                self.read_or_recorded(&field.receiver)
            }
            HirExprKind::Index(index) => {
                self.read_or_recorded(&index.receiver);
                self.visit_expr(&index.idx);
            }
            HirExprKind::ArrayLen(len) => self.read_or_recorded(&len.receiver),
            HirExprKind::CmpBinary(cmp) => {
                self.read_or_recorded(&cmp.lhs);
                self.read_or_recorded(&cmp.rhs);
            }
            // The object moves into a counted block, so the one given is gone.
            HirExprKind::ShareOwned(inner) => self.read_or_recorded(inner),
            HirExprKind::Assign(assign) => {
                self.visit_lvalue(&assign.target);
                self.read_or_recorded(&assign.value);
            }
            HirExprKind::Call(call) => {
                self.visit_call_target(&call.target);
                self.all_recorded(&call.args);
            }
            // An unlisted node is walked, which raises the rung of what it holds: the
            // safe answer for a variant nobody placed.
            _ => match expr.allocation_ctor_fid() {
                Some(_) => self.all_recorded(expr.allocation_args().unwrap_or_default()),
                None => walk_hir_expr(self, expr),
            },
        }
    }

    fn visit_lvalue(&mut self, place: &HirLValue) {
        match place {
            HirLValue::Field { receiver, .. } => self.read_or_recorded(receiver),
            HirLValue::Index { receiver, idx, .. } => {
                self.read_or_recorded(receiver);
                self.visit_expr(idx);
            }
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {
                walk_hir_lvalue(self, place)
            }
        }
    }
}
