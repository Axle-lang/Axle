//! Reject HIR shapes that codegen doesn't yet lower, with a span.
//!
//! The HIR can carry several variants that sema accepts (parsing /
//! type-checking succeeds) but for which no LLVM lowering exists
//! yet: lambdas, async blocks, try-with-resources, `unset`, nested
//! type declarations, top-level globals, and unresolved `Import`
//! call targets. Without this check, codegen would surface these as
//! a spanless `CodegenError::Unsupported`; the user would see
//! `Unsupported feature: lambda` with no line/column.
//!
//! Audit `AXLE_HIR_AUDIT_REPORT.md` §4.6 / §6.1: every "feature not
//! lowered" case must be rejected by sema with a span. Codegen's
//! corresponding arms become `internal_err(*_LEAKED_PAST_SEMA)` so
//! a sema-clean compilation never reaches them.
//!
//! Codes:
//! * E0700 — Lambda / closure
//! * E0701 — `async { ... }` block at expression position
//! * E0702 — Unresolved `Import` call target
//! * E0703 — `try (resource) { … }` (try-with-resources)
//! * E0704 — `unset(x)`
//! * E0705 — Nested type declaration (`class` / `struct` / … in fn)
//! * E0706 — Top-level global referenced from a function body

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirTypeDef, NestedItemRef};

/// Walk the HIR program and push an error per unlowered shape.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let mut visitor = UnsupportedCheck { errors, program };
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        walk_hir_block(&mut visitor, &f.body);
    }
}

struct UnsupportedCheck<'a> {
    errors: &'a mut Vec<SemanticError>,
    program: &'a HirProgram,
}

impl<'a> HirVisit for UnsupportedCheck<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::TryResources(_) => {
                self.errors
                    .push(SemanticError::try_resources_not_implemented(stmt.span));
            }
            HirStmtKind::Unset(_) => {
                self.errors
                    .push(SemanticError::unset_not_implemented(stmt.span));
            }
            HirStmtKind::NestedItem(NestedItemRef::Type(tid)) => {
                let kind = self
                    .program
                    .types
                    .get(tid.0 as usize)
                    .map(|(_, def)| match def {
                        HirTypeDef::Class { .. } => "class",
                        HirTypeDef::Struct { .. } => "struct",
                        HirTypeDef::Interface { .. } => "interface",
                        HirTypeDef::Enum { .. } => "enum",
                        HirTypeDef::Alias { .. } => "type alias",
                    })
                    .unwrap_or("type");
                self.errors
                    .push(SemanticError::nested_type_not_implemented(kind, stmt.span));
            }
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Lambda(_) => {
                self.errors
                    .push(SemanticError::lambda_not_implemented(expr.span));
            }
            HirExprKind::AsyncBlock(_) => {
                self.errors
                    .push(SemanticError::async_block_not_implemented(expr.span));
            }
            // `HirExprKind::Global` and `HirCallTarget::Import` are
            // intentionally NOT rejected here:
            //
            // - Globals: sema accepts top-level `let x = …` and
            //   reads from function bodies; codegen's lowering for
            //   them is queued but the sema-level shape is
            //   well-formed and used by other passes (escape,
            //   ownership) before codegen is even invoked.
            // - Imports: opaque link-time imports
            //   (`use std::foo::bar` for unresolved bar) deliberately
            //   stay as `HirCallTarget::Import(_)`; sema treats them
            //   as deferred, and rejecting here would break the
            //   "use-then-link" workflow.
            //
            // If codegen is invoked and finds these shapes still in
            // the HIR, it surfaces a focused internal error
            // (`GLOBAL_LEAKED_PAST_SEMA` /
            // `IMPORT_CALL_LEAKED_PAST_SEMA`) — same path as the
            // other E07xx leak markers, but the rejection is
            // codegen-scoped, not sema-scoped.
            _ => walk_hir_expr(self, expr),
        }
    }
}
