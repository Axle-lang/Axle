//! `HirTypeRef` (serialised stdlib metadata shape) → `HirType`
//! resolution + the small visibility-enum mapping. Both are pure
//! data-driven mappers used by every helper in the stdlib_class
//! synthesis pipeline.

use super::LowerCtx;
use crate::error::SemanticError;
use axle_ast::Span;
use axle_hir::stdlib_metadata::HirTypeRef;
use axle_hir::HirType;

/// Convert the serialisable `HirTypeRef` shape to a `HirType`.
/// User-named references that don't resolve push a typed
/// `stdlib_metadata_unknown_type` diagnostic and return
/// `HirType::Error`. The Error type is absorbed by assignability /
/// `assert_well_formed` so the compile fails cleanly with a pointer
/// to the stale `stdlib_meta.bin` instead of a downstream
/// `HIR_TYPE_ERROR_REACHED_CODEGEN` panic.
pub(super) fn lower_type_ref(ctx: &mut LowerCtx, r: &HirTypeRef, span: Span) -> HirType {
    use HirTypeRef::*;
    match r {
        Void => HirType::Unit,
        Bool => HirType::Bool,
        I8 => HirType::I8,
        I16 => HirType::I16,
        I32 => HirType::I32,
        I64 => HirType::I64,
        F32 => HirType::F32,
        F64 => HirType::F64,
        Char => HirType::Char,
        String => HirType::String,
        User(name) => match ctx.naming.resolve_user_type(name) {
            Some(ty) => ty,
            None => {
                ctx.err(SemanticError::stdlib_metadata_unknown_type(name, span));
                HirType::Error
            }
        },
        HeapOwned(inner) => HirType::HeapOwned(Box::new(lower_type_ref(ctx, inner, span))),
        HeapShared(inner) => HirType::HeapShared(Box::new(lower_type_ref(ctx, inner, span))),
        ArenaRef(inner) => HirType::ArenaRef(
            Box::new(lower_type_ref(ctx, inner, span)),
            axle_hir::ArenaId::new(0),
        ),
        Borrow(inner) => HirType::Borrow(Box::new(lower_type_ref(ctx, inner, span))),
        Nullable(inner) => HirType::Nullable(Box::new(lower_type_ref(ctx, inner, span))),
        Array { elem, size } => HirType::Array {
            elem: Box::new(lower_type_ref(ctx, elem, span)),
            size: match size {
                Some(n) => axle_hir::ArraySize::Static(*n),
                None => axle_hir::ArraySize::Dynamic,
            },
        },
        Tuple(parts) => {
            HirType::Tuple(parts.iter().map(|p| lower_type_ref(ctx, p, span)).collect())
        }
        Range(inner) => HirType::Range(Box::new(lower_type_ref(ctx, inner, span))),
        Future(inner) => HirType::Future(Box::new(lower_type_ref(ctx, inner, span))),
        AsyncFuture(inner) => HirType::AsyncFuture(Box::new(lower_type_ref(ctx, inner, span))),
    }
}

/// Mirror the stdlib-metadata visibility enum into the AST one used
/// by `FieldLayoutEntry`. Trivial 1-to-1 mapping kept here so
/// callers don't have to depend on both crates' enum paths.
pub(super) fn stdlib_visibility_to_ast(
    v: axle_hir::stdlib_metadata::Visibility,
) -> axle_ast::Visibility {
    match v {
        axle_hir::stdlib_metadata::Visibility::Public => axle_ast::Visibility::Public,
        axle_hir::stdlib_metadata::Visibility::Protected => axle_ast::Visibility::Protected,
        axle_hir::stdlib_metadata::Visibility::Private => axle_ast::Visibility::Private,
    }
}
