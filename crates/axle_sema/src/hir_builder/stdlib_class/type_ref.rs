//! `HirTypeRef` (serialised stdlib metadata shape) → `HirType`
//! resolution + the small visibility-enum mapping. Both are pure
//! data-driven mappers used by every helper in the stdlib_class
//! synthesis pipeline.

use super::LowerCtx;
use super::{synthesize, synthesize_enum, synthesize_trait};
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
        User(name) => resolve_user_type_ref(ctx, name, span),
        HeapOwned(inner) => {
            // A class name already resolves to `HeapOwned(User(..))`
            // (`resolve_user_type` wraps `class_type_ids`). An explicit
            // `HeapOwned<Class>` — e.g. a method return type captured into
            // metadata as `HeapOwned<StringBuilder>` and re-lowered here —
            // must not stack a second wrapper, or the round-trip yields
            // `StringBuilder**` and breaks chained calls. Collapse ONLY
            // that artefact (inner is the class-wrapping `HeapOwned(User)`);
            // any other nested ownership is left intact.
            match lower_type_ref(ctx, inner, span) {
                HirType::HeapOwned(boxed) if matches!(*boxed, HirType::User(_)) => {
                    HirType::HeapOwned(boxed)
                }
                other => HirType::HeapOwned(Box::new(other)),
            }
        }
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
        Task(inner) => HirType::Task(Box::new(lower_type_ref(ctx, inner, span))),
        Future(inner) => HirType::Future(Box::new(lower_type_ref(ctx, inner, span))),
        Ptr(None) => HirType::Ptr(None),
        Ptr(Some(inner)) => HirType::Ptr(Some(Box::new(lower_type_ref(ctx, inner, span)))),
        TypeParam(idx) => HirType::TypeParam(*idx),
        Function {
            params,
            return_type,
            is_async,
            is_variadic,
        } => HirType::Function(axle_hir::FunctionSig {
            params: params
                .iter()
                .map(|p| lower_type_ref(ctx, p, span))
                .collect(),
            return_type: Box::new(lower_type_ref(ctx, return_type, span)),
            is_async: *is_async,
            is_variadic: *is_variadic,
        }),
    }
}

/// Resolve a metadata `User(name)` reference to a `HirType`, synthesising
/// the named type from `stdlib_meta.bin` on demand when it isn't in the
/// type table yet. The fallbacks run in order — class, trait, enum —
/// each materialising its kind so a forward / cross-module reference
/// resolves to a real `User(TypeId)`; the `lookup_type` guard inside each
/// synthesiser short-circuits any cycle. An unresolved name pushes
/// `stdlib_metadata_unknown_type` and degrades to `HirType::Error`.
fn resolve_user_type_ref(ctx: &mut LowerCtx, name: &str, span: Span) -> HirType {
    if let Some(ty) = ctx.naming.resolve_user_type(name) {
        return ty;
    }
    // A sibling class named by a signature (`Pattern.matcher() : Matcher`).
    if ctx.stdlib_meta.find_class_any_module(name).is_some() {
        // Best-effort: the synthesis result is intentionally dropped — success
        // is observed by the `resolve_user_type` re-check just below, and a
        // failure degrades to the `stdlib_metadata_unknown_type` diagnostic at
        // the end of this function rather than aborting here.
        let _ = synthesize(ctx, name, span);
        if let Some(ty) = ctx.naming.resolve_user_type(name) {
            return ty;
        }
    }
    // A trait receiver (`execute(Runnable)`, `Closeable`).
    if ctx.stdlib_meta.find_trait_any_module(name).is_some() {
        // Best-effort (see the class branch): the result is dropped; the
        // `resolve_user_type` re-check confirms success and the trailing
        // diagnostic covers a miss.
        let _ = synthesize_trait(ctx, name, span);
        if let Some(ty) = ctx.naming.resolve_user_type(name) {
            return ty;
        }
    }
    // An enum-typed signature (`FileOutputStream(path, FileOpenMode)`).
    if ctx.stdlib_meta.find_enum_any_module(name).is_some() {
        // Best-effort (see the class branch): the result is dropped; the
        // `resolve_user_type` re-check confirms success and the trailing
        // diagnostic covers a miss.
        let _ = synthesize_enum(ctx, name, span);
        if let Some(ty) = ctx.naming.resolve_user_type(name) {
            return ty;
        }
    }
    ctx.err(SemanticError::stdlib_metadata_unknown_type(name, span));
    HirType::Error
}

/// Resolve a native fn's declared `throws` class names (from
/// [`axle_hir::stdlib_metadata::HirFunctionExport::throws`]) to
/// `HirType`s.
///
/// Each entry names an exception class; resolution mirrors the
/// `User(name)` branch of [`lower_type_ref`] — re-entering
/// `synthesize` for a class not yet materialised. Names may be
/// module-qualified (`"std/lang::IOException"`); only the trailing
/// `::` segment is used.
///
/// This is what keeps a native stdlib method's `throws` contract
/// alive in the synthesised HIR — `may_throw::compute` reads
/// `HirFunction.throws`, so without this every native method would
/// look non-throwing and codegen would drop the post-call
/// `axle_has_exception` poll even for `HashMap.get` & friends.
pub(super) fn resolve_throws_names(
    ctx: &mut LowerCtx,
    throws: &[String],
    span: Span,
) -> Vec<HirType> {
    throws
        .iter()
        .map(|name| {
            let short = name.rsplit("::").next().unwrap_or(name);
            if let Some(ty) = ctx.naming.resolve_user_type(short) {
                return ty;
            }
            if ctx.stdlib_meta.find_class_any_module(short).is_some() {
                // Best-effort: the synthesis result is dropped; the
                // `resolve_user_type` re-check below observes success, and a
                // miss falls through to `stdlib_metadata_unknown_type`.
                let _ = synthesize(ctx, short, span);
                if let Some(ty) = ctx.naming.resolve_user_type(short) {
                    return ty;
                }
            }
            ctx.err(SemanticError::stdlib_metadata_unknown_type(short, span));
            HirType::Error
        })
        .collect()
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
