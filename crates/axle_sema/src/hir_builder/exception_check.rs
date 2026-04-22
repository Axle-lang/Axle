//! HIR-based checked-exception analysis (E0005).
//!
//! Replaces the AST-walking `analyzer::pass4_exceptions` (audit V4
//! §18 Phase G.4). For each function, verifies that every call to a
//! callee that declares `throws X` is either:
//!
//! 1. Wrapped in a `try-catch` whose catch clause covers `X`, or
//! 2. Inside a function that also declares `throws X`.
//!
//! Reports [`ErrorCode::E0005`] otherwise.
//!
//! Works only for `HirCallTarget::Function(id)` — method calls,
//! constructor invocations via `new`, and import calls are not yet
//! covered (matches the legacy scope).
//!
//! Audit v5 Phase J / §17: replaces the hand-rolled ~200-line walker
//! with a `HirVisit` implementation. Recursion into sub-expressions
//! / sub-blocks is delegated to `walk_hir_*`; only the two arms that
//! need custom logic (`HirStmtKind::TryCatch` for stack push/pop and
//! `HirExprKind::Call` for coverage checking) are overridden.

use crate::error::{ErrorCode, SemanticError};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef,
    TypeId,
};
use std::collections::HashSet;

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        let own: HashSet<String> = f
            .throws
            .iter()
            .filter_map(|t| type_name(program, t))
            .collect();
        let mut visitor = ExceptionVisitor {
            program,
            own: &own,
            catch_stack: Vec::new(),
            errors,
        };
        visitor.visit_block(&f.body);
    }
}

struct ExceptionVisitor<'a> {
    program: &'a HirProgram,
    own: &'a HashSet<String>,
    catch_stack: Vec<HashSet<String>>,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for ExceptionVisitor<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::TryCatch(tc) = &stmt.kind {
            // Push the set of exception class names the try covers,
            // walk the try body + each catch body with that set
            // visible to `visit_expr`, then pop.
            let caught: HashSet<String> = tc
                .catches
                .iter()
                .filter_map(|c| type_name(self.program, &c.exception_type))
                .collect();
            self.catch_stack.push(caught);
            walk_hir_block(self, &tc.try_block);
            for c in &tc.catches {
                walk_hir_block(self, &c.body);
            }
            self.catch_stack.pop();
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::Function(fid) = &c.target {
                if let Some(callee) = self.program.functions.get(fid.0 as usize) {
                    for thrown in &callee.throws {
                        if let Some(name) = type_name(self.program, thrown) {
                            if !is_covered(&name, self.own, &self.catch_stack) {
                                self.errors.push(SemanticError::new(
                                    ErrorCode::E0005,
                                    format!(
                                        "Call to `{}` may throw `{}`, which is neither \
                                         caught nor declared in this function's \
                                         `throws` clause.",
                                        callee.name, name
                                    ),
                                    expr.span,
                                ));
                            }
                        }
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

fn is_covered(thrown: &str, own: &HashSet<String>, catch_stack: &[HashSet<String>]) -> bool {
    own.contains(thrown) || catch_stack.iter().any(|frame| frame.contains(thrown))
}

/// Map a `HirType` representing an exception type to the class name
/// that appears in throws / catches. Peels through HeapOwned /
/// HeapShared / Borrow wrappers that sema sometimes adds around the
/// underlying `User(TypeId)` — matches the legacy `type_name` helper
/// on `AxleType::Named`.
fn type_name(program: &HirProgram, ty: &HirType) -> Option<String> {
    match ty {
        HirType::User(id) => class_name(program, *id),
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) | HirType::Borrow(inner) => {
            type_name(program, inner)
        }
        _ => None,
    }
}

fn class_name(program: &HirProgram, id: TypeId) -> Option<String> {
    let (_, def) = program.types.iter().find(|(tid, _)| *tid == id)?;
    match def {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Interface { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => Some(name.clone()),
    }
}
