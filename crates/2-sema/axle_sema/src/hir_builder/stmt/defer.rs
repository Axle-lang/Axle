//! `defer <stmt>` — the deferred statement is lowered where it is written, and
//! `drop_insertion` splices it into the HIR at every exit of the scope, so the
//! lowering here decides nothing but the boxed inner statement.

use axle_ast::Statement as AstStatement;
use axle_diagnostics::Span;
use axle_hir::{HirStmt, HirStmtKind};

use super::convert_statement;
use crate::hir_builder::ctx::LowerCtx;

pub(crate) fn defer(ctx: &mut LowerCtx, inner: &AstStatement, span: Span) -> HirStmt {
    let inner_hir = Box::new(convert_statement(ctx, inner));
    HirStmt::new(HirStmtKind::Defer(inner_hir), span)
}
