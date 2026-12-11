//! Debug-only structural invariants on [`HirProgram`].
//!
//! `assert_well_formed` checks that every id vector is dense
//! (`functions[i].id.0 == i`) and that no `HirType::Error` leaks past sema into
//! the signatures, locals and fields codegen consumes.
//! `assert_bodies_hold_no_placeholder` checks that no error placeholder (an
//! `Error` expression, an `Error` statement, or an expression typed `Error`)
//! survives in a body codegen emits. `validate_references` makes sure every
//! cross-id (a class's method `FunctionId`) points at a live entry.

use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind};
use crate::program::{HirProgram, HirTypeDef};
use crate::stmt::{HirStmt, HirStmtKind};
use crate::visitor::{walk_hir_expr, walk_hir_function, walk_hir_lambda, walk_hir_stmt, HirVisit};

impl HirProgram {
    /// Verify structural invariants in debug builds.
    ///
    /// Checks that all ID vectors are dense — i.e. `functions[i].id.0 == i`
    /// for every element. This catches off-by-one bugs in the HIR builder
    /// allocator early, before codegen emits wrong function references.
    ///
    /// Called at the end of `build_hir` (sema) and could be called at the
    /// entry of `compile_to_ir` (codegen) without runtime cost in release
    /// builds (`#[cfg(debug_assertions)]`).
    pub fn assert_well_formed(&self) {
        for (i, f) in self.functions.iter().enumerate() {
            assert_eq!(
                f.id.0 as usize, i,
                "FunctionId({}) at index {} — function IDs must be dense",
                f.id.0, i
            );
        }
        for (i, l) in self.lambdas.iter().enumerate() {
            assert_eq!(
                l.id.0 as usize, i,
                "LambdaId({}) at index {} — lambda IDs must be dense",
                l.id.0, i
            );
            // A lambda that is not `async` is hoisted into a `HirFunction`, so
            // the only body left here is one sema refuses (E0700). That is
            // what lets every pass that stamps or checks per function leave
            // `lambdas` unread: a body listed here and accepted would run
            // with none of their verdicts.
            assert!(
                l.is_async,
                "LambdaId({}) is not async yet was not hoisted into a function",
                l.id.0
            );
        }
        for (i, (type_id, _)) in self.types.iter().enumerate() {
            assert_eq!(
                type_id.0 as usize, i,
                "TypeId({}) at index {} — type IDs must be dense",
                type_id.0, i
            );
        }
        // Sema bails before reaching here on any diagnostic, so a clean
        // `HirProgram` must carry no `HirType::Error` on a signature, local,
        // field or trait method — those would crash codegen downstream.
        for f in &self.functions {
            assert_ty_no_error(&f.return_type, || {
                format!("function `{}` return type", f.name)
            });
            for p in &f.params {
                assert_ty_no_error(&p.ty, || {
                    format!("function `{}` param `{}`", f.name, p.name)
                });
            }
            for l in &f.locals {
                assert_ty_no_error(&l.ty, || {
                    format!("function `{}` local `{}`", f.name, l.name)
                });
            }
        }
        for (tid, def) in &self.types {
            match def {
                HirTypeDef::Struct { name, fields, .. }
                | HirTypeDef::Class { name, fields, .. }
                | HirTypeDef::Exception { name, fields, .. } => {
                    for fld in fields {
                        assert_ty_no_error(&fld.ty, || {
                            format!("type `{}` (TypeId({})) field `{}`", name, tid.0, fld.name)
                        });
                    }
                }
                HirTypeDef::Trait { name, methods, .. } => {
                    for m in methods {
                        assert_ty_no_error(&m.return_type, || {
                            format!("trait `{}` method `{}` return type", name, m.name)
                        });
                        for p in &m.params {
                            assert_ty_no_error(&p.ty, || {
                                format!("trait `{}` method `{}` param `{}`", name, m.name, p.name)
                            });
                        }
                    }
                }
                HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {}
            }
        }
    }

