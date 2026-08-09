//! Reject HIR shapes that codegen doesn't yet lower, with a span.
//!
//! The HIR can carry several variants that sema accepts (parsing /
//! type-checking succeeds) but for which no LLVM lowering exists
//! yet: lambdas, async blocks, try-with-resources, nested type
//! declarations, and `spawn` targets the thunk cannot schedule.
//! Without this check, codegen would surface these as a spanless
//! `CodegenError::Unsupported`; the user would see
//! `Unsupported feature: lambda` with no line/column.
//!
//! Every "feature not lowered" case must be rejected by sema with a
//! span. Codegen's corresponding arms become
//! `internal_err(*_LEAKED_PAST_SEMA)` so a sema-clean compilation
//! never reaches them.
//!
//! Codes:
//! * E0700 — Lambda / closure
//! * E0701 — `async { ... }` block at expression position
//! * E0703 — `try (resource) { … }` (try-with-resources)
//! * E0705 — Nested type declaration (`class` / `struct` / … in fn)
//! * E0710 — `spawn` of a `#[axle_native]` function
//! * E0711 — `spawn` of a stdlib handle-class method
//! * E0712 — `spawn new T(...)` where `T` is a stdlib handle class
//! * E0713 — `spawn` target that is not a direct call / `new` (builtin,
//!   trait method, lambda, import, constructor, …)

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirTypeDef,
    NestedItemRef,
};

