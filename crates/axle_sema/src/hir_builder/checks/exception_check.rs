//! HIR-based checked-exception analysis (E0005).
//!
//! For each function, verifies that every call to a callee that
//! declares `throws X` is either:
//!
//! 1. Wrapped in a `try-catch` whose catch clause covers `X`, or
//! 2. Inside a function that also declares `throws X`.
//!
//! Reports [`ErrorCode::E0005`] otherwise.
//!
//! Covers `HirCallTarget::Function`, `Method`, and `Constructor`.
//! `Builtin`, `Lambda`, and `Import` targets do not carry a
//! checked-throws clause yet.
//!
//! Implemented as a `HirVisit`: recursion into sub-expressions /
//! sub-blocks is delegated to `walk_hir_*`; only the two arms that
//! need custom logic (`HirStmtKind::TryCatch` for stack push/pop and
//! `HirExprKind::Call` for coverage checking) are overridden.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType,
    HirTypeDef, TypeId, TypeIndices,
};
use std::collections::HashSet;

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let indices = TypeIndices::compute(program);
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
            indices: &indices,
            own: &own,
            catch_stack: Vec::new(),
            errors,
        };
        visitor.visit_block(&f.body);
    }
}

struct ExceptionVisitor<'a> {
    program: &'a HirProgram,
    indices: &'a TypeIndices<'a>,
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
            if let Some(fid) = self.callee_fid(&c.target) {
                if let Some(callee) = self.program.functions.get(fid.0 as usize) {
                    for thrown in &callee.throws {
                        if let Some(name) = type_name(self.program, thrown) {
                            if !is_covered(&name, self.own, &self.catch_stack) {
                                self.errors
                                    .push(SemanticError::unhandled_exception_from_call(
                                        &callee.name,
                                        &name,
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

impl<'a> ExceptionVisitor<'a> {
    /// Map a [`HirCallTarget`] to the [`FunctionId`] backing it
    /// when the callee carries a checked-throws clause we can
    /// inspect. Returns `None` for `Builtin` / `Lambda` / `Import`
    /// (no static signature) or when the requested method index
    /// is out of range — those targets behave as throws-free.
    fn callee_fid(&self, target: &HirCallTarget) -> Option<FunctionId> {
        match target {
            HirCallTarget::Function(fid) => Some(*fid),
            HirCallTarget::Method { class, method } => {
                if let HirTypeDef::Class { methods, .. } = self.program.type_def(*class) {
                    methods.get(method.0 as usize).copied()
                } else {
                    None
                }
            }
            HirCallTarget::Constructor(class) => self.indices.constructors.get(class).copied(),
            HirCallTarget::Builtin(_) | HirCallTarget::Lambda(_) | HirCallTarget::Import(_) => None,
        }
    }
}

fn is_covered(thrown: &str, own: &HashSet<String>, catch_stack: &[HashSet<String>]) -> bool {
    own.contains(thrown) || catch_stack.iter().any(|frame| frame.contains(thrown))
}

/// Map a `HirType` representing an exception type to the class name
/// that appears in throws / catches. Peels through HeapOwned /
/// HeapShared / Borrow / Nullable / ArenaRef wrappers that sema
/// sometimes adds around the underlying `User(TypeId)` so a
/// `throws SomeException?` clause matches a `catch (SomeException)`
/// shape (L02 in `.claude/docs/limitations.md` — the previous
/// implementation stopped at HeapOwned / HeapShared / Borrow only,
/// missing Nullable wrappers around throwables).
fn type_name(program: &HirProgram, ty: &HirType) -> Option<String> {
    match ty {
        HirType::User(id) => class_name(program, *id),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::ArenaRef(inner, _) => type_name(program, inner),
        _ => None,
    }
}

fn class_name(program: &HirProgram, id: TypeId) -> Option<String> {
    // O(1) `type_def` instead of linear `find`.
    if (id.0 as usize) >= program.types.len() {
        return None;
    }
    match program.type_def(id) {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Interface { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => Some(name.clone()),
    }
}
