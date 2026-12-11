//! The two names the last-use rules are stated in: what a launch argument
//! reads, and whether the block it sits in may run again. Read by the rules
//! (`last_use`) and by the walks that answer them (`appearances`).

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind};

/// What a launch argument names: a local, or an `own` parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Binding {
    Local(LocalId),
    Param(ParamId),
}

impl Binding {
    /// The binding `expr` reads, when it reads one.
    pub(super) fn read_by(expr: &HirExpr) -> Option<Self> {
        match expr.kind {
            HirExprKind::Local(local) => Some(Self::Local(local)),
            HirExprKind::Param(param) => Some(Self::Param(param)),
            _ => None,
        }
    }

    pub(super) fn is_read_by(self, expr: &HirExpr) -> bool {
        Self::read_by(expr) == Some(self)
    }

    pub(super) fn is_written_by(self, lvalue: &HirLValue) -> bool {
        match (self, lvalue) {
            (Self::Local(local), HirLValue::Local(written)) => local == *written,
            (Self::Param(param), HirLValue::Param(written)) => param == *written,
            (Self::Local(_) | Self::Param(_), _) => false,
        }
    }

    pub(super) fn is_captured_from(self, source: &CaptureSource) -> bool {
        match (self, source) {
            (Self::Local(local), CaptureSource::Local(captured)) => local == *captured,
            (Self::Param(param), CaptureSource::Param(captured)) => param == *captured,
            (Self::Local(_) | Self::Param(_), _) => false,
        }
    }
}

/// Whether the block a launch sits in runs at most once per call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockScope {
    /// No enclosing loop: the launch runs once, or not at all.
    Once,
    /// Inside a loop or a deferred statement: the launch may run again.
    Repeating,
}

impl BlockScope {
    /// The scope of the blocks nested in `stmt`, itself in `self`.
    pub(super) fn within(self, stmt: &HirStmt) -> Self {
        match (self, &stmt.kind) {
            (Self::Repeating, _) => Self::Repeating,
            (
                Self::Once,
                HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::ForOf(_)
                | HirStmtKind::Defer(_),
            ) => Self::Repeating,
            (Self::Once, _) => Self::Once,
        }
    }
}
