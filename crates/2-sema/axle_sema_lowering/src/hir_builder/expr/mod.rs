//! AST expression → HIR expression conversion dispatcher.
//!
//! Every [`ExpressionKind`] variant routes to a dedicated thematic
//! module. The match is exhaustive (no `_` arm): a parse-level
//! `ExpressionKind::Error` lowers to [`error_placeholder`], which emits
//! a `HirExpr::Error` so the rest of the tree can still be walked.

pub mod access_grp;
pub mod assignment;
pub mod binary;
pub mod coerce;
pub mod ctrl;
pub mod dispatch;
pub mod layout_query;
pub mod leaves;
pub mod mem;
pub mod primitive_members;
pub mod thin_fn;

// Flat re-exports of the grouped sub-modules. The canonical path
// is the nested one (`binary::*`, `leaves::*`, `mem::*`, `ctrl::*`,
// `coerce::*`, `dispatch::*`, `access_grp::*`) — these aliases let
// call sites stay on the shorter `super::<name>` spelling and keep
// internal reorganisations of the sub-tree free of cross-module
// import churn.
pub use access_grp::{access, lvalue, pointer_ops};
pub use binary::logic as logic_binary;
pub use coerce::{string_concat, type_ops, unary};
pub use ctrl as control;
pub use ctrl::{lambda, match_expr, match_type};
pub use dispatch::{calls, concurrency};
pub use leaves::{identifier, literals, scoped_path, self_expr};
pub use mem::{allocation, collections};

use axle_diagnostics::Span;
use axle_hir_core::ops::IncDecOp;
use axle_hir_core::ty::HirType;

use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};

use super::ctx::LowerCtx;
use crate::error::SemanticError;
use mem::value_gestures::{self, ValueGesture};

