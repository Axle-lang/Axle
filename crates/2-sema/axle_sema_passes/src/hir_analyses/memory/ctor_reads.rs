//! Whether a constructor statement reads state the constructor has not written.
//!
//! Without the zero-fill, a field nobody has written yet holds allocator
//! garbage, so the verdict "this constructor writes every field" is only worth
//! anything if nothing reads a field before its write. `self.runs = self.runs + 1`
//! is a write that depends on the zero-fill; a call on `self` may reach an
//! override that reads any field.
//!
//! Entry: a statement or expression of a constructor body, the fields written so
//! far, and the constructor's `self` parameter. Exit: `true` when it uses `self`
//! for anything but reading a field already written (a write target, a read of a
//! written field). A `true` answer withdraws the verdict, which costs a memset
//! and never a wrong answer.

use axle_hir_core::ids::ParamId;
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};

/// Which fields a constructor has written so far, and what `self` is called in it.
pub(super) struct WrittenFields<'a> {
    /// One flag per field, in layout order.
    pub(super) written: &'a [bool],
    /// The constructor's `self` parameter.
    pub(super) self_param: ParamId,
}

impl WrittenFields<'_> {
    /// `true` when `stmt` uses `self` beyond writing a field or reading one
    /// already written.
    pub(super) fn stmt_reads_unwritten_state(&self, stmt: &HirStmt) -> bool {
        let mut probe = SelfStateProbe {
            fields: self,
            escaped: false,
        };
        probe.visit_stmt(stmt);
        probe.escaped
    }

    /// The same question for a single expression.
    pub(super) fn expr_reads_unwritten_state(&self, expr: &HirExpr) -> bool {
        let mut probe = SelfStateProbe {
            fields: self,
            escaped: false,
        };
        probe.visit_expr(expr);
        probe.escaped
    }

    fn is_self(&self, expr: &HirExpr) -> bool {
        match &expr.kind {
            HirExprKind::SelfExpr => true,
            HirExprKind::Param(id) => *id == self.self_param,
            _ => false,
        }
    }

    /// `true` when reading field `index` of `self` is not yet safe.
    fn is_unwritten(&self, index: FieldIndex) -> bool {
        !self.written.get(index.index()).copied().unwrap_or(false)
    }

    /// `true` when `target` is a field of `self` that is not written yet.
    fn targets_unwritten_self_field(&self, target: &HirLValue) -> bool {
        match target {
            HirLValue::Field {
                receiver, index, ..
            } => self.is_self(receiver) && self.is_unwritten(*index),
            _ => false,
        }
    }
}

/// Flags the first use of `self` that reads unwritten state.
struct SelfStateProbe<'a> {
    fields: &'a WrittenFields<'a>,
    escaped: bool,
}

impl HirVisit for SelfStateProbe<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Field(field) if self.fields.is_self(&field.receiver) => {
                if self.fields.is_unwritten(field.index) {
                    self.escaped = true;
                }
                return;
            }
            HirExprKind::Compound(compound)
                if self.fields.targets_unwritten_self_field(&compound.target) =>
            {
                self.escaped = true;
                return;
            }
            HirExprKind::IncDec(step) if self.fields.targets_unwritten_self_field(&step.target) => {
                self.escaped = true;
                return;
            }
            _ => {}
        }
        if self.fields.is_self(expr) {
            self.escaped = true;
            return;
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Field { receiver, .. } = lvalue {
            if self.fields.is_self(receiver) {
                return;
            }
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if matches!(source, CaptureSource::SelfRecv) {
            self.escaped = true;
        }
    }
}
