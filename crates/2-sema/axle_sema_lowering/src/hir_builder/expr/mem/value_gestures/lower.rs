//! Lowering of `copy a` and `own a` into the call each one stands for.
//!
//! Entry: the gesture's operand as the AST holds it. Exit: a call to the
//! struct's synthesised copy or transfer, typed as the struct. An operand the
//! gesture has no meaning for is reported once and the line keeps its type, so
//! it earns no second diagnostic. `own` of a value that is not a struct and
//! `mut` of any value are grants, not calls: see [`super::grants`].

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::{HirCallTarget, HirExpr};
use axle_hir::pretty;

use super::contract;
use super::functions;
use super::grants::ArgumentGrant;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;

/// The two gestures a caller writes over a struct value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueGesture {
    /// `copy a` — an independent duplicate; the source stays readable.
    Copy,
    /// `own a` — the value itself, handed on; the source is dead.
    Own,
}

impl ValueGesture {
    /// The gesture as its author spells it.
    pub(crate) fn keyword(self) -> &'static str {
        match self {
            ValueGesture::Copy => "copy",
            ValueGesture::Own => "own",
        }
    }
}

/// Lower `mut operand`: the operand itself, with the grant noted for the call
/// that receives it.
pub(crate) fn lower_mutable(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    let value = convert_expression(ctx, operand);
    ArgumentGrant::Mutable.admit(ctx, value, span)
}

/// Lower `gesture operand`.
pub(crate) fn lower(
    ctx: &mut LowerCtx,
    gesture: ValueGesture,
    operand: &AstExpression,
    span: Span,
) -> HirExpr {
    let value = convert_expression(ctx, operand);
    let Some(struct_id) = struct_of(ctx, &value.ty) else {
        // `own` of an object, an array or a `Shared<T>` is the grant a call
        // writes for an `own` parameter; `copy` has no meaning for them.
        match gesture {
            ValueGesture::Own => return ArgumentGrant::Owned.admit(ctx, value, span),
            ValueGesture::Copy => {}
        }
        // An operand that already failed to lower has said why.
        if !matches!(value.ty, HirType::Error) {
            let found = pretty::pretty_type(&ctx.program.types, &value.ty);
            ctx.err(SemanticError::gesture_has_nothing_to_act_on(
                gesture.keyword(),
                &found,
                span,
            ));
        }
        return value;
    };
    let function = match gesture {
        ValueGesture::Copy => functions::copy_fn(ctx, struct_id, span),
        ValueGesture::Own => {
            // A transfer leaves its source dead, and only a binding can be dead:
            // a field or an element handed on would stay inside a value that
            // still releases it.
            if !contract::names_a_binding(&value) {
                ctx.err(SemanticError::own_of_a_projection(span));

                // Not the operand: read out of its place it would be asked
                // for the gesture this line was just refused.
                return ctx.make_error(span, value.ty);
            }
            functions::transfer_fn(ctx, struct_id, span)
        }
    };
    ctx.make_call(
        span,
        HirType::User(struct_id),
        HirCallTarget::Function(function),
        vec![value],
        span,
    )
}

/// The struct `ty` names, when it names one.
fn struct_of(ctx: &LowerCtx, ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::User(id) if ctx.program.is_struct_type(*id) => Some(*id),
        _ => None,
    }
}
