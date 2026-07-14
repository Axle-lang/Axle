//! `Async::all(futures)` — join a set of `Future<T>` handles into one
//! storable `Future<T[]>` handle (see
//! `.claude/docs/concurrency/join-all.md`).
//!
//! Compiler-intrinsic dispatch, not a real native call: unlike
//! `Async::sleep(ms)` (a genuine `native fn` dispatched with a synthesised
//! `self`), `all` mints a stamped [`axle_hir::HirExprKind::JoinCreate`]
//! directly. `await all futures` (the language sugar, [`super::super::super`]'s
//! `concurrency::await_all_expr`) funnels through the same
//! [`build_join_create`] helper, so both surfaces share one recognition
//! site and one set of checks.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::mem::array_concat::build_array_concat;
use crate::hir_checks::async_check::handle_type_is_portable;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{HirArraySegment, HirExpr, HirExprKind, HirJoinCreate, HirType};

/// Compiler-intrinsic dispatch for `Async::all(futures)`. Returns
/// `Some(expr)` when `method` is `"all"`; `None` lets the caller fall
/// through to the ordinary static-method path (there is no other member on
/// `Async` reached via `::` besides `sleep`, which is a real native and
/// never reaches this dispatch — see `static_call::static_identifier_call`).
pub(super) fn async_call(
    ctx: &mut LowerCtx,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    match method {
        "all" => {
            if args.len() != 1 {
                ctx.err(SemanticError::async_all_arity(args.len(), span));
                ctx.walk_args_for_errors(args);
                return Some(ctx.make_error(span, HirType::Unit));
            }
            Some(build_join_create(ctx, &args[0], span))
        }
        _ => None,
    }
}

/// Build the `JoinCreate` node shared by `Async::all(x)` and `await all x`.
///
/// 1. Lowers `futures_ast`; requires its type to be `Array { elem: Future<T>,
///    .. }` (**E0738** otherwise).
/// 2. Requires `T` to be handle-portable (reuses **E0729**'s predicate) so
///    the eventual `await`'s narrow can round-trip it.
/// 3. Normalises the operand to a **fresh heap `Future<T>[]`** via Phase
///    A's single-spread `ArrayConcat` (`[ ...futures_ast ]`) — uniform
///    whether the source was a literal or a variable, `Static` or
///    `Dynamic` — which `JoinCreate` then owns and frees at codegen.
///
/// Typed `Future<T[]>`: a real, storable handle — passable, returnable,
/// awaitable later exactly like any other `Future`, since it registers a
/// genuine coroutine-table entry (see
/// `axle_codegen::hir_codegen::concurrency::join_create`).
pub(crate) fn build_join_create(
    ctx: &mut LowerCtx,
    futures_ast: &AstExpression,
    span: Span,
) -> HirExpr {
    let operand = convert_expression(ctx, futures_ast);
    if matches!(operand.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Unit);
    }
    let elem = match operand.ty.array_element() {
        Some(HirType::Future(inner)) => (**inner).clone(),
        _ => {
            let found = ctx.pretty_type(&operand.ty);
            ctx.err(SemanticError::async_all_operand_not_future_array(
                &found, span,
            ));
            return ctx.make_error(span, HirType::Unit);
        }
    };
    if !handle_type_is_portable(&elem) {
        let found = ctx.pretty_type(&elem);
        ctx.err(SemanticError::handle_type_not_portable(
            "Async::all",
            &found,
            span,
        ));
    }

    // Normalise to a fresh heap `Future<T>[]` — the single-spread
    // `ArrayConcat` Phase A already runs the operand-kind check through
    // (a `Future<T>[]` reaching here is always `Array { .. }`, never a
    // non-array, so its own E0736 never fires here in practice) and stamps
    // `copy_inc = None` (a handle is a plain `i64`, `is_scalar_elem`).
    let futures_buf = build_array_concat(ctx, vec![HirArraySegment::Spread(operand)], span);

    // The whole `Async::all(...)` expression resolves to `Future<T[]>` — a
    // future of the RESULT array (`T`, already unwrapped above), never
    // `futures_buf.ty` (`Future<T>[]`, the materialised handle buffer's own
    // type, which `JoinCreate.futures` carries separately).
    let ty = HirType::Future(Box::new(HirType::Array {
        elem: Box::new(elem.clone()),
        size: axle_hir::ArraySize::Dynamic,
    }));
    ctx.make_expr(
        span,
        ty,
        HirExprKind::JoinCreate(HirJoinCreate {
            futures: Box::new(futures_buf),
            elem_result: elem,
        }),
    )
}
