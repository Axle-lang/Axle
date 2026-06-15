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

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::stmt::block;
use crate::hir_builder::types::resolve_type;
use axle_ast::statement::Block as AstBlock;
use axle_ast::{AxleType, Expression as AstExpression, Mutability};
use axle_diagnostics::Span;
use axle_hir::{
    HirAssignExpr, HirBlock, HirCatchClause, HirExpr, HirExprKind, HirLValue, HirLocal, HirStmt,
    HirStmtKind, HirTryCatchStmt, HirType, HirVariableDecl, LocalId,
};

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
    ctx.program.uses_exceptions = true;

    // 1. Lower the protected expression; its HIR type is the result type.
    let body_hir = convert_expression(ctx, body);
    let result_ty = body_hir.ty.clone();

    // 2. Result temp `__catch_tmp : T`, written on both arms.
    let tmp = ctx.alloc_local_id();
    push_local(ctx, tmp, "__catch_tmp", result_ty.clone(), span);
    let tmp_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: tmp,
            name: "__catch_tmp".to_string(),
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
            name: "Exception".to_string(),
            generic_args: vec![],
        },
        span,
    );
    let exc_local = ctx.alloc_local_id();
    let exc_name = binding.clone().unwrap_or_else(|| "__catch_exc".to_string());
    push_local(ctx, exc_local, &exc_name, exc_ty.clone(), span);
    let handler_block = ctx.with_scope(|ctx| {
        ctx.fn_ctx.scope.declare(
            exc_name.clone(),
            Symbol {
                kind: SymbolKind::Local(exc_local),
                ty: exc_ty.clone(),
                mutability: Mutability::Mutable,
            },
        );
        let hb = block::convert(ctx, handler);
        finalize_handler(ctx, hb, tmp, &result_ty, span)
    });
    let catch = HirCatchClause {
        exception_types: vec![exc_ty],
        variable: exc_local,
        variable_name: exc_name,
        body: handler_block,
        span,
    };

    // 5. The try/catch statement (no finally).
    let trycatch = HirStmt::new(
        HirStmtKind::TryCatch(HirTryCatchStmt {
            try_block,
            catches: vec![catch],
            finally_block: None,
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

/// Register a synthetic local on the function so codegen allocates its
/// slot (mirrors `stmt::exceptions::lower_catch` / `stmt::var_decl`).
fn push_local(ctx: &mut LowerCtx, id: LocalId, name: &str, ty: HirType, span: Span) {
    ctx.fn_ctx.current_locals.push(HirLocal {
        id,
        name: name.to_string(),
        ty,
        span,
        ..Default::default()
    });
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
    hb: HirBlock,
    tmp: LocalId,
    result_ty: &HirType,
    span: Span,
) -> HirBlock {
    if let Some(result) = hb.result {
        if !matches!(result.ty, HirType::Error)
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
        let mut stmts = hb.stmts;
        let assign = assign_tmp(ctx, tmp, *result, span);
        stmts.push(assign);
        HirBlock::new(stmts, hb.span)
    } else if block_terminates(&hb) {
        hb
    } else {
        ctx.err(SemanticError::catch_expr_no_value(span));
        hb
    }
}

/// `true` when the handler block ends in an unconditional exit, so it
/// needn't assign `__catch_tmp`.
fn block_terminates(hb: &HirBlock) -> bool {
    matches!(
        hb.stmts.last().map(|s| &s.kind),
        Some(HirStmtKind::Return(_)) | Some(HirStmtKind::Throw(_))
    )
}
