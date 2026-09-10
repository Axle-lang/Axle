//! `HirTypeRef` (serialised stdlib metadata shape) → `HirType`
//! resolution + the small visibility-enum mapping. Both are pure
//! data-driven mappers used by every helper in the stdlib_class
//! synthesis pipeline.

use axle_ast::Span;
use axle_hir::stdlib_metadata::HirTypeRef;
use axle_hir::{HirType, TupleShape};

use super::LowerCtx;
use super::{synthesize, synthesize_trait, synthesize_value_type};
use crate::error::SemanticError;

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
        U8 => HirType::U8,
        U16 => HirType::U16,
        U32 => HirType::U32,
        U64 => HirType::U64,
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
        Tuple(parts) => HirType::Tuple(TupleShape::unlabelled(
            parts.iter().map(|p| lower_type_ref(ctx, p, span)).collect(),
        )),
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
            // The stdlib metadata carries no ABI: every function type it
            // describes is one the stdlib itself declared, and the stdlib
            // is Axle on both sides of every signature it exports.
            abi: axle_hir::FnAbi::Axle,
        }),
    }
}

/// Resolve a metadata `User(name)` reference to a `HirType`, synthesising
/// the named type from `stdlib_meta.bin` on demand when it isn't in the
/// type table yet. The fallbacks run in order — class, trait, enum —
/// each materialising its kind so a forward / cross-module reference
/// resolves to a real `User(TypeId)`. Every synthesiser reserves its id and
/// registers its name before recursing, so a reference back to the type in
/// progress — a self-typed field, a method taking its own class — resolves
/// through the `lookup_type` guard to the reserved id; the one re-entry
/// that is refused is a class hierarchy that cycles through `extends`
/// (`LowerCtx::extends_in_progress`). An unresolved name pushes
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
    // A value-typed signature — an enum (`FileOutputStream(path,
    // FileOpenMode)`) or a struct (`get(url, RequestOptions)`).
    if ctx.stdlib_meta.declares_value_type(name) {
        // Best-effort (see the class branch): the result is dropped; the
        // `resolve_user_type` re-check confirms success and the trailing
        // diagnostic covers a miss.
        let _ = synthesize_value_type(ctx, name, span);
        if let Some(ty) = ctx.naming.resolve_user_type(name) {
            return ty;
        }
    }
    ctx.err(SemanticError::stdlib_metadata_unknown_type(name, span));
    HirType::Error
}

