//! `HirTypeRef` (serialised stdlib metadata shape) → `HirType`
//! resolution + the small visibility-enum mapping. Both are pure
//! data-driven mappers used by every helper in the stdlib_class
//! synthesis pipeline.

use super::LowerCtx;
use axle_hir::stdlib_metadata::HirTypeRef;
use axle_hir::HirType;

/// Convert the serialisable `HirTypeRef` shape to a `HirType`.
/// User-named references fall back to `HirType::Error` when the
/// target type hasn't been registered — reviewer S2-001 flagged the
/// old `Unit` fallback as silently producing void-typed params that
/// reach codegen. `HirType::Error` is absorbed by the assignability
/// / `assert_well_formed` gates before emission, so a missing
/// stdlib type dependency surfaces as a compile-time signal instead
/// of an ABI corruption.
pub(super) fn lower_type_ref(ctx: &LowerCtx, r: &HirTypeRef) -> HirType {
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
        User(name) => match ctx.naming.ids.lookup_type(name) {
            Some(id) if ctx.naming.sigs.class_type_ids.contains(&id) => {
                HirType::HeapOwned(Box::new(HirType::User(id)))
            }
            Some(id) => HirType::User(id),
            // Unresolved stdlib user type — a metadata-build problem,
            // not user code. Surfaces as `HirType::Error` in the
            // consumed signatures; user-facing `resolve_type` has its
            // own `undefined_type` diagnostic.
            None => HirType::Error,
        },
        HeapOwned(inner) => HirType::HeapOwned(Box::new(lower_type_ref(ctx, inner))),
        HeapShared(inner) => HirType::HeapShared(Box::new(lower_type_ref(ctx, inner))),
        ArenaRef(inner) => HirType::ArenaRef(
            Box::new(lower_type_ref(ctx, inner)),
            axle_hir::ArenaId::new(0),
        ),
        Borrow(inner) => HirType::Borrow(Box::new(lower_type_ref(ctx, inner))),
        Nullable(inner) => HirType::Nullable(Box::new(lower_type_ref(ctx, inner))),
        Array { elem, size } => HirType::Array {
            elem: Box::new(lower_type_ref(ctx, elem)),
            size: match size {
                Some(n) => axle_hir::ArraySize::Static(*n),
                None => axle_hir::ArraySize::Dynamic,
            },
        },
        Tuple(parts) => HirType::Tuple(parts.iter().map(|p| lower_type_ref(ctx, p)).collect()),
        Range(inner) => HirType::Range(Box::new(lower_type_ref(ctx, inner))),
        Future(inner) => HirType::Future(Box::new(lower_type_ref(ctx, inner))),
        AsyncFuture(inner) => HirType::AsyncFuture(Box::new(lower_type_ref(ctx, inner))),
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
