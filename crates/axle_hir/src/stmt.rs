//! Placeholder for HirStmt / HirBlock — will be defined in H.5.
//!
//! This module exists only so `expr::HirExprKind::Block` and
//! `AsyncBlock` can reference `HirBlock`. The full `HirStmt`
//! enumeration lands in the next commit.

use axle_common::Span;

/// A block of statements — a list plus its source range.
///
/// The statements vector is intentionally typed as `Vec<HirStmt>`;
/// `HirStmt` is declared as a unit placeholder here and replaced by
/// the real enum in the next commit.
#[derive(Debug, Clone)]
pub struct HirBlock {
    pub stmts: Vec<HirStmt>,
    pub span: Span,
}

impl HirBlock {
    pub fn empty(span: Span) -> Self {
        Self {
            stmts: Vec::new(),
            span,
        }
    }
}

/// Placeholder — full definition arrives in H.5. Carrying a dummy
/// unit payload so that references from `HirExpr` compile.
#[derive(Debug, Clone)]
pub struct HirStmt {
    pub span: Span,
}