    /// Verify, in debug builds, that no error placeholder survives in a body
    /// codegen emits — sema's exit guard.
    ///
    /// Sema's own, and not part of [`Self::assert_well_formed`]: codegen calls
    /// that one at its entry too, and refuses a placeholder there as a typed
    /// error rather than a panic, which its tests prove by handing it one.
    pub fn assert_bodies_hold_no_placeholder(&self) {
        let placeholder = self.first_error_placeholder();
        assert!(
            placeholder.is_none(),
            "error placeholder leaked into a clean HIR: {}; sema must have emitted a diagnostic \
             and returned before its exit",
            placeholder
                .as_ref()
                .map_or_else(String::new, ErrorPlaceholder::describe)
        );
    }

    /// Verify that every `FunctionId` referenced inside type definitions
    /// points to a valid entry in `self.functions`.
    ///
    /// Only active in debug builds; called by the HIR builder after
    /// construction to catch dangling references early.
    pub fn validate_references(&self) {
        for (type_id, def) in &self.types {
            if let HirTypeDef::Class { methods, .. } | HirTypeDef::Exception { methods, .. } = def {
                for &mid in methods {
                    assert!(
                        (mid.0 as usize) < self.functions.len(),
                        "Class TypeId({}) references FunctionId({}) which is out of range \
                         (program has {} functions)",
                        type_id.0,
                        mid.0,
                        self.functions.len()
                    );
                }
            }
        }
    }

    /// The first error placeholder in a body codegen emits, in function order
    /// and then lambda order.
    ///
    /// A template body is skipped: `match type` parks an `Error` placeholder on
    /// an `unsupported` arm there, and codegen never emits the body, so the
    /// placeholder is never read.
    fn first_error_placeholder(&self) -> Option<ErrorPlaceholder> {
        let in_functions = self
            .functions
            .iter()
            .filter(|f| !f.is_template_body)
            .find_map(|f| placeholder_in(&f.name, |finder| walk_hir_function(finder, f)));
        in_functions.or_else(|| {
            self.lambdas
                .iter()
                .find_map(|l| placeholder_in("<lambda>", |finder| walk_hir_lambda(finder, l)))
        })
    }
}

/// An error placeholder a clean program must not carry, named by the body
/// that holds it.
enum ErrorPlaceholder {
    /// An expression whose type is or contains `HirType::Error`.
    ExprType(String),
    /// An `HirExprKind::Error` expression.
    ExprKind(String),
    /// An `HirStmtKind::Error` statement.
    StmtKind(String),
}

impl ErrorPlaceholder {
    fn describe(&self) -> String {
        match self {
            Self::ExprType(owner) => format!("an expression typed `HirType::Error` in `{owner}`"),
            Self::ExprKind(owner) => format!("an `HirExprKind::Error` expression in `{owner}`"),
            Self::StmtKind(owner) => format!("an `HirStmtKind::Error` statement in `{owner}`"),
        }
    }
}

/// Walks one body and keeps the first placeholder met.
struct PlaceholderFinder<'a> {
    owner: &'a str,
    first: Option<ErrorPlaceholder>,
}

impl PlaceholderFinder<'_> {
    fn note(&mut self, site: fn(String) -> ErrorPlaceholder) {
        if self.first.is_none() {
            self.first = Some(site(self.owner.to_owned()));
        }
    }
}

