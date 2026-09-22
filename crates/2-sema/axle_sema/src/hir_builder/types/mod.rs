//! `AxleType` → `HirType` resolution.
//!
//! Pure structural mapping: every AST type variant becomes its HIR
//! counterpart. A few variants need context-sensitive decisions
//! that the MVP hard-codes and will revisit later:
//!
//! - `AxleType::Pointer(T)` → `HirType::HeapOwned(T)`. The split
//!   between `HeapOwned` / `HeapShared` / `Borrow` is a Pass-6
//!   (memory) decision that the type-level annotation alone can't
//!   give us; until Pass 6 runs, every pointer is treated as owning.
//! - `AxleType::Named { name, .. }` looks up the name in
//!   `ctx.naming.ids.types_by_name` (populated by `build_hir`'s pre-pass).
//!   A miss emits `E0014` (undefined type) and returns `HirType::Unit`
//!   so the tree stays walkable without a silent sentinel.
//! - `AxleType::Inferred` is a hard error — it must not reach HIR
//!   construction.
//! - `AxleType::Error` silently becomes `HirType::Unit`: the parser
//!   has already reported its syntactic issue.
//!
//! ## Two `AxleType` walkers
//!
//! Two manual descents over the `AxleType` tree coexist — both exhaustive,
//! so adding a wrapper variant breaks the build on each:
//!
//! 1. `named_refs::collect_named_refs` — gathers every referenced type name
//!    (drives lazy stdlib synthesis).
//! 2. `ResolveCtx::resolve` — the final `AxleType → HirType` resolution. It is
//!    threaded the in-scope generic-parameter names (`type_params`) and
//!    rewrites a matching `Named` to `TypeParam` wherever it nests, so there
//!    is a single type-parameter resolver.

use super::{stdlib_class, tables};

mod named_refs;
mod names;
mod resolve_ctx;

use named_refs::collect_named_refs;
pub(crate) use names::parse_simd_vec_name;
use resolve_ctx::ResolveCtx;
pub(crate) use resolve_ctx::UnknownExceptionPolicy;

use axle_ast::AxleType;
use axle_diagnostics::Span;
use axle_hir::HirType;
#[cfg(test)]
use axle_hir::TypeId;

use super::ctx::{IdTable, LowerCtx, SignatureTable};
use crate::SemanticError;

/// Position of `name` in a positional type-parameter list, as the
/// `u32` index a `HirType::TypeParam` carries. First match wins, so an
/// outer parameter shadows an inner one of the same name. This is the
/// single home of the type-parameter shadowing rule: both the read-only
/// resolver (`ResolveCtx::resolve_named`) and [`LowerCtx::lookup_type_param`]
/// delegate here, so the two lookups cannot drift.
pub(super) fn type_param_index(params: &[String], name: &str) -> Option<u32> {
    params.iter().position(|p| p == name).map(|i| i as u32)
}

