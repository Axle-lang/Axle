//! AST expression → HIR expression conversion dispatcher.
//!
//! Every `ExpressionKind` variant routes to a dedicated thematic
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
pub mod thin_fn;

// Flat re-exports of the grouped sub-modules. The canonical path
// is the nested one (`binary::*`, `leaves::*`, `mem::*`, `ctrl::*`,
// `coerce::*`, `dispatch::*`, `access_grp::*`) — these aliases let
// call sites stay on the shorter `super::<name>` spelling and keep
// internal reorganisations of the sub-tree free of cross-module
// import churn.
pub use access_grp::{access, lvalue, pointer_ops};
pub use binary::arith as arith_binary;
pub use binary::bit as bit_binary;
pub use binary::cmp as cmp_binary;
pub use binary::logic as logic_binary;
pub use binary::range as range_binary;
pub use coerce::{string_concat, type_ops, unary};
pub use ctrl as control;
pub use ctrl::{lambda, match_expr, match_type};
pub use dispatch::{calls, concurrency};
pub use leaves::{identifier, literals, scoped_path, self_expr};
pub use mem::{allocation, collections};

use super::ctx::LowerCtx;
use crate::error::SemanticError;
use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{ArithOp, BitOp, CmpOp, HirExpr, HirExprKind, HirType, IncDecOp, LogicOp};

/// Convert an AST expression to its HIR counterpart.
pub(crate) fn convert_expression(ctx: &mut LowerCtx, expr: &AstExpression) -> HirExpr {
    // A call / constructor / await / spawn can reallocate or shrink an
    // array whose `.length` a bounds proof relies on. This pass does not
    // track which, so any such expression drops every symbolic length
    // bound before it is lowered: an `arr[i]` after the call falls back to
    // the runtime guard. Post-order lowering means a call nested in a
    // sub-expression (`arr[f()]`) has already fired this by the time the
    // enclosing index is checked.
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
        ExpressionKind::ScopedPath {
            namespace, name, ..
        } => scoped_path::check(ctx, namespace, name, expr.span),

        ExpressionKind::Unary { op, operand } => unary::check(ctx, op, operand, expr.span),

        ExpressionKind::Binary { left, op, right } => {
            dispatch_binary(ctx, left, op, right, expr.span)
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
            ctx.err(crate::error::SemanticError::spread_outside_array_literal(
                expr.span,
            ));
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

        // `expr?` — an explicit propagation marker. Non-silence is
        // already guaranteed by the declare-or-catch rule (E0005), and
        // the runtime propagation is emitted by codegen's post-call poll
        // after the inner call, so `?` carries no HIR and no codegen:
        // lower the inner expression and return it unchanged.
        ExpressionKind::TryPropagate(inner) => convert_expression(ctx, inner),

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
        } => calls::method_call(ctx, object, method, *method_span, args, expr.span),
        ExpressionKind::SafeMethodCall {
            object,
            method,
            method_span,
            args,
            ..
        } => calls::safe_method_call(ctx, object, method, *method_span, args, expr.span),

        ExpressionKind::New {
            class_name,
            args,
            generic_args,
            shared,
        } => allocation::new_expr(ctx, class_name, args, generic_args, *shared, expr.span),
        ExpressionKind::ArenaAllocate {
            class_name,
            args,
            generic_args,
        } => allocation::arena_allocate(ctx, class_name, args, generic_args, expr.span),
        ExpressionKind::Malloc { target_type, count } => {
            allocation::malloc(ctx, target_type, count, expr.span)
        }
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

        ExpressionKind::Lambda {
            params,
            body,
            is_async,
        } => lambda::check(ctx, params, body, *is_async, expr.span),

        ExpressionKind::Error => error_placeholder(ctx, expr),
    }
}

