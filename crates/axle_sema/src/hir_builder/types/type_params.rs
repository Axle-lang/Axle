//! Type-parameter interception during `AxleType` → `HirType` resolution.
//!
//! Rewrites every `Named { name }` whose `name` is an in-scope
//! type-parameter into the `TypeParam` HIR variant, before the read-only
//! resolver runs — so `resolve_type_in` never has to thread the scope.

use super::super::ctx::LowerCtx;
use axle_ast::AxleType;
use axle_hir::HirType;

/// If `ty` references any in-scope type-parameter name, lower directly to
/// the `TypeParam` form. Returns `None` when the AST type contains no
/// scope-matching `Named`, letting the caller fall through to the standard
/// resolver. Walks structurally — pointer, nullable, range, future,
/// async-future, and `Array<T>` wrappers — so `T*`, `T?`, `Task<T>`, `T[]`
/// all surface their `T`.
///
/// **Composites left as leaves** (the standard resolver handles them):
/// `Tuple<..., T>` / `Function<T>` / generic-class `Foo<T>` carry no flat
/// type-param ABI today (use `ArrayList<T>` style instead). `Array<T>` IS
/// walked — heap arrays of a type-param (`T[]` in a generic class field) are
/// load-bearing for the pure-Axle collections (SwissTable HashMap, etc.).
pub(super) fn resolve_with_type_params(ctx: &mut LowerCtx, ty: &AxleType) -> Option<HirType> {
    match ty {
        AxleType::Named {
            name, generic_args, ..
        } if generic_args.is_empty() => ctx.lookup_type_param(name).map(HirType::TypeParam),
        AxleType::Pointer(None) => Some(HirType::Ptr(None)),
        AxleType::Pointer(Some(inner)) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::Ptr(Some(Box::new(i))))
        }
        AxleType::Nullable(inner) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::Nullable(Box::new(i)))
        }
        AxleType::Range(inner) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::Range(Box::new(i)))
        }
        AxleType::Task(inner) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::Task(Box::new(i)))
        }
        AxleType::Future(inner) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::Future(Box::new(i)))
        }
        AxleType::Array { element_type, size } => {
            let elem = resolve_with_type_params(ctx, element_type)?;
            let hir_size = match size {
                Some(n) => axle_hir::ArraySize::Static(*n),
                None => axle_hir::ArraySize::Dynamic,
            };
            Some(HirType::Array {
                elem: Box::new(elem),
                size: hir_size,
            })
        }
        // Leaves for this walker (the standard resolver handles them): a
        // generic-class instantiation `Foo<T>` — the `Named` arm above
        // matched only the bare, no-arg form — plus `Tuple` / `Function`
        // (no flat type-param ABI), `Simd` (lane is always primitive), the
        // AST primitives, and the `Inferred` / `Error` placeholders (no
        // type-param reference). Enumerated (no `_`) so a new `AxleType`
        // variant able to host a type-param breaks the build here instead of
        // silently returning `None`.
        AxleType::Named { .. }
        | AxleType::Tuple(_)
        | AxleType::Function { .. }
        | AxleType::Simd { .. }
        | AxleType::I8
        | AxleType::I16
        | AxleType::I32
        | AxleType::I64
        | AxleType::F32
        | AxleType::F64
        | AxleType::Boolean
        | AxleType::Char
        | AxleType::String
        | AxleType::Void
        | AxleType::Inferred
        | AxleType::Error => None,
    }
}