/// Convert an AST expression to its HIR counterpart.
pub(crate) fn convert_expression(ctx: &mut LowerCtx, expr: &AstExpression) -> HirExpr {
    if kind_may_run_arbitrary_code(&expr.kind) {
        ctx.fn_ctx.bounds_scope.clear_len_bounds();
    }
    match &expr.kind {
        ExpressionKind::IntLiteral(v) => literals::int_literal(ctx, *v, expr.span),
        ExpressionKind::FloatLiteral(v) => literals::float_literal(ctx, *v, expr.span),
        ExpressionKind::BoolLiteral(b) => literals::bool_literal(ctx, *b, expr.span),
        ExpressionKind::CharLiteral(c) => literals::char_literal(ctx, *c, expr.span),
        ExpressionKind::StringLiteral(s) => literals::string_literal(ctx, s, expr.span),
        ExpressionKind::NullLiteral => literals::null_literal(ctx, expr.span),

        // A name that reaches the general lowering was written where no
        // signature could check it. Refusing is the point: dropping it
        // silently would leave a wrong label reading as a correct one, which
        // is the failure argument names exist to prevent. The value is still
        // lowered so the rest of the expression keeps its diagnostics.
        ExpressionKind::NamedArg {
            name,
            name_span,
            value,
        } => {
            ctx.err(SemanticError::argument_name_not_accepted(name, *name_span));
            convert_expression(ctx, value)
        }

        ExpressionKind::Identifier(name) => identifier::check(ctx, name, expr.span),
        ExpressionKind::SelfExpr => self_expr::check(ctx, expr.span),
        ExpressionKind::PrimitiveType(name) => primitive_members::bare_type(ctx, *name, expr.span),
        ExpressionKind::ScopedPath {
            namespace, name, ..
        } => scoped_path::check(ctx, namespace, name, expr.span),

        ExpressionKind::Unary { op, operand } => unary::check(ctx, op, operand, expr.span),

        ExpressionKind::Binary { left, op, right } => {
            binary::dispatch::lower(ctx, left, op, right, expr.span)
        }

        ExpressionKind::StringInterpolation(parts) => {
            string_concat::from_interpolation(ctx, parts, expr.span)
        }

        ExpressionKind::ArrayInit(elems) => collections::array_init(ctx, elems, expr.span),

        // A `...spread` reaching the generic dispatcher is misplaced: only
        // an array literal's element list, a `+` operand, or a `.concat`
        // argument legitimately consume a spread (they never descend into
        // it via this dispatcher). Reject with E0735; still lower the inner
        // expression so its own diagnostics / node ids are minted.
        ExpressionKind::Spread(inner) => {
            let _ = convert_expression(ctx, inner);
            ctx.err(SemanticError::spread_outside_array_literal(expr.span));
            ctx.make_error(expr.span, HirType::Error)
        }
        ExpressionKind::ArrayRepeat { value, count } => {
            collections::array_repeat(ctx, value, count, expr.span)
        }
        ExpressionKind::TupleInit(elems) => collections::tuple_init(ctx, elems, expr.span),
        ExpressionKind::IndexAccess { object, index } => {
            collections::index_access(ctx, object, index, expr.span)
        }

        ExpressionKind::AddressOf(inner) => pointer_ops::address_of(ctx, inner, expr.span),
        ExpressionKind::Dereference(inner) => pointer_ops::dereference(ctx, inner, expr.span),
        ExpressionKind::Spawn(inner) => concurrency::spawn(ctx, inner, expr.span),
        ExpressionKind::RefcountIncrement { object } => {
            pointer_ops::refcount_inc(ctx, object, expr.span)
        }
        ExpressionKind::RefcountDecrement { object } => {
            pointer_ops::refcount_dec(ctx, object, expr.span)
        }

        ExpressionKind::Block(b) => control::block_expr(ctx, b, expr.span),
        ExpressionKind::AsyncBlock(b) => control::async_block(ctx, b, expr.span),
        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => control::ternary(ctx, condition, then_expr, else_expr, expr.span),

        // `expr catch e { … }` — desugared in sema to a block wrapping a
        // `try/catch` over a result temp, reusing existing exception
        // lowering (no new HIR variant, no codegen).
        ExpressionKind::CatchExpr {
            body,
            binding,
            handler,
        } => control::catch_expr::catch_expr(ctx, body, binding, handler, expr.span),

        ExpressionKind::Cast {
            expr: inner,
            target_type,
        } => type_ops::cast(ctx, inner, target_type, expr.span),
        ExpressionKind::TypeCheck {
            expr: inner,
            check_type,
        } => type_ops::type_check(ctx, inner, check_type, expr.span),

        ExpressionKind::Assignment { target, value } => {
            assignment::assign(ctx, target, value, expr.span)
        }
        ExpressionKind::CompoundAssignment { target, op, value } => {
            assignment::compound(ctx, target, op, value, expr.span)
        }
        ExpressionKind::PostIncrement(inner) => {
            assignment::inc_dec(ctx, inner, IncDecOp::PostInc, expr.span)
        }
        ExpressionKind::PostDecrement(inner) => {
            assignment::inc_dec(ctx, inner, IncDecOp::PostDec, expr.span)
        }
        ExpressionKind::PreIncrement(inner) => {
            assignment::inc_dec(ctx, inner, IncDecOp::PreInc, expr.span)
        }
        ExpressionKind::PreDecrement(inner) => {
            assignment::inc_dec(ctx, inner, IncDecOp::PreDec, expr.span)
        }

        ExpressionKind::FieldAccess { object, field } => {
            if let ExpressionKind::PrimitiveType(name) = &object.kind {
                return primitive_members::bound(ctx, *name, field, expr.span);
            }
            access::field_access(ctx, object, field, expr.span)
        }
        ExpressionKind::SafeFieldAccess { object, field } => {
            access::safe_field_access(ctx, object, field, expr.span)
        }
        ExpressionKind::TupleAccess { object, index } => {
            access::tuple_access(ctx, object, *index, expr.span)
        }
        ExpressionKind::Await(future) => concurrency::await_expr(ctx, future, expr.span),
        ExpressionKind::AwaitAll(futures) => concurrency::await_all_expr(ctx, futures, expr.span),

        ExpressionKind::FunctionCall {
            callee,
            args,
            generic_args,
        } => calls::function_call(ctx, callee, args, generic_args, expr.span),
        ExpressionKind::MethodCall {
            object,
            method,
            method_span,
            args,
            ..
        } => calls::method_call(
            ctx,
            object,
            calls::CalledMethod {
                method,
                method_span: *method_span,
                args,
                span: expr.span,
            },
        ),
        ExpressionKind::SafeMethodCall {
            object,
            method,
            method_span,
            args,
            ..
        } => calls::safe_method_call(
            ctx,
            object,
            calls::CalledMethod {
                method,
                method_span: *method_span,
                args,
                span: expr.span,
            },
        ),

        ExpressionKind::New {
            class_name,
            args,
            generic_args,
        } => allocation::new_expr(
            ctx,
            class_name,
            args,
            generic_args,
            allocation::AllocShape::Heap,
            expr.span,
        ),
        ExpressionKind::ArenaAllocate {
            class_name,
            args,
            generic_args,
        } => allocation::arena_allocate(ctx, class_name, args, generic_args, expr.span),
        ExpressionKind::Share(operand) => mem::ownership_verbs::share(ctx, operand, expr.span),
        ExpressionKind::Unshare(operand) => mem::ownership_verbs::transition(
            ctx,
            mem::ownership_verbs::Transition::Unshare,
            operand,
            expr.span,
        ),
        ExpressionKind::Downgrade(operand) => mem::ownership_verbs::transition(
            ctx,
            mem::ownership_verbs::Transition::Downgrade,
            operand,
            expr.span,
        ),
        ExpressionKind::Upgrade(operand) => mem::ownership_verbs::transition(
            ctx,
            mem::ownership_verbs::Transition::Upgrade,
            operand,
            expr.span,
        ),
        ExpressionKind::Copy(operand) => {
            value_gestures::lower(ctx, ValueGesture::Copy, operand, expr.span)
        }
        ExpressionKind::Own(operand) => {
            value_gestures::lower(ctx, ValueGesture::Own, operand, expr.span)
        }
        ExpressionKind::Mutable(operand) => value_gestures::lower_mutable(ctx, operand, expr.span),
        ExpressionKind::NewArray {
            element_type,
            count,
            data_init,
        } => allocation::new_array(
            ctx,
            allocation::ArrayAllocation {
                element_type,
                count,
                data_init: *data_init,
            },
            expr.span,
        ),
        ExpressionKind::SizeOf(target_type) => layout_query::size_of(ctx, target_type, expr.span),
        ExpressionKind::OffsetOf { target_type, field } => {
            layout_query::offset_of(ctx, target_type, field, expr.span)
        }
        ExpressionKind::StructInit {
            name,
            name_span,
            fields,
            spread,
        } => mem::struct_literal::struct_init(
            ctx,
            mem::struct_literal::StructLiteral {
                name,
                fields,
                spread: spread.as_deref(),
                span: expr.span,
                name_span: *name_span,
            },
        ),

        ExpressionKind::Match { value, arms } => match_expr::check(ctx, value, arms, expr.span),

        ExpressionKind::MatchType { scrutinee, arms } => {
            match_type::check(ctx, scrutinee, arms, expr.span)
        }

        ExpressionKind::Lambda { is_async: true, .. } => {
            ctx.err(SemanticError::lambda_not_implemented(expr.span));
            ctx.make_error(expr.span, HirType::Error)
        }
        ExpressionKind::Lambda {
            params,
            body,
            is_async: false,
        } => lambda::check(ctx, params, body, expr.span),

        ExpressionKind::Error => error_placeholder(ctx, expr),
    }
}