/// Lower the right operand of `left <op> right`, under what reaching it proves.
///
/// `&&` reaches its right operand only where the left held, `||` only where it
/// did not — the same fact an `if` gives its branches, so it is recorded the
/// same way. Every analysis riding `with_narrowed_guard` gets it at once: the
/// interval that bounds an index, the nullable already peeled, the class an
/// `is` test settled. Every other operator evaluates both sides and narrows
/// nothing. Full rule: `.claude/docs/sema/typing/bounds-analysis.md`.
fn lower_right_operand(
    ctx: &mut LowerCtx,
    op: &AstBinaryOp,
    lhs: &HirExpr,
    right: &AstExpression,
) -> HirExpr {
    match op {
        AstBinaryOp::And => ctx.with_narrowed_guard(lhs, false, |c| convert_expression(c, right)),
        AstBinaryOp::Or => ctx.with_narrowed_guard(lhs, true, |c| convert_expression(c, right)),
        _ => convert_expression(ctx, right),
    }
}

/// Whether lowering this expression node can transitively execute user
/// code — a call, a constructor, or a concurrency op — and so may
/// reallocate or shrink an array a length bound depends on. Nested calls
/// need not be listed: post-order lowering fires this on the inner node
/// first. Kept a conservative over-approximation — a false negative would
/// let a stale length bound elide a now-out-of-bounds access, so any new
/// code-running `ExpressionKind` must be added here.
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

/// Classify a binary operator and dispatch to its thematic module.
fn dispatch_binary(
    ctx: &mut LowerCtx,
    left: &AstExpression,
    op: &AstBinaryOp,
    right: &AstExpression,
    span: Span,
) -> HirExpr {
    let lhs = convert_expression(ctx, left);
    let rhs = lower_right_operand(ctx, op, &lhs, right);

    match op {
        // `+` is overloaded: arith vs string concat. The decision lives in
        // a single helper so the dispatcher itself does *not* mix the two
        // themes.
        AstBinaryOp::Add => route_add(ctx, lhs, rhs, span),

        AstBinaryOp::Sub => arith_binary::check(ctx, ArithOp::Sub, lhs, rhs, span),
        AstBinaryOp::Mul => arith_binary::check(ctx, ArithOp::Mul, lhs, rhs, span),
        AstBinaryOp::Div => arith_binary::check(ctx, ArithOp::Div, lhs, rhs, span),
        AstBinaryOp::Mod => arith_binary::check(ctx, ArithOp::Mod, lhs, rhs, span),

        AstBinaryOp::Eq => cmp_binary::equality(ctx, CmpOp::Eq, lhs, rhs, span),
        AstBinaryOp::NotEq => cmp_binary::equality(ctx, CmpOp::NotEq, lhs, rhs, span),
        AstBinaryOp::Less => cmp_binary::ordering(ctx, CmpOp::Less, lhs, rhs, span),
        AstBinaryOp::LessEq => cmp_binary::ordering(ctx, CmpOp::LessEq, lhs, rhs, span),
        AstBinaryOp::Greater => cmp_binary::ordering(ctx, CmpOp::Greater, lhs, rhs, span),
        AstBinaryOp::GreaterEq => cmp_binary::ordering(ctx, CmpOp::GreaterEq, lhs, rhs, span),

        AstBinaryOp::And => logic_binary::check(ctx, LogicOp::And, lhs, rhs, span),
        AstBinaryOp::Or => logic_binary::check(ctx, LogicOp::Or, lhs, rhs, span),

        AstBinaryOp::BitAnd => bit_binary::check(ctx, BitOp::And, lhs, rhs, span),
        AstBinaryOp::BitOr => bit_binary::check(ctx, BitOp::Or, lhs, rhs, span),
        AstBinaryOp::BitXor => bit_binary::check(ctx, BitOp::Xor, lhs, rhs, span),
        AstBinaryOp::ShiftLeft => bit_binary::check(ctx, BitOp::Shl, lhs, rhs, span),
        AstBinaryOp::ShiftRight => bit_binary::check(ctx, BitOp::Shr, lhs, rhs, span),
        AstBinaryOp::UShiftRight => bit_binary::check(ctx, BitOp::Ushr, lhs, rhs, span),

        AstBinaryOp::Range => range_binary::check(ctx, false, lhs, rhs, span),
        AstBinaryOp::RangeInclusive => range_binary::check(ctx, true, lhs, rhs, span),

        AstBinaryOp::NullCoalesce => check_null_coalesce(ctx, lhs, rhs, span),
    }
}

