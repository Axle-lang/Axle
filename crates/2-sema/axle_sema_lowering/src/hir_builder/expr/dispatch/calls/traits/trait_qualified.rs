//! `Trait::method(value, args…)` — a call that names the trait it means.
//!
//! The qualified form is how a caller picks between two traits that both give
//! a type a method of the same name, where the bare `value.method()` is
//! ambiguous (E0785). It is accepted for any value the trait reaches:
//!
//! | The value | The call |
//! |---|---|
//! | given the trait by an impl block | the block's body, statically |
//! | a class implementing the trait, or a value typed by it | dispatch through the trait |
//! | a struct or enum naming the trait in its header | boxed into the trait, then dispatched |
//!
//! Anything else does not satisfy the trait (E0601). Entry: the trait the path
//! names and the call as written. Exit: the lowered call, or an error node with
//! its diagnostic filed.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::program;
use axle_hir::program::collect_trait_closure;
use axle_hir::program::HirTypeDef;

use super::trait_fallback::{impl_receiver_type, impl_row_call};
use super::{trait_dispatch, try_box_coercion};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::CalledMethod;

/// Lower `trait_id::method(args)`, the first argument being the receiver.
pub(crate) fn trait_qualified_call(
    ctx: &mut LowerCtx,
    trait_id: TypeId,
    call: CalledMethod<'_>,
) -> HirExpr {
    let CalledMethod {
        method,
        method_span,
        args,
        span,
    } = call;
    let Some((receiver_ast, rest)) = args.split_first() else {
        ctx.err(SemanticError::wrong_argument_count(1, 0, span));
        return ctx.make_error(span, HirType::Error);
    };
    let mut receiver = convert_expression(ctx, receiver_ast);
    if matches!(receiver.ty, HirType::Error) {
        ctx.walk_args_for_errors(rest);
        return ctx.make_error(span, HirType::Error);
    }
    let receiver_ty = impl_receiver_type(&receiver).clone();
    if ctx
        .program
        .impl_method(trait_id, &receiver_ty, method)
        .is_some()
    {
        let extra: Vec<HirExpr> = rest.iter().map(|a| convert_expression(ctx, a)).collect();
        if let Some(lowered) = impl_row_call(ctx, &receiver, trait_id, method, &extra, span) {
            return lowered;
        }
    }
    if !reaches_through_the_trait(ctx, &mut receiver, trait_id) {
        let shown = ctx.pretty_type(&receiver_ty);
        let bound = ctx.pretty_type(&HirType::User(trait_id));
        ctx.err(SemanticError::trait_bound_not_satisfied(
            &shown, &bound, span,
        ));
        ctx.walk_args_for_errors(rest);
        return ctx.make_error(span, HirType::Error);
    }
    trait_dispatch::trait_method_call(
        ctx,
        receiver,
        trait_id,
        CalledMethod {
            method,
            method_span,
            args: rest,
            span,
        },
    )
}

/// Whether `receiver` can be dispatched through `trait_id`: a class
/// implementing it or a value typed by a trait whose closure holds it passes
/// as it is, and a struct or enum naming it is boxed into it in place.
fn reaches_through_the_trait(ctx: &mut LowerCtx, receiver: &mut HirExpr, trait_id: TypeId) -> bool {
    let named = impl_receiver_type(receiver).clone();
    let Some(id) = named.peel_class_id() else {
        return try_box_coercion(ctx, receiver, &HirType::User(trait_id));
    };
    match ctx.program.type_def(id) {
        HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } => {
            program::class_declares_trait(&ctx.program.types, id, trait_id)
        }
        HirTypeDef::Trait { .. } => {
            let mut closure = Vec::new();
            collect_trait_closure(&ctx.program, id, &mut closure);
            id == trait_id || closure.contains(&trait_id)
        }
        HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
            try_box_coercion(ctx, receiver, &HirType::User(trait_id))
        }
    }
}
