//! Constructors and shape queries on [`HirBlock`].
//!
//! A property of a block — whether it is one assignment, whether its tail can
//! be read as a statement — lives here so two passes asking the same
//! question get one answer. The block type itself is declared in the parent.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use crate::expr::{HirAssignExpr, HirExpr, HirExprKind};

use super::{HirBlock, HirStmt, HirStmtKind};

impl HirBlock {
    /// Make `value` what the block yields. A `Unit` one is its last statement:
    /// there is nothing to yield.
    pub fn end_with(&mut self, value: HirExpr) {
        match value.ty == HirType::Unit {
            true => {
                let span = value.span;
                let last = HirStmt::new(HirStmtKind::Expression(value), span);
                self.stmts.push(last);
            }
            false => self.result = Some(Box::new(value)),
        }
    }

    /// The assignment a block holds when it is exactly one expression
    /// statement and no tail expression, or `None` for any other shape.
    ///
    /// The shape of the *body*, not of the target: the caller still decides
    /// whether the assignment it gets is the one it wants. A property of the
    /// block, not of an analysis, which is why it lives here — two passes
    /// asking "is this body one assignment?" must get one answer.
    pub fn single_assign(&self) -> Option<&HirAssignExpr> {
        if self.stmts.len() != 1 || self.result.is_some() {
            return None;
        }
        let HirStmtKind::Expression(e) = &self.stmts[0].kind else {
            return None;
        };
        let HirExprKind::Assign(a) = &e.kind else {
            return None;
        };
        Some(a)
    }

    /// Whether the block owns something whose lifetime ends with it: a binding,
    /// a deferred action or a tail value. A block that owns nothing is only a
    /// grouping, and its statements can sit in the enclosing list without any
    /// teardown moving.
    pub fn owns_scope_state(&self) -> bool {
        self.result.is_some() || self.stmts.iter().any(|stmt| stmt.kind.owns_scope_state())
    }

    /// An empty statement-position block (no statements, no tail
    /// expression) carrying `span`.
    pub fn empty(span: Span) -> Self {
        Self {
            stmts: Vec::new(),
            result: None,
            span,
        }
    }

    /// A statement-position block holding `stmts` with no tail
    /// expression (its value is `Unit`).
    pub fn new(stmts: Vec<HirStmt>, span: Span) -> Self {
        Self {
            stmts,
            result: None,
            span,
        }
    }

    /// Construct a block with a trailing expression.
    pub fn with_result(stmts: Vec<HirStmt>, result: HirExpr, span: Span) -> Self {
        Self {
            stmts,
            result: Some(Box::new(result)),
            span,
        }
    }

    /// Move the tail expression onto the end of `stmts` when `is_store` accepts
    /// it, so the statement walk reaches it.
    ///
    /// The lowering lifts a block's last expression into `result` whether or not
    /// a `;` follows it, so `if (c) { a = b; }` parks its store where a pass
    /// reacting to statement shapes cannot see it. An assignment is typed by its
    /// target, not `Unit`: once moved, the block no longer yields the stored
    /// value, which is sound only where nobody reads the block's value. The
    /// predicate is the caller's proof that the store is one it owns; a block in
    /// value position is the case it must refuse.
    pub fn settle_result_as_statement(&mut self, is_store: impl FnOnce(&HirExpr) -> bool) {
        if !self.result.as_deref().is_some_and(is_store) {
            return;
        }
        if let Some(result) = self.result.take() {
            let span = result.span;
            self.stmts
                .push(HirStmt::new(HirStmtKind::Expression(*result), span));
        }
    }
}