/// Resolve an `AxleType` into its `HirType` counterpart.
///
/// Façade over [`resolve_type_in`] that takes a `&mut LowerCtx` —
/// most of the AST→HIR walk holds the full context anyway. Phases
/// that only need `&IdTable` + `&SignatureTable` (e.g. signature
/// pre-pass) should call [`resolve_type_in`] directly to avoid the
/// detour through `LowerCtx`.
///
/// `span` is used to locate error diagnostics (e.g. `Inferred` leak).
pub(crate) fn resolve_type(ctx: &mut LowerCtx, ty: &AxleType, span: Span) -> HirType {
    // Lazy stdlib-class synthesis: walk the `AxleType` tree
    // collecting every `Named { name }` reference and synthesise
    // each from stdlib metadata before the read-only resolver
    // runs. Lets user code write `throws IOException` /
    // `catch e : ParseException` / `class MyErr extends Exception`
    // without an explicit `use std::lang::Exception;` —
    // resolution stays driven by the metadata rather than a
    // hardcoded list. Cheap: `synthesize` early-returns when the
    // class is already registered, and the visitor never touches
    // primitives.
    let mut pending: Vec<String> = Vec::new();
    collect_named_refs(ty, &mut pending);
    for name in pending {
        // Type-param names shadow user/stdlib types. Skip
        // synthesis: `T` in `class Box<T>` must not trigger a
        // stdlib lookup that might match a coincident class name.
        if ctx.lookup_type_param(&name).is_some() {
            continue;
        }
        if ctx.naming.ids.lookup_type(&name).is_some() {
            continue;
        }
        if let Some((module_path, _)) = ctx.stdlib_meta.find_class_any_module(&name) {
            if !ctx.stdlib_meta.is_prelude_auto_visible(&name) && !ctx.opts.is_stdlib_module {
                // Non-prelude library type — require explicit `use`.
                // Synthesise anyway to suppress cascading diagnostics.
                let module_path = module_path.to_owned();
                ctx.err(SemanticError::stdlib_type_needs_use(
                    &name,
                    &module_path,
                    span,
                ));
            }
            let _ = stdlib_class::synthesize(ctx, &name, span);
        } else if let Some((module_path, _)) = ctx.stdlib_meta.find_trait_any_module(&name) {
            // Lazy synthesis for a trait-typed annotation
            // (`fn drain(s : InputStream)`), inside the stdlib too so a
            // module can name a sibling module's trait as a field /
            // param type. A locally-declared trait is already
            // registered by `preregister_ids`, so the `lookup_type` guard
            // above short-circuits it here — no second copy shadows it.
            if !ctx.stdlib_meta.is_prelude_auto_visible(&name) && !ctx.opts.is_stdlib_module {
                // Non-prelude library type — require explicit `use`.
                let module_path = module_path.to_owned();
                ctx.err(SemanticError::stdlib_type_needs_use(
                    &name,
                    &module_path,
                    span,
                ));
            }
            let _ = stdlib_class::synthesize_trait(ctx, &name, span);
        } else if ctx.stdlib_meta.declares_value_type(&name) {
            // Lazy synthesis for a value-typed annotation (`sort(dir : Sort)`,
            // `send(opts : RequestOptions)`), resolved silently like a
            // `Enum::Variant` value path so a companion type needs no `use`
            // beyond the class it accompanies.
            let _ = stdlib_class::synthesize_value_type(ctx, &name, span);
        }
    }
    // Type parameters are resolved by the canonical `resolve_type_in` below,
    // which is threaded `ctx.type_param_scope` and rewrites a `Named` matching
    // an in-scope parameter to `TypeParam` wherever it nests (`T`, `T[]`,
    // `(T, T) => i32`).
    // Generic-class instantiation: if the AST type is `Name<args>`
    // where `Name` is a generic class, resolve the args, build
    // (or retrieve cached) the instantiation, and return a
    // `User(instantiation_id)` reference. Falls through to the
    // standard resolver for non-generic uses.
    if let AxleType::Named {
        name, generic_args, ..
    } = ty
    {
        if !generic_args.is_empty() {
            if let Some(instance) = stdlib_class::try_instantiate(ctx, name, generic_args, span) {
                return instance;
            }
        }
    }
    // A generic application that is *nested* rather than the root — `Pair<i64,
    // i64>[]`, `Pair<i64, i64>?` — never reaches the branch above, because the
    // root is an `Array` / `Nullable`. Materialise every such occurrence first
    // and rewrite it to the instance's own name, which the canonical resolver
    // then looks up like any other named type. Without this the element keeps
    // the *template*, so its fields stay `TypeParam` and every use of them is a
    // type error rather than a layout.
    let ty = &instantiate_nested_generics(ctx, ty, span);
    // Read before the `&mut ctx.errors` borrow starts, not inside the call.
    let unknown_exception = ctx.unknown_exception_policy();
    resolve_type_in(
        &ctx.naming.ids,
        &ctx.naming.sigs,
        &mut ctx.errors,
        unknown_exception,
        &ctx.type_param_scope,
        ty,
        span,
    )
}

