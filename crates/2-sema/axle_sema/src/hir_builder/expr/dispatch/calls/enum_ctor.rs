//! `Enum::Variant(args)` call lowering — the enum-constructor path of a
//! scoped call. Split out of `free_function` so the free-call router and
//! the variant-arity/assignability check each own one file.

use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::build::NodeBuilder;
use axle_hir::{HirExpr, HirExprKind, HirType};

use super::signature::{wrap_implicit_widening, wrap_nullable_param};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;

/// If `namespace::name` names an enum variant, lower it to an `EnumCtor`.
/// The variant's (name, index, discriminant, field types) are snapshotted
/// under an immutable borrow before any `ctx.err`.
pub(super) fn try_path(
    ctx: &mut LowerCtx,
    namespace: &AstExpression,
    name: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    let ns_id = match &namespace.kind {
        ExpressionKind::Identifier(n) => ctx.naming.ids.lookup_type(n)?,
        _ => return None,
    };
    // `TypeId.0` is the index into `types` (the program's `id == index`
    // invariant), so address the slot directly — the same O(1) access the
    // rest of the crate uses (`type_def`, `return_ty.rs`, `method.rs`)
    // instead of an O(types) linear scan. `.get` keeps it panic-safe: a
    // stale id degrades to `None`, exactly like the old `find` miss.
    let (enum_name, idx, disc, field_tys) =
        ctx.program
            .types
            .get(ns_id.0 as usize)
            .and_then(|(_, d)| match d {
                axle_hir::HirTypeDef::Enum {
                    name: enum_name,
                    variants,
                    ..
                } => variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == *name)
                    .map(|(i, v)| {
                        (
                            enum_name.clone(),
                            i as u32,
                            v.discriminant,
                            v.fields.clone(),
                        )
                    }),
                _ => None,
            })?;
    Some(lower_enum_ctor(
        ctx,
        ResolvedVariant {
            enum_id: ns_id,
            enum_name: &enum_name,
            variant: name,
            variant_index: idx,
            discriminant: disc,
            field_tys: &field_tys,
        },
        args,
        span,
    ))
}

/// The resolved shape of an enum variant at a construction site: the
/// owning enum plus the specific variant's index, discriminant and
/// field types. Grouped so the descriptor travels as one named unit.
struct ResolvedVariant<'a> {
    enum_id: axle_hir::TypeId,
    enum_name: &'a str,
    variant: &'a str,
    variant_index: u32,
    discriminant: i64,
    field_tys: &'a [HirType],
}

/// Lower `Enum::Variant(args)` to a typed `HirExprKind::EnumCtor`, checking
/// payload arity and per-field assignability against the variant's declared
/// field types. A mismatch is a typed error but still yields a ctor node
/// typed `User(enum)` so downstream stays well-typed.
fn lower_enum_ctor(
    ctx: &mut LowerCtx,
    v: ResolvedVariant<'_>,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    let mut payload: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    if payload.len() != v.field_tys.len() {
        ctx.err(SemanticError::enum_ctor_arity(
            v.enum_name,
            v.variant,
            v.field_tys.len(),
            payload.len(),
            span,
        ));
        return ctx.make_error(span, HirType::User(v.enum_id));
    }
    for (arg, fty) in payload.iter_mut().zip(v.field_tys.iter()) {
        if matches!(arg.ty, HirType::Error) {
            continue;
        }
        if !ctx.is_assignable_in(
            &arg.ty,
            fty,
            crate::assignability::AssignContext::VariableInit,
        ) {
            let expected = ctx.pretty_type(fty);
            let got = ctx.pretty_type(&arg.ty);
            ctx.err(SemanticError::enum_ctor_arg_type(
                v.enum_name,
                v.variant,
                &expected,
                &got,
                arg.span,
            ));
            continue;
        }
        // A payload field is an assignment slot like any other, so the operand
        // is materialised into it here rather than left at its own type. An
        // `i32` accepted into an `i64` field and handed to codegen unwrapped
        // is a four-byte store into an eight-byte slot: the remaining bytes
        // keep whatever was there, and only the union's zeroing and a
        // little-endian layout make the value read back.
        wrap_implicit_widening(ctx.node_ids(), arg, fty);
        wrap_nullable_param(ctx.node_ids(), arg, fty);
    }
    ctx.make_expr(
        span,
        HirType::User(v.enum_id),
        HirExprKind::EnumCtor {
            enum_ty: v.enum_id,
            variant_index: v.variant_index,
            discriminant: v.discriminant,
            payload,
        },
    )
}