/// `lhs ?? rhs` — null coalesce. The result type peels one
/// `Nullable<T>` wrapper from `lhs` (so `Nullable<T> ?? T` → `T`),
/// or stays `lhs.ty` for non-Nullable pointer-like types
/// (`HeapOwned<T> ?? HeapOwned<T>` → `HeapOwned<T>`). `rhs` must
/// be assignable to the result type. Non-pointer-like `lhs`
/// surfaces a typed diagnostic.
fn check_null_coalesce(ctx: &mut LowerCtx, lhs: HirExpr, rhs: HirExpr, span: Span) -> HirExpr {
    use crate::assignability::AssignContext;
    if matches!(lhs.ty, HirType::Error) || matches!(rhs.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Error);
    }
    let result_ty = match &lhs.ty {
        HirType::Nullable(inner) => (**inner).clone(),
        ty if ty.is_pointer_like() => ty.clone(),
        other => {
            let found = ctx.pretty_type(other);
            ctx.err(crate::error::SemanticError::null_coalesce_lhs_not_nullable(
                &found, span,
            ));
            return ctx.make_error(span, HirType::Error);
        }
    };
    if !ctx.is_assignable_in(&rhs.ty, &result_ty, AssignContext::TernaryBranch) {
        let expected = ctx.pretty_type(&result_ty);
        let actual = ctx.pretty_type(&rhs.ty);
        ctx.err(crate::error::SemanticError::null_coalesce_rhs_mismatch(
            &expected, &actual, span,
        ));
        return ctx.make_error(span, result_ty);
    }
    ctx.make_expr(
        span,
        result_ty,
        HirExprKind::NullCoalesce(axle_hir::HirNullCoalesce {
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            branchless: false,
        }),
    )
}

/// Lower a parse-level `ExpressionKind::Error` to a `HirExpr::Error`
/// placeholder, so the rest of the tree still walks.
///
/// The node carries `HirType::Error` (the taint sentinel), not
/// `HirType::Unit`: an `ExpressionKind::Error` is a parse failure, not a
/// legal void value. Typing it `Error` lets downstream gates
/// (assignability, arithmetic) recognise it as already-diagnosed and
/// short-circuit, instead of misreading a concrete `Unit` and stacking a
/// second spurious diagnostic — matching the other error paths in this
/// module (`check_null_coalesce`, identifier misses).
pub(super) fn error_placeholder(ctx: &mut LowerCtx, expr: &AstExpression) -> HirExpr {
    ctx.make_error(expr.span, HirType::Error)
}

/// Route a `+` whose operands have already been lowered. A `String`
/// operand selects [`string_concat::concat_two`]; an array operand
/// selects array concatenation ([`collections::build_array_concat`], the
/// same lowering as `[ ...lhs, ...rhs ]`); otherwise the operands are
/// numeric and the call lands on [`arith_binary::check`] for an arith-add.
/// Centralising this here keeps thematic concerns out of the dispatcher's
/// `match` arm — adding a new "+" overload only edits this single function.
fn route_add(ctx: &mut LowerCtx, lhs: HirExpr, rhs: HirExpr, span: Span) -> HirExpr {
    if matches!(lhs.ty, HirType::String) || matches!(rhs.ty, HirType::String) {
        return string_concat::concat_two(ctx, lhs, rhs, span);
    }
    let lhs_arr = mem::array_concat::array_source_elem(&lhs.ty).is_some();
    let rhs_arr = mem::array_concat::array_source_elem(&rhs.ty).is_some();
    if lhs_arr || rhs_arr {
        // `T[] + T[]` is `[ ...lhs, ...rhs ]`. Exactly one array operand is
        // a type error (E0736 on the non-array side) — `+` is not defined
        // between an array and a scalar.
        if lhs_arr && rhs_arr {
            return mem::array_concat::build_array_concat(
                ctx,
                vec![
                    axle_hir::HirArraySegment::Spread(lhs),
                    axle_hir::HirArraySegment::Spread(rhs),
                ],
                span,
            );
        }
        let non_array = if lhs_arr { &rhs.ty } else { &lhs.ty };
        let found = ctx.pretty_type(non_array);
        ctx.err(crate::error::SemanticError::spread_operand_not_array(
            &found, span,
        ));
        return ctx.make_error(span, HirType::Error);
    }
    arith_binary::check(ctx, ArithOp::Add, lhs, rhs, span)
}

#[cfg(test)]
mod tests;