impl HirVisit for PlaceholderFinder<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if expr.ty.contains_error() {
            self.note(ErrorPlaceholder::ExprType);
        }
        if matches!(expr.kind, HirExprKind::Error) {
            self.note(ErrorPlaceholder::ExprKind);
        }
        walk_hir_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Error) {
            self.note(ErrorPlaceholder::StmtKind);
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The first placeholder `walk` meets in the body of `owner`.
fn placeholder_in(
    owner: &str,
    walk: impl FnOnce(&mut PlaceholderFinder<'_>),
) -> Option<ErrorPlaceholder> {
    let mut finder = PlaceholderFinder { owner, first: None };
    walk(&mut finder);
    finder.first
}

/// `HirType::Error` must not appear anywhere in the tree. Used by
/// `assert_well_formed`.
fn assert_ty_no_error(ty: &HirType, label: impl FnOnce() -> String) {
    assert!(
        !ty.contains_error(),
        "HirType::Error leaked into {}; sema must have emitted a diagnostic \
         and returned before reaching `assert_well_formed`",
        label()
    );
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LambdaId};

    use super::*;
    use crate::program::HirFunction;
    use crate::program::HirLambda;
    use crate::stmt::HirBlock;

    fn span() -> Span {
        Span::new(0, 1)
    }

    fn int_expr(ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), span(), ty, HirExprKind::IntLiteral(1))
    }

    fn expr_stmt(expr: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(expr), span())
    }

    /// A program holding one function `f` over `stmts`.
    fn program_with_body(stmts: Vec<HirStmt>, is_template_body: bool) -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(stmts, span()),
            is_template_body,
            span: span(),
            ..Default::default()
        });
        program
    }

    fn program_with_lambda(is_async: bool, stmts: Vec<HirStmt>) -> HirProgram {
        let mut program = HirProgram::new();
        program.push_lambda(HirLambda {
            id: LambdaId::new(0),
            params: Vec::new(),
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, span()),
            is_async,
            span: span(),
        });
        program
    }

    /// The one kind of lambda sema leaves listed is the async one it refuses.
    #[test]
    fn test_assert_well_formed_accepts_an_async_lambda() {
        program_with_lambda(true, Vec::new()).assert_well_formed();
    }

    /// A non-async lambda still listed means the hoisting missed it, and the
    /// body would run with none of the per-function verdicts.
    #[test]
    #[should_panic(expected = "was not hoisted into a function")]
    fn test_assert_well_formed_refuses_a_non_async_lambda() {
        program_with_lambda(false, Vec::new()).assert_well_formed();
    }

    #[test]
    fn test_assert_bodies_hold_no_placeholder_accepts_a_clean_body() {
        program_with_body(vec![expr_stmt(int_expr(HirType::I32))], false)
            .assert_bodies_hold_no_placeholder();
    }

    /// Sema leaves no expression typed `Error` in a body codegen emits.
    #[test]
    #[should_panic(expected = "an expression typed `HirType::Error` in `f`")]
    fn test_assert_bodies_hold_no_placeholder_refuses_an_expression_typed_error() {
        program_with_body(vec![expr_stmt(int_expr(HirType::Error))], false)
            .assert_bodies_hold_no_placeholder();
    }

    /// `HirType::Error` nested in an expression's type is the same leak.
    #[test]
    #[should_panic(expected = "an expression typed `HirType::Error` in `f`")]
    fn test_assert_bodies_hold_no_placeholder_refuses_a_nested_error_type() {
        let nested = HirType::HeapOwned(Box::new(HirType::Error));
        program_with_body(vec![expr_stmt(int_expr(nested))], false)
            .assert_bodies_hold_no_placeholder();
    }

    #[test]
    #[should_panic(expected = "an `HirExprKind::Error` expression in `f`")]
    fn test_assert_bodies_hold_no_placeholder_refuses_an_error_expression_kind() {
        let placeholder = HirExpr::error(HirNodeId::new(0), span(), HirType::I32);
        program_with_body(vec![expr_stmt(placeholder)], false).assert_bodies_hold_no_placeholder();
    }

    #[test]
    #[should_panic(expected = "an `HirStmtKind::Error` statement in `f`")]
    fn test_assert_bodies_hold_no_placeholder_refuses_an_error_statement() {
        let stmt = HirStmt::new(HirStmtKind::Error, span());
        program_with_body(vec![stmt], false).assert_bodies_hold_no_placeholder();
    }

    #[test]
    #[should_panic(expected = "an expression typed `HirType::Error` in `<lambda>`")]
    fn test_assert_bodies_hold_no_placeholder_refuses_an_error_type_in_a_lambda_body() {
        let stmts = vec![expr_stmt(int_expr(HirType::Error))];
        program_with_lambda(true, stmts).assert_bodies_hold_no_placeholder();
    }

    /// `match type` keeps an `Error` placeholder in a template body, which
    /// codegen never emits, so the body is not judged.
    #[test]
    fn test_assert_bodies_hold_no_placeholder_accepts_a_placeholder_in_a_template_body() {
        let placeholder = HirExpr::error(HirNodeId::new(0), span(), HirType::Error);
        program_with_body(vec![expr_stmt(placeholder)], true).assert_bodies_hold_no_placeholder();
    }
}
