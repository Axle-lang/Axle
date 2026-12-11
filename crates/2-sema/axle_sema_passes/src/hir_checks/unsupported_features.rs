//! Reject HIR shapes that codegen does not lower, with a span.
//!
//! Sema accepts these shapes, so without this check codegen would answer with a
//! spanless `CodegenError::Unsupported`. Codegen's matching arms are
//! `internal_err(*_LEAKED_PAST_SEMA)`, which a sema-clean program never reaches.
//!
//! * E0700 — an async lambda kept in the HIR (the self-capturing and nested
//!   lambdas sharing the code are refused earlier, at lowering)
//! * E0701 — `async { ... }` block at expression position
//! * E0705 — nested type declaration (`class` / `struct` / … in a function)
//! * E0710 — `spawn` of a `#[axle_native]` function
//! * E0711 — `spawn` of a stdlib handle-class method
//! * E0712 — `spawn new T(...)` where `T` is a stdlib handle class
//! * E0713 — `spawn` target that is not a direct call / `new` (builtin, trait
//!   method, lambda, import, constructor, …)
//! * E0792 — a function with a `mut` struct parameter named as a function value

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::stmt::{HirStmt, HirStmtKind, NestedItemRef};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::harness;
use crate::error::SemanticError;

/// Walk the HIR program and push an error per unlowered shape.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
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
            HirExprKind::Spawn(spawn) => {
                self.check_spawn_target(&spawn.call, expr.span);
                walk_hir_expr(self, &spawn.call);
            }
            HirExprKind::FnValue(fid) => self.check_function_value(*fid, expr.span),
            // `Global` is accepted (top-level `let x = …` reads); codegen's
            // `GLOBAL_LEAKED_PAST_SEMA` is its backstop. Lowering never builds a
            // call to an `Import` outside a spawn target, where it is refused below.
            _ => walk_hir_expr(self, expr),
        }
    }
}

impl<'a> UnsupportedCheck<'a> {
    /// E0792 when `fid` takes a parameter by address: an indirect call knows
    /// only a signature of types, so it could not pass the address.
    fn check_function_value(&mut self, fid: FunctionId, span: axle_diagnostics::Span) {
        let Some(f) = self.program.try_function(fid) else {
            return;
        };
        if let Some(p) = f
            .params
            .iter()
            .find(|p| p.passing == ParamPassing::ByAddress)
        {
            self.errors
                .push(SemanticError::by_address_function_as_value(
                    &f.name, &p.name, span,
                ));
        }
    }

    /// Emit the E0710..E0713 matching a `spawn` target codegen would reject, at
    /// the spawn-site span.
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
            // Any other shape is refused (codegen's `SPAWN_NOT_DIRECT_CALL`, with a span);
            // an unlisted shape errs toward rejecting.
            _ => {
                self.errors
                    .push(SemanticError::spawn_target_not_direct(span));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{BuiltinId, FunctionId, HirNodeId, LambdaId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{HirCallExpr, HirExpr, HirSpawn};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;

    use super::*;
    use crate::error::ErrorCode;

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
        let spawn = expr(HirExprKind::Spawn(HirSpawn::task(Box::new(call(
            HirCallTarget::Function(fid),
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
        let spawn = expr(HirExprKind::Spawn(HirSpawn::task(Box::new(call(
            HirCallTarget::Builtin(BuiltinId::new(0)),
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
        let spawn = expr(HirExprKind::Spawn(HirSpawn::task(Box::new(call(
            HirCallTarget::Constructor(TypeId::new(0)),
        )))));
        let errs = run_expr(&program, &spawn);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0713);
    }
}