/// Resolve an extern "C" fn's declared `throws` class names (from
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
        axle_hir::stdlib_metadata::Visibility::Derived => axle_ast::Visibility::Derived,
        axle_hir::stdlib_metadata::Visibility::Private => axle_ast::Visibility::Private,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use crate::hir_builder::ctx::LowerCtx;
    use axle_hir::ArraySize;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// Every ground `HirTypeRef` variant maps to its exact `HirType`
    /// counterpart with no wrapping and no diagnostic — the base case
    /// every wrapper arm recurses down to.
    #[test]
    fn test_lower_type_ref_ground_types_map_directly() {
        let mut ctx = LowerCtx::new();
        let cases: &[(HirTypeRef, HirType)] = &[
            (HirTypeRef::Void, HirType::Unit),
            (HirTypeRef::Bool, HirType::Bool),
            (HirTypeRef::I8, HirType::I8),
            (HirTypeRef::I16, HirType::I16),
            (HirTypeRef::I32, HirType::I32),
            (HirTypeRef::I64, HirType::I64),
            (HirTypeRef::F32, HirType::F32),
            (HirTypeRef::F64, HirType::F64),
            (HirTypeRef::Char, HirType::Char),
            (HirTypeRef::String, HirType::String),
        ];
        for (r, expected) in cases {
            assert_eq!(&lower_type_ref(&mut ctx, r, sp()), expected, "for {r:?}");
        }
        assert!(ctx.errors.is_empty(), "ground types must not diagnose");
    }

    /// `HeapOwned<i32>` — the inner type is not `User`, so the
    /// double-`HeapOwned` collapse must not engage; the wrapper is kept
    /// as-is around the ground type.
    #[test]
    fn test_lower_type_ref_heap_owned_ground_not_collapsed() {
        let mut ctx = LowerCtx::new();
        let got = lower_type_ref(
            &mut ctx,
            &HirTypeRef::HeapOwned(Box::new(HirTypeRef::I32)),
            sp(),
        );
        assert_eq!(got, HirType::HeapOwned(Box::new(HirType::I32)));
    }

    #[test]
    fn test_lower_type_ref_heap_shared_wraps() {
        let mut ctx = LowerCtx::new();
        let got = lower_type_ref(
            &mut ctx,
            &HirTypeRef::HeapShared(Box::new(HirTypeRef::Bool)),
            sp(),
        );
        assert_eq!(got, HirType::HeapShared(Box::new(HirType::Bool)));
    }

    /// `ArenaRef` metadata carries no arena identity (the class body is
    /// synthesised once, shared across every user compilation), so the
    /// lowering always mints `ArenaId::new(0)` — locking that fixed id.
    #[test]
    fn test_lower_type_ref_arena_ref_wraps_with_arena_zero() {
        let mut ctx = LowerCtx::new();
        let got = lower_type_ref(
            &mut ctx,
            &HirTypeRef::ArenaRef(Box::new(HirTypeRef::I32)),
            sp(),
        );
        assert_eq!(
            got,
            HirType::ArenaRef(Box::new(HirType::I32), axle_hir::ArenaId::new(0))
        );
    }

    #[test]
    fn test_lower_type_ref_borrow_wraps() {
        let mut ctx = LowerCtx::new();
        let got = lower_type_ref(
            &mut ctx,
            &HirTypeRef::Borrow(Box::new(HirTypeRef::I64)),
            sp(),
        );
        assert_eq!(got, HirType::Borrow(Box::new(HirType::I64)));
    }

    #[test]
    fn test_lower_type_ref_nullable_wraps() {
        let mut ctx = LowerCtx::new();
        let got = lower_type_ref(
            &mut ctx,
            &HirTypeRef::Nullable(Box::new(HirTypeRef::String)),
            sp(),
        );
        assert_eq!(got, HirType::Nullable(Box::new(HirType::String)));
    }

    #[test]
    fn test_lower_type_ref_array_static_size_becomes_static() {
        let mut ctx = LowerCtx::new();
        let r = HirTypeRef::Array {
            elem: Box::new(HirTypeRef::I32),
            size: Some(4),
        };
        let got = lower_type_ref(&mut ctx, &r, sp());
        assert_eq!(
            got,
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            }
        );
    }

    #[test]
    fn test_lower_type_ref_array_no_size_becomes_dynamic() {
        let mut ctx = LowerCtx::new();
        let r = HirTypeRef::Array {
            elem: Box::new(HirTypeRef::I32),
            size: None,
        };
        let got = lower_type_ref(&mut ctx, &r, sp());
        assert_eq!(
            got,
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            }
        );
    }

    #[test]
    fn test_lower_type_ref_tuple_lowers_each_part() {
        let mut ctx = LowerCtx::new();
        let r = HirTypeRef::Tuple(vec![HirTypeRef::I32, HirTypeRef::Bool]);
        let got = lower_type_ref(&mut ctx, &r, sp());
        assert_eq!(
            got,
            HirType::Tuple(vec![HirType::I32, HirType::Bool].into())
        );
    }

    #[test]
    fn test_lower_type_ref_range_task_future_wrap() {
        let mut ctx = LowerCtx::new();
        assert_eq!(
            lower_type_ref(
                &mut ctx,
                &HirTypeRef::Range(Box::new(HirTypeRef::I64)),
                sp()
            ),
            HirType::Range(Box::new(HirType::I64))
        );
        assert_eq!(
            lower_type_ref(&mut ctx, &HirTypeRef::Task(Box::new(HirTypeRef::I32)), sp()),
            HirType::Task(Box::new(HirType::I32))
        );
        assert_eq!(
            lower_type_ref(
                &mut ctx,
                &HirTypeRef::Future(Box::new(HirTypeRef::I32)),
                sp()
            ),
            HirType::Future(Box::new(HirType::I32))
        );
    }

    #[test]
    fn test_lower_type_ref_ptr_opaque_and_typed() {
        let mut ctx = LowerCtx::new();
        assert_eq!(
            lower_type_ref(&mut ctx, &HirTypeRef::Ptr(None), sp()),
            HirType::Ptr(None)
        );
        assert_eq!(
            lower_type_ref(
                &mut ctx,
                &HirTypeRef::Ptr(Some(Box::new(HirTypeRef::I8))),
                sp()
            ),
            HirType::Ptr(Some(Box::new(HirType::I8)))
        );
    }

    #[test]
    fn test_lower_type_ref_type_param_keeps_index() {
        let mut ctx = LowerCtx::new();
        assert_eq!(
            lower_type_ref(&mut ctx, &HirTypeRef::TypeParam(2), sp()),
            HirType::TypeParam(2)
        );
    }

    /// A `Function` reference lowers every param plus the return type,
    /// preserving the async/variadic flags — the shape a comparator /
    /// callback parameter needs to survive the metadata round-trip.
    #[test]
    fn test_lower_type_ref_function_maps_params_return_and_flags() {
        let mut ctx = LowerCtx::new();
        let r = HirTypeRef::Function {
            params: vec![HirTypeRef::I32, HirTypeRef::I32],
            return_type: Box::new(HirTypeRef::Bool),
            is_async: true,
            is_variadic: false,
        };
        let got = lower_type_ref(&mut ctx, &r, sp());
        let HirType::Function(sig) = got else {
            panic!("expected HirType::Function, got {got:?}");
        };
        assert_eq!(sig.params, vec![HirType::I32, HirType::I32]);
        assert_eq!(*sig.return_type, HirType::Bool);
        assert!(sig.is_async);
        assert!(!sig.is_variadic);
    }

    /// A `User(name)` reference that resolves to no class / trait / enum
    /// in the (empty, for this test) stdlib metadata degrades to
    /// `HirType::Error` and pushes `stdlib_metadata_unknown_type` — the
    /// error path that keeps a stale `stdlib_meta.bin` from silently
    /// reaching codegen as a bad type.
    #[test]
    fn test_lower_type_ref_unknown_user_type_errors_to_error() {
        let mut ctx = LowerCtx::new();
        let got = lower_type_ref(&mut ctx, &HirTypeRef::User("NoSuchClass".into()), sp());
        assert_eq!(got, HirType::Error);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "an unresolvable metadata User(..) must diagnose, got {:#?}",
            ctx.errors
        );
    }

    /// An empty `throws` list resolves to an empty type list with no
    /// diagnostic — the common case for the vast majority of native
    /// stdlib functions.
    #[test]
    fn test_resolve_throws_names_empty_list_is_empty() {
        let mut ctx = LowerCtx::new();
        let got = resolve_throws_names(&mut ctx, &[], sp());
        assert!(got.is_empty());
        assert!(ctx.errors.is_empty());
    }

    /// A `throws` entry naming a class absent from stdlib metadata
    /// degrades to `HirType::Error` and diagnoses — mirrors the `User`
    /// branch of `lower_type_ref` for the throws-specific resolver.
    #[test]
    fn test_resolve_throws_names_unknown_class_errors_to_error() {
        let mut ctx = LowerCtx::new();
        let got = resolve_throws_names(&mut ctx, &["NoSuchException".to_string()], sp());
        assert_eq!(got, vec![HirType::Error]);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "an unresolvable throws entry must diagnose, got {:#?}",
            ctx.errors
        );
    }

    /// A module-qualified `throws` entry (`"std/lang::IOException"`) uses
    /// only the trailing `::`-segment to resolve — still unresolvable in
    /// empty test metadata, but the SHORT name must be what is looked up
    /// (not the fully-qualified string), otherwise every qualified throws
    /// entry would always miss even against real metadata.
    #[test]
    fn test_resolve_throws_names_uses_trailing_segment_of_qualified_name() {
        let mut ctx = LowerCtx::new();
        let _ = resolve_throws_names(&mut ctx, &["std/lang::IOException".to_string()], sp());
        let diag = ctx
            .errors
            .iter()
            .find(|e| e.code == ErrorCode::E0001)
            .expect("qualified throws entry must still diagnose against empty metadata");
        assert!(
            diag.message.contains("IOException") && !diag.message.contains("std/lang::"),
            "diagnostic must name the trailing segment only, got {:?}",
            diag.message
        );
    }

    #[test]
    fn test_stdlib_visibility_to_ast_maps_all_three_variants() {
        use axle_hir::stdlib_metadata::Visibility as SV;
        assert_eq!(
            stdlib_visibility_to_ast(SV::Public),
            axle_ast::Visibility::Public
        );
        assert_eq!(
            stdlib_visibility_to_ast(SV::Derived),
            axle_ast::Visibility::Derived
        );
        assert_eq!(
            stdlib_visibility_to_ast(SV::Private),
            axle_ast::Visibility::Private
        );
    }
}
