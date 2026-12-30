//! `expr catch e { handler }` — inline catch.
//!
//! Desugars to a block expression wrapping a `try/catch` statement, so
//! it reuses the existing exception lowering and codegen with **no new
//! HIR variant and no codegen**:
//!
//! ```text
//! { let __catch_tmp : T;
//!   try   { __catch_tmp = <body>; }
//!   catch e : Exception { __catch_tmp = <handler value>; }
//!   __catch_tmp }
//! ```
//!
//! The try arm assigns the temp on the success path; the catch arm
//! binds the exception and assigns the handler's value (or exits). The
//! block's trailing expression is the temp, so the whole construct is a
//! value of the guarded type `T`.
//!
//! Memory-safety invariant: `__catch_tmp` is declared `init: None` and
//! is populated by *both* arms before the trailing read. On the path
//! where `<body>` throws before its assignment runs, the temp stays
//! unassigned; the safety of an owned / refcounted `T` (zero-init slot,
//! no scope-exit drop of a never-assigned slot) rests entirely on the
//! reused var-decl + try/catch machinery — this desugaring adds no
//! memory management of its own.
//!
//! Any change that drops the separate `let` (e.g. a direct init) must preserve
//! that guarantee.

use axle_common::lang::exception_name;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::Mutability;
use axle_ast::expression::Expression as AstExpression;
use axle_ast::statement::Block as AstBlock;
use axle_ast::types::AxleType;
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::query::control_flow::TailExpression;
use axle_hir::stmt::{
    HirBlock, HirCatchClause, HirStmt, HirStmtKind, HirTryCatchStmt, HirVariableDecl,
};

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::mem::value_gestures;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::stmt::block;
use crate::hir_builder::types::resolve_type;

/// Synthetic slot holding the guarded expression's value across both
/// arms — written once per arm, read as the block's trailing value.
const CATCH_TMP_NAME: &str = "__catch_tmp";
/// Default exception binding when the source omits one (`expr catch { … }`).
const CATCH_EXC_NAME: &str = "__catch_exc";

/// Lower `body catch <binding> { handler }`. The result type `T` is the
/// type of `body`; the handler must yield a `T` or exit.
pub(crate) fn catch_expr(
    ctx: &mut LowerCtx,
    body: &AstExpression,
    binding: &Option<String>,
    handler: &AstBlock,
    span: Span,
) -> HirExpr {
    // Consumer side of the exception class registry — same gate as the
    // `try`/`throw` lowerings.
    ctx.program.record_uses_exceptions();

    // 1. Lower the protected expression; its HIR type is the result type.
    let body_hir = convert_expression(ctx, body);
    value_gestures::note_whole_read(ctx, &body_hir);
    let result_ty = body_hir.ty.clone();

    // 2. Result temp `__catch_tmp : T`, written on both arms.
    let tmp = ctx.alloc_local_id();
    ctx.push_local(tmp, CATCH_TMP_NAME, result_ty.clone(), span);
    let tmp_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: tmp,
            name: CATCH_TMP_NAME.to_string(),
            ty: result_ty.clone(),
            init: None,
            mutability: Mutability::Mutable,
        }),
        span,
    );

    // 3. try { __catch_tmp = <body>; }
    let try_block = HirBlock::new(vec![assign_tmp(ctx, tmp, body_hir, span)], span);

    // 4. catch <binding> : Exception { __catch_tmp = <handler value> }
    let exc_ty = resolve_type(
        ctx,
        &AxleType::Named {
            name: exception_name::BASE.to_string(),
            generic_args: vec![],
        },
        span,
    );
    if let Some(name) = binding {
        ctx.refuse_parameter_name(name, span);
    }
    let exc_local = ctx.alloc_local_id();
    let exc_name = binding
        .clone()
        .unwrap_or_else(|| CATCH_EXC_NAME.to_string());
    ctx.push_local(exc_local, &exc_name, exc_ty.clone(), span);
    let handler_block = ctx.with_scope(|ctx| {
        ctx.fn_ctx.scope.declare(
            exc_name.clone(),
            Symbol {
                kind: SymbolKind::Local(exc_local),
                ty: exc_ty.clone(),
                mutability: Mutability::Mutable,
            },
        );
        // The handler's value lands in the `T` slot, so a bare literal takes `T`'s width.
        let hb = block::convert_into_slot(ctx, handler, &result_ty);
        finalize_handler(ctx, hb, tmp, &result_ty, span)
    });

    // Free the caught object at scope exit only if the binding does not escape
    // the handler (see `hir_builder::stmt::exceptions::lower_catch`).
    let binding_owned = !axle_hir::query::value_escapes_block(&handler_block, exc_local);
    let catch = HirCatchClause {
        exception_types: vec![exc_ty],
        variable: exc_local,
        variable_name: exc_name,
        body: handler_block,
        span,
        frame_field: None,
        binding_owned,
    };

    // 5. The try/catch statement (no finally).
    let trycatch = HirStmt::new(
        HirStmtKind::TryCatch(HirTryCatchStmt {
            try_block,
            catches: vec![catch],
            finally_block: None,
            rethrow: Default::default(),
        }),
        span,
    );

    // 6. Block expr: { let __catch_tmp : T; try {…} catch {…}; __catch_tmp }
    let tail = ctx.make_expr(span, result_ty.clone(), HirExprKind::Local(tmp));
    ctx.make_expr(
        span,
        result_ty,
        HirExprKind::Block(Box::new(HirBlock::with_result(
            vec![tmp_decl, trycatch],
            tail,
            span,
        ))),
    )
}