/// Walk the HIR program and push an error per unlowered shape.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    super::harness::for_each_user_function(program, errors, |f, errors| {
        let mut visitor = UnsupportedCheck { errors, program };
        walk_hir_block(&mut visitor, &f.body);
    });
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
            HirStmtKind::NestedItem(NestedItemRef::Type(tid)) => {
                let kind = self
                    .program
                    .types
                    .get(tid.0 as usize)
                    .map(|(_, def)| match def {
                        HirTypeDef::Class { .. } => "class",
                        HirTypeDef::Exception { .. } => "exception",
                        HirTypeDef::Struct { .. } => "struct",
                        HirTypeDef::Trait { .. } => "trait",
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
            HirExprKind::Spawn(inner) => {
                self.check_spawn_target(inner, expr.span);
                walk_hir_expr(self, inner);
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

impl<'a> UnsupportedCheck<'a> {
    /// Classify the `spawn`'s direct target shape and emit the
    /// matching E0710..E0713 when codegen would have rejected it.
    /// Sema fires the diagnostic with the spawn-site span so the
    /// error surfaces at the user's call site rather than at link
    /// time.
    fn check_spawn_target(&mut self, inner: &HirExpr, span: axle_diagnostics::Span) {
        match &inner.kind {
            HirExprKind::Call(call) => match call.target {
                HirCallTarget::Function(fid) => {
                    if let Some(f) = self.program.functions.get(fid.0 as usize) {
                        if f.is_native {
                            self.errors.push(SemanticError::spawn_native_fn(span));
                        }
                    }
                }
                HirCallTarget::Method { class, .. } => {
                    if self.program.stdlib_handle_classes.contains(&class) {
                        self.errors
                            .push(SemanticError::spawn_handle_class_method(span));
                    }
                }
                HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => {
                    self.errors.push(SemanticError::spawn_builtin(span));
                }
                HirCallTarget::Constructor(_)
                | HirCallTarget::TraitMethod { .. }
                | HirCallTarget::Indirect(_)
                | HirCallTarget::Import(_) => {
                    self.errors
                        .push(SemanticError::spawn_target_not_direct(span));
                }
            },
            HirExprKind::HeapAlloc(alloc) => {
                if self.program.stdlib_handle_classes.contains(&alloc.ty) {
                    self.errors
                        .push(SemanticError::spawn_handle_class_ctor(span));
                }
            }
            // Sema treats any other inner shape as "not a direct
            // call / ctor" — codegen has a fallback diagnostic for
            // it (SPAWN_NOT_DIRECT_CALL) that we mirror here with a
            // span.
            _ => {
                self.errors
                    .push(SemanticError::spawn_target_not_direct(span));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use axle_diagnostics::Span;
    use axle_hir::{
        BuiltinId, FunctionId, HirBlock, HirCallExpr, HirExpr, HirFunction, HirFunctionKind,
        HirNodeId, HirType, LambdaId, TypeId,
    };

    fn sp() -> Span {
        Span::dummy()
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::Unit, kind)
    }

    fn call(target: HirCallTarget) -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target,
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }))
    }

    /// Run `visit_expr` over a single expression and collect the
    /// diagnostics it pushes.
    fn run_expr(program: &HirProgram, e: &HirExpr) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        let mut visitor = UnsupportedCheck {
            errors: &mut errors,
            program,
        };
        visitor.visit_expr(e);
        errors
    }

    /// Run `visit_stmt` over a single statement and collect the
    /// diagnostics it pushes.
    fn run_stmt(program: &HirProgram, s: &HirStmt) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        let mut visitor = UnsupportedCheck {
            errors: &mut errors,
            program,
        };
        visitor.visit_stmt(s);
        errors
    }

    /// A lambda expression is rejected with E0700.
    #[test]
    fn test_unsupported_lambda_reports_e0700() {
        let program = HirProgram::new();
        let errs = run_expr(&program, &expr(HirExprKind::Lambda(LambdaId::new(0))));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0700);
    }

    /// An `async { … }` block at expression position is rejected with
    /// E0701.
    #[test]
    fn test_unsupported_async_block_reports_e0701() {
        let program = HirProgram::new();
        let block = Box::new(HirBlock::new(vec![], sp()));
        let errs = run_expr(&program, &expr(HirExprKind::AsyncBlock(block)));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0701);
    }

    /// `try (resource) { … }` (try-with-resources) is rejected with
    /// E0703.
    #[test]
    fn test_unsupported_try_resources_reports_e0703() {
        let program = HirProgram::new();
        let stmt = HirStmt::new(
            HirStmtKind::TryResources(axle_hir::HirTryResourcesStmt {
                resources: vec![],
                body: HirBlock::new(vec![], sp()),
            }),
            sp(),
        );
        let errs = run_stmt(&program, &stmt);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0703);
    }

    /// A nested type declaration inside a function body is rejected
    /// with E0705.
    #[test]
    fn test_unsupported_nested_type_reports_e0705() {
        let mut program = HirProgram::new();
        let tid = program.push_type(HirTypeDef::Class {
            name: "Inner".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let stmt = HirStmt::new(HirStmtKind::NestedItem(NestedItemRef::Type(tid)), sp());
        let errs = run_stmt(&program, &stmt);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0705);
    }

    /// `spawn native_fn()` is rejected with E0710 — the native ABI
    /// doesn't match the spawn thunk's argument unpack.
    #[test]
    fn test_unsupported_spawn_native_fn_reports_e0710() {
        let mut program = HirProgram::new();
        let fid = program.push_function(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "native_task".into(),
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            is_native: true,
            ..Default::default()
        });
        let spawn = expr(HirExprKind::Spawn(Box::new(call(HirCallTarget::Function(
            fid,
        )))));
        let errs = run_expr(&program, &spawn);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0710);
    }

    /// `spawn builtin()` is rejected with E0713 — builtins can't be
    /// scheduled directly.
    #[test]
    fn test_unsupported_spawn_builtin_reports_e0713() {
        let program = HirProgram::new();
        let spawn = expr(HirExprKind::Spawn(Box::new(call(HirCallTarget::Builtin(
            BuiltinId::new(0),
        )))));
        let errs = run_expr(&program, &spawn);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0713);
    }

    /// `spawn new Foo()` where `Foo` is an ordinary (non-handle) class
    /// uses a constructor target, which is not a direct call — E0713.
    #[test]
    fn test_unsupported_spawn_constructor_reports_e0713() {
        let program = HirProgram::new();
        let spawn = expr(HirExprKind::Spawn(Box::new(call(
            HirCallTarget::Constructor(TypeId::new(0)),
        ))));
        let errs = run_expr(&program, &spawn);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0713);
    }
}
