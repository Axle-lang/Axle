//! `AxleType` → `HirType` resolution.
//!
//! Pure structural mapping: every AST type variant becomes its HIR
//! counterpart. A few variants need context-sensitive decisions, hard-coded
//! here:
//!
//! - `AxleType::Pointer(T)` → `HirType::HeapOwned(T)`. The split
//!   between `HeapOwned` / `HeapShared` / `Borrow` is a Pass-6
//!   (memory) decision that the type-level annotation alone can't
//!   give us; until Pass 6 runs, every pointer is treated as owning.
//! - `AxleType::Named { name, .. }` looks up the name in
//!   `ctx.naming.ids.types_by_name` (populated by `build_hir`'s pre-pass).
//!   A miss emits `E0014` (undefined type) and returns `HirType::Error`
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

mod bounded_window;
mod named_refs;
mod names;
mod resolve_ctx;

use bounded_window::settle_bound_constants;
use named_refs::collect_named_refs;
pub(crate) use names::parse_simd_vec_name;
use resolve_ctx::ResolveCtx;
pub(crate) use resolve_ctx::UnknownExceptionPolicy;

use axle_diagnostics::Span;
use axle_hir_core::positions::TypeParamIndex;
use axle_hir_core::ty::HirType;

use axle_ast::types::AxleType;

use super::ctx::LowerCtx;
use crate::SemanticError;

/// Position of `name` in a positional type-parameter list, as a
/// `HirType::TypeParam` carries it. First match wins, so an
/// outer parameter shadows an inner one of the same name. This is the
/// single home of the type-parameter shadowing rule: both the read-only
/// resolver (`ResolveCtx::resolve_named`) and [`LowerCtx::lookup_type_param`]
/// delegate here, so the two lookups cannot drift.
pub(super) fn type_param_index(params: &[String], name: &str) -> Option<TypeParamIndex> {
    params
        .iter()
        .position(|p| p == name)
        .map(TypeParamIndex::at)
}

/// What a written type is the type of, which decides whether `void` may be written.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TypePosition {
    /// Something that holds a value: a parameter, a field, a variable, an element.
    Slot,
    /// What a function hands back, or a type an expression only asks about: `void` says
    /// "nothing".
    Result,
}

/// The type of a parameter, a field or a variable: [`resolve_type`], refusing `void`,
/// which has no value to hold.
pub(crate) fn resolve_slot_type(ctx: &mut LowerCtx, ty: &AxleType, span: Span) -> HirType {
    resolve_in(ctx, ty, TypePosition::Slot, span)
}

/// Resolve an `AxleType` into its `HirType` counterpart.
///
/// The full path: it holds the `&mut LowerCtx` the context-sensitive steps
/// need — lazy stdlib synthesis, generic-class instantiation — and hands the
/// structural walk to [`ResolveCtx`]. [`resolve_type_silent`] is the same
/// resolution with the diagnostics swallowed, for the pre-pass that fills
/// placeholder signatures.
///
/// `span` is used to locate error diagnostics (e.g. `Inferred` leak).
pub(crate) fn resolve_type(ctx: &mut LowerCtx, ty: &AxleType, span: Span) -> HirType {
    resolve_in(ctx, ty, TypePosition::Result, span)
}

fn resolve_in(ctx: &mut LowerCtx, ty: &AxleType, position: TypePosition, span: Span) -> HirType {
    // Lazy stdlib-class synthesis: collect every `Named` reference and
    // synthesise each from stdlib metadata before the read-only resolver runs,
    // so user code can write `throws IOException` / `class MyErr extends
    // Exception` without the `use`. Driven by the metadata, never a hardcoded
    // list; `synthesize` early-returns when the class is already registered.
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
            // Lazy synthesis for a trait-typed annotation (`fn drain(s :
            // InputStream)`), inside the stdlib too so a module can name a
            // sibling's trait; a locally-declared trait is caught by `lookup_type`.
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
    // Type parameters resolve in the structural walk below, threaded
    // `ctx.type_param_scope` (a `Named` matching an in-scope parameter becomes
    // `TypeParam` however it nests). A generic-class instantiation
    // (`Name<args>`) resolves its args and returns the cached instance id.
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
    // A *nested* generic application (`Pair<i64,i64>[]`, `Pair<i64,i64>?`)
    // never reaches the branch above (the root is `Array` / `Nullable`), so
    // materialise each such occurrence first and rewrite it to the instance's
    // name; otherwise the element keeps the template and every field use is a
    // type error rather than a layout.
    let ty = &instantiate_nested_generics(ctx, ty, span);
    let settled = settle_bound_constants(ctx, ty);
    let ty = settled.as_ref();
    // Read before the `&mut ctx.errors` borrow starts, not inside the literal.
    let unknown_exception = ctx.unknown_exception_policy();
    ResolveCtx {
        ids: &ctx.naming.ids,
        sigs: &ctx.naming.sigs,
        errors: &mut ctx.errors,
        unknown_exception,
        type_params: &ctx.type_param_scope,
        span,
    }
    .resolve_in(ty, position)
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
        AxleType::Named { name, generic_args } if !generic_args.is_empty() => {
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
                Some(pretty) => named_instance(ctx, pretty, span),
                None => AxleType::Named {
                    name: name.clone(),
                    generic_args: args,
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

/// The occurrence naming an instance by its pretty name, which the resolver
/// then reads back from the name table.
///
/// A name the table does not hold would surface as the user error "undefined
/// type" on a type the user wrote correctly; it is reported as the internal
/// fault it is and the occurrence becomes `Error`.
fn named_instance(ctx: &mut LowerCtx, pretty: String, span: Span) -> AxleType {
    if ctx.naming.ids.lookup_type(&pretty).is_none() {
        ctx.err(SemanticError::instance_name_not_registered(&pretty, span));
        return AxleType::Error;
    }
    AxleType::Named {
        name: pretty,
        generic_args: Vec::new(),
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
    resolve_silently_in(ctx, ty, TypePosition::Result, span)
}

/// [`resolve_slot_type`], as silent as [`resolve_type_silent`].
pub(crate) fn resolve_slot_type_silent(ctx: &LowerCtx, ty: &AxleType, span: Span) -> HirType {
    resolve_silently_in(ctx, ty, TypePosition::Slot, span)
}

fn resolve_silently_in(
    ctx: &LowerCtx,
    ty: &AxleType,
    position: TypePosition,
    span: Span,
) -> HirType {
    let mut sink: Vec<SemanticError> = Vec::new();
    let settled = settle_bound_constants(ctx, ty);
    let ty = settled.as_ref();
    ResolveCtx {
        ids: &ctx.naming.ids,
        sigs: &ctx.naming.sigs,
        errors: &mut sink,
        unknown_exception: ctx.unknown_exception_policy(),
        type_params: &ctx.type_param_scope,
        span,
    }
    .resolve_in(ty, position)
}

#[cfg(test)]
mod tests;