/// Rewrite `ty` so every **nested** generic application is materialised and
/// replaced by its instantiation's name.
///
/// Bottom-up: an inner application is instantiated before the one that contains
/// it, so `Outer<Inner<i64>>` sees a concrete `Inner<i64>` when `Outer` is built.
/// An application whose arguments still mention a type parameter is left alone —
/// `try_instantiate` deliberately does not materialise those (the real
/// instantiation happens at the use site with concrete arguments), and rewriting
/// it to a template name would erase the arguments.
fn instantiate_nested_generics(ctx: &mut LowerCtx, ty: &AxleType, span: Span) -> AxleType {
    match ty {
        AxleType::Named {
            name,
            generic_args,
            is_dyn,
        } if !generic_args.is_empty() => {
            let args: Vec<AxleType> = generic_args
                .iter()
                .map(|a| instantiate_nested_generics(ctx, a, span))
                .collect();
            let instance = stdlib_class::try_instantiate(ctx, name, &args, span);
            let renamed = instance
                .as_ref()
                .and_then(stdlib_class::instantiated_type_id)
                .and_then(|id| stdlib_class::instance_type_name(ctx, id));
            match renamed {
                Some(pretty) => AxleType::Named {
                    name: pretty,
                    generic_args: Vec::new(),
                    is_dyn: *is_dyn,
                },
                None => AxleType::Named {
                    name: name.clone(),
                    generic_args: args,
                    is_dyn: *is_dyn,
                },
            }
        }
        AxleType::Array { element_type, size } => AxleType::Array {
            element_type: Box::new(instantiate_nested_generics(ctx, element_type, span)),
            size: *size,
        },
        AxleType::Nullable(inner) => {
            AxleType::Nullable(Box::new(instantiate_nested_generics(ctx, inner, span)))
        }
        other => other.clone(),
    }
}

/// Resolve like [`resolve_type`], but **swallow** any diagnostic
/// produced (`E0014` undefined type, `Inferred` leak, …).
///
/// Used by pass 2 (`preregister_signatures`) so that an unknown
/// type in a signature surfaces exactly **once** — when pass 3
/// (`lower_declarations`) re-resolves the same `AxleType` through
/// `resolve_type` and pushes the canonical diagnostic. Without
/// this split, both passes pushed the same `E0014` for the same
/// span, doubling user-facing diagnostics on `fn f(x: Inconnu) :
/// Inconnu { ... }`.
///
/// Pass 2 is purely informational (it fills placeholder
/// signatures so recursive calls see the right arity); the canonical
/// source of type-resolution diagnostics is pass 3.
pub(crate) fn resolve_type_silent(ctx: &LowerCtx, ty: &AxleType, span: Span) -> HirType {
    let mut sink: Vec<SemanticError> = Vec::new();
    resolve_type_in(
        &ctx.naming.ids,
        &ctx.naming.sigs,
        &mut sink,
        ctx.unknown_exception_policy(),
        &ctx.type_param_scope,
        ty,
        span,
    )
}

/// Resolve an `AxleType` into its `HirType` counterpart with explicit
/// table references — the canonical implementation.
///
/// Phases that only need name + class tables (e.g. signature
/// collection) can resolve types without holding the whole context.
///
/// * `ids` — the program-wide `IdTable` (read-only).
/// * `sigs` — the program-wide `SignatureTable` (read-only — only
///   `class_type_ids` is consulted to decide HeapOwned-wrap).
/// * `errors` — append-only diagnostic sink.
/// * `unknown_exception` — what an unresolved throwable name costs; see
///   [`UnknownExceptionPolicy`].
pub(crate) fn resolve_type_in(
    ids: &IdTable,
    sigs: &SignatureTable,
    errors: &mut Vec<SemanticError>,
    unknown_exception: UnknownExceptionPolicy,
    type_params: &[String],
    ty: &AxleType,
    span: Span,
) -> HirType {
    let mut ctx = ResolveCtx {
        ids,
        sigs,
        errors,
        unknown_exception,
        type_params,
        span,
    };
    ctx.resolve(ty)
}

#[cfg(test)]
mod tests;
