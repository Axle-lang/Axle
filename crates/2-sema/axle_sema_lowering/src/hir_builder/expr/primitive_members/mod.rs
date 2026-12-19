//! Members written on a primitive type: `i8::MAX`, `i8::from(x)`, `char::from(n)`,
//! and the `c.code` read of a character.
//!
//! The head of `i8::from(x)` is a type ([`ExpressionKind::PrimitiveType`]), so the
//! member after it is looked up on the type, never on a value. A conversion is
//! written on its **target** (`i8::from(x)` reads "an `i8` from `x`"), which is why
//! the fallible and saturating spellings live here and not as methods of the
//! source: the target is the type whose window decides the answer.
//!
//! Entry: the three door functions below, called from member access, method call
//! and the expression dispatcher once they see a primitive type as the head.
//! Exit: a typed `HirExpr`, an error node after a diagnostic, never a panic.

mod convert;

use axle_diagnostics::Span;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_ast::expression::{Expression as AstExpression, PrimitiveTypeName};
use axle_hir::expr::{HirCastExpr, HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// The HIR type a primitive type name denotes.
fn hir_type_of(name: PrimitiveTypeName) -> HirType {
    match name {
        PrimitiveTypeName::I8 => HirType::I8,
        PrimitiveTypeName::I16 => HirType::I16,
        PrimitiveTypeName::I32 => HirType::I32,
        PrimitiveTypeName::I64 => HirType::I64,
        PrimitiveTypeName::U8 => HirType::U8,
        PrimitiveTypeName::U16 => HirType::U16,
        PrimitiveTypeName::U32 => HirType::U32,
        PrimitiveTypeName::U64 => HirType::U64,
        PrimitiveTypeName::F32 => HirType::F32,
        PrimitiveTypeName::F64 => HirType::F64,
        PrimitiveTypeName::Char => HirType::Char,
    }
}

/// A primitive type used as a value: `let x = i32;`, `f(u8)`.
pub(crate) fn bare_type(ctx: &mut LowerCtx, name: PrimitiveTypeName, span: Span) -> HirExpr {
    ctx.err(SemanticError::primitive_type_not_a_value(
        name.spelling(),
        span,
    ));
    ctx.make_error(span, HirType::Error)
}

/// `T::MIN` / `T::MAX`: the bound of an integer type, an integer literal of that
/// type so the bound meets every rule a literal meets.
pub(crate) fn bound(
    ctx: &mut LowerCtx,
    name: PrimitiveTypeName,
    member: &str,
    span: Span,
) -> HirExpr {
    let ty = hir_type_of(name);
    let value = match (ty.int_kind(), member) {
        (Some(kind), "MIN") => kind.min(),
        (Some(kind), "MAX") => kind.max(),
        (Some(_), _) | (None, _) => {
            ctx.err(SemanticError::primitive_type_member_unknown(
                name.spelling(),
                member,
                span,
            ));
            return ctx.make_error(span, HirType::Error);
        }
    };
    ctx.make_expr(span, ty, HirExprKind::IntLiteral(value))
}

/// `T.<method>(args)`: one of the three conversions, or a diagnostic for a name
/// the type does not have.
pub(crate) fn call(
    ctx: &mut LowerCtx,
    name: PrimitiveTypeName,
    method: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    match convert::ConversionCall::named(method) {
        Some(conversion) => convert::lower(ctx, name, conversion, args, span),
        None => {
            ctx.err(SemanticError::primitive_type_member_unknown(
                name.spelling(),
                method,
                span,
            ));
            ctx.walk_args_for_errors(args);
            ctx.make_error(span, HirType::Error)
        }
    }
}

/// `c.code`: the code point of a character, as a `u32`. Resolved by the
/// built-in property table, which is why this takes no field name.
pub(crate) fn char_code(ctx: &mut LowerCtx, receiver: HirExpr, span: Span) -> HirExpr {
    let code_type = HirType::U32;
    // Same width, so the cast reinterprets the bits and emits nothing.
    ctx.make_expr(
        span,
        code_type.clone(),
        HirExprKind::Cast(cast_node(receiver, code_type, CastKind::Reinterpret)),
    )
}

/// A cast node of `kind` to `to`, its signedness and fit left to the analyses
/// that stamp them.
fn cast_node(source: HirExpr, to: HirType, kind: CastKind) -> HirCastExpr {
    HirCastExpr {
        signedness: ScalarSignedness::default(),
        expr: Box::new(source),
        to,
        kind,
        narrowing_fit: Default::default(),
    }
}

#[cfg(test)]
mod tests;