/// `__catch_tmp = <value>;` as a statement.
fn assign_tmp(ctx: &mut LowerCtx, tmp: LocalId, value: HirExpr, span: Span) -> HirStmt {
    let ty = value.ty.clone();
    let assign = ctx.make_expr(
        span,
        ty,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(tmp),
            value: Box::new(value),
        }),
    );
    HirStmt::new(HirStmtKind::Expression(assign), span)
}

/// Build the catch body: if the handler yields a tail value, assign it
/// to `__catch_tmp` (type-checked against `T`); if it exits via
/// `return` / `throw`, keep it as-is; otherwise it neither provides a
/// value nor exits → diagnostic.
fn finalize_handler(
    ctx: &mut LowerCtx,
    mut hb: HirBlock,
    tmp: LocalId,
    result_ty: &HirType,
    span: Span,
) -> HirBlock {
    if let Some(result) = hb.result.take() {
        // A `void` tail (`exit(101)`) is well-formed only because the handler
        // does not return, and a checker cannot tell it from a `void` call that
        // does. `diverges` asks, reading the never-returns stamp call lowering
        // wrote from the `axle_common::abi` list that also stamps LLVM's
        // `noreturn`. Any other `void` tail leaves the binding unwritten.
        let yields_nothing = matches!(result.ty, HirType::Unit);
        if yields_nothing && !result.diverges() {
            ctx.err(SemanticError::catch_expr_no_value(span));
        }
        if !matches!(result.ty, HirType::Error)
            && !yields_nothing
            && !ctx.is_assignable_in(&result.ty, result_ty, AssignContext::VariableInit)
        {
            let expected = ctx.pretty_type(result_ty);
            let actual = ctx.pretty_type(&result.ty);
            ctx.err(SemanticError::catch_expr_type_mismatch(
                &expected,
                &actual,
                result.span,
            ));
        }
        // The store stays, even for a diverging tail: it writes a `Unit` into a `T` slot on a
        // path that never runs — harmless, and it is what tells `definite_assignment` the
        // binding is written here, sparing the exiting handler an "unassigned" report.
        let mut stmts = hb.stmts;
        let assign = assign_tmp(ctx, tmp, *result, span);
        stmts.push(assign);
        HirBlock::new(stmts, hb.span)
    } else if hb.terminates(TailExpression::FallsThrough) {
        hb
    } else {
        ctx.err(SemanticError::catch_expr_no_value(span));
        hb
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;

    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::statement::{Statement, StatementKind};
    use axle_ast::NodeId;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    fn str_lit(s: &str) -> Expression {
        Expression::new(
            ExpressionKind::StringLiteral(s.into()),
            sp(),
            NodeId::new(0),
        )
    }

    fn expr_stmt(e: Expression) -> Statement {
        Statement::new(StatementKind::Expression(e), sp(), NodeId::new(0))
    }

    /// Build a `LowerCtx` with the base `Exception` class pre-registered
    /// so `resolve_type` resolves the catch binding cleanly.
    fn ctx_with_exception() -> LowerCtx {
        let mut ctx = LowerCtx::new();
        ctx.naming
            .ids
            .insert_type(exception_name::BASE.into(), TypeId::new(0));
        ctx
    }

    #[test]
    fn catch_expr_desugars_to_block_of_decl_and_trycatch() {
        // `<int> catch e { <int> }` lowers to a block whose statements
        // are the temp decl + the try/catch, with the temp read as the
        // trailing value.
        let mut ctx = ctx_with_exception();
        let handler = AstBlock::new(vec![expr_stmt(int(7))], sp());
        let e = catch_expr(&mut ctx, &int(1), &Some("e".into()), &handler, sp());
        let HirExprKind::Block(block) = e.kind else {
            panic!("expected Block, got {:?}", e.kind);
        };
        assert_eq!(block.stmts.len(), 2);
        assert!(matches!(block.stmts[0].kind, HirStmtKind::VariableDecl(_)));
        assert!(matches!(block.stmts[1].kind, HirStmtKind::TryCatch(_)));
        assert!(matches!(
            block.result.as_ref().map(|r| &r.kind),
            Some(HirExprKind::Local(_))
        ));
        assert!(ctx.errors.is_empty(), "a well-typed catch must not error");
    }

    #[test]
    fn catch_expr_handler_type_mismatch_errors() {
        // body is `i32`, handler yields a `String` → mismatch.
        let mut ctx = ctx_with_exception();
        let handler = AstBlock::new(vec![expr_stmt(str_lit("oops"))], sp());
        let _ = catch_expr(&mut ctx, &int(1), &None, &handler, sp());
        assert!(
            !ctx.errors.is_empty(),
            "a handler whose value mismatches the body type must diagnose"
        );
    }

    #[test]
    fn catch_expr_handler_no_value_errors() {
        // An empty (non-terminating) handler provides no value for the
        // temp → `catch_expr_no_value`.
        let mut ctx = ctx_with_exception();
        let handler = AstBlock::empty(sp());
        let _ = catch_expr(&mut ctx, &int(1), &None, &handler, sp());
        assert!(
            !ctx.errors.is_empty(),
            "a valueless, non-terminating handler must diagnose"
        );
    }

    #[test]
    fn catch_expr_terminating_handler_needs_no_assign() {
        // A handler that exits via `return` needn't assign the temp —
        // no `catch_expr_no_value`.
        let mut ctx = ctx_with_exception();
        let ret = Statement::new(StatementKind::Return(Some(int(0))), sp(), NodeId::new(0));
        let handler = AstBlock::new(vec![ret], sp());
        let _ = catch_expr(&mut ctx, &int(1), &None, &handler, sp());
        assert!(
            ctx.errors.is_empty(),
            "a terminating handler must not require a value, got {:?}",
            ctx.errors
        );
    }
}

/// Source-level `expr catch e { handler }` cases: the handler's value is typed
/// against the guarded call's type, and a handler that neither yields nor exits
/// is refused. Written against the whole front end, so the value the handler
/// produces is checked by the same path a user program takes.
#[cfg(test)]
mod source_catch_tests {
    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

    /// A function that throws on one input and returns on the other, so the
    /// guarded call is a real protected call.
    const THROWING_READ: &str = r#"exception ConfigError extends ParseException {
    ConfigError(message : string) {
        super(message);
    }
}
fn readRaw(fail : bool) : i32 ! ConfigError {
    if (fail) {
        throw ConfigError("bad input");
    }
    return 7;
}
"#;

    fn with_reader(main_source: &str) -> String {
        format!("{}{}", THROWING_READ, main_source)
    }

    fn assert_refused_with_message(source: &str, fragment: &str) {
        let errs = analyze_code(source).expect_err("the fixture must be refused");
        assert!(
            errs.iter()
                .any(|e| e.code == ErrorCode::E0001 && e.message.contains(fragment)),
            "expected E0001 with a message containing {fragment:?}, got {errs:?}"
        );
    }

    /// A handler whose value is `string` cannot stand in for the `i32` the
    /// guarded call produces. The message names the handler's type, which tells
    /// this refusal apart from the no-value one.
    #[test]
    fn test_catch_handler_value_of_another_type_is_refused() {
        assert_refused_with_message(
            &with_reader(
                "fn main() : i32 { let a : i32 = readRaw(true) catch e { \"oops\"; }; return a; }",
            ),
            "gives a `string`",
        );
    }

    #[test]
    fn test_catch_handler_that_neither_yields_nor_exits_is_refused() {
        assert_refused_with_message(
            &with_reader("fn main() : i32 { let a : i32 = readRaw(true) catch e { }; return a; }"),
            "gives no value to replace the call",
        );
    }

    #[test]
    fn test_catch_handler_yielding_the_guarded_type_is_accepted() {
        let source = with_reader(
            "fn main() : i32 { let a : i32 = readRaw(true) catch e { 99; }; return a; }",
        );
        if let Err(errs) = analyze_code(&source) {
            panic!("a handler yielding the guarded type must be accepted, got {errs:?}");
        }
    }
}