/// Whether lowering this node can execute user code — a call, a constructor,
/// a concurrency op — and so may reallocate or shrink an array whose `.length`
/// a symbolic bound relies on. Such a node drops every length bound before it
/// is lowered, so a later `arr[i]` falls back to the runtime guard; the pass
/// does not track which array is affected.
///
/// Nested calls need not be listed: post-order lowering fires this on the
/// inner node first, before the enclosing index is checked. The answer is an
/// over-approximation on purpose, because a false negative lets a stale bound
/// elide an out-of-bounds access: any new code-running `ExpressionKind` must
/// be added here.
fn kind_may_run_arbitrary_code(kind: &ExpressionKind) -> bool {
    matches!(
        kind,
        ExpressionKind::FunctionCall { .. }
            | ExpressionKind::MethodCall { .. }
            | ExpressionKind::SafeMethodCall { .. }
            | ExpressionKind::New { .. }
            | ExpressionKind::ArenaAllocate { .. }
            | ExpressionKind::Spawn(_)
            | ExpressionKind::Await(_)
            | ExpressionKind::AwaitAll(_)
    )
}

/// `lhs ?? rhs` — null coalesce. The result type peels one
/// `Nullable<T>` wrapper from `lhs` (so `Nullable<T> ?? T` → `T`),
/// or stays `lhs.ty` for non-Nullable pointer-like types
/// (`HeapOwned<T> ?? HeapOwned<T>` → `HeapOwned<T>`). `rhs` must
/// be assignable to the result type. Non-pointer-like `lhs`
/// surfaces a typed diagnostic.
pub(super) fn check_null_coalesce(
    ctx: &mut LowerCtx,
    lhs: HirExpr,
    mut rhs: HirExpr,
    span: Span,
) -> HirExpr {
    use crate::assignability::AssignContext;

    if matches!(lhs.ty, HirType::Error) || matches!(rhs.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Error);
    }
    let result_ty = match &lhs.ty {
        HirType::Nullable(inner) => (**inner).clone(),
        ty if ty.is_pointer_like() => ty.clone(),
        other => {
            let found = ctx.pretty_type(other);
            ctx.err(SemanticError::null_coalesce_lhs_not_nullable(&found, span));
            return ctx.make_error(span, HirType::Error);
        }
    };
    // A bare literal fallback takes the payload's type (`maybe ?? 0` on a
    // `u8 | null` is a `u8`), as it does against a parameter.
    literals::adopt_literal_type(&mut rhs, &result_ty);
    if !ctx.is_assignable_in(&rhs.ty, &result_ty, AssignContext::TernaryBranch) {
        let expected = ctx.pretty_type(&result_ty);
        let actual = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::null_coalesce_rhs_mismatch(
            &expected, &actual, span,
        ));
        return ctx.make_error(span, result_ty);
    }
    rhs.widen_into(ctx.node_ids(), &result_ty);
    ctx.make_expr(
        span,
        result_ty,
        HirExprKind::NullCoalesce(axle_hir::expr::HirNullCoalesce {
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            branchless: false,
        }),
    )
}

/// Lower a parse-level `ExpressionKind::Error` to a `HirExpr::Error`
/// placeholder, so the rest of the tree still walks.
///
/// The node carries [`HirType::Error`] (the taint sentinel), not
/// [`HirType::Unit`]: an `ExpressionKind::Error` is a parse failure, not a
/// legal void value. Typing it `Error` lets downstream gates
/// (assignability, arithmetic) recognise it as already-diagnosed and
/// short-circuit, instead of misreading a concrete `Unit` and stacking a
/// second spurious diagnostic — matching the other error paths in this
/// module ([`check_null_coalesce`], identifier misses).
pub(super) fn error_placeholder(ctx: &mut LowerCtx, expr: &AstExpression) -> HirExpr {
    ctx.make_error(expr.span, HirType::Error)
}

#[cfg(test)]
mod tests;
