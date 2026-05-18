//! Synthesise HIR declarations for stdlib classes referenced via
//! `use path::Foo;`.
//!
//! User code brings Axle-visible class names into scope from
//! modules the stdlib has precompiled into `stdlib.bc`. The
//! stdlib's own `.axle` sources define those classes but user
//! compilation units never see them — sema only has the serialised
//! `StdlibMetadata`. This pass re-materialises each referenced
//! class as a `HirTypeDef::Class` so `resolve_type` and friends
//! work against the same tables as user-declared types.
//!
//! Stdlib classes are **handle-backed**: every instance is an `i64`
//! raw pointer to a heap-`Box`ed Rust value owned by the FFI side
//! (see `axle_stdlib/native/handles.rs`). No struct is allocated on
//! the Axle side — the `type_mapper`'s `stdlib_handle_classes` check
//! short-circuits `User(id)` lowering to `i64`. `new Foo(args)`
//! routes directly to the native `_new` via
//! `allocation::stdlib_handle_new`.
//!
//! For every referenced class this module:
//!
//! 1. Allocates a fresh [`TypeId`] and pushes a
//!    [`HirTypeDef::Class`] onto `program.types` with the field
//!    layout from [`HirClassExport`].
//! 2. Looks up each method name in the module's `functions` list,
//!    synthesises a `native` [`HirFunction`] with the mangled FFI
//!    symbol as its `name`, and registers it against
//!    `functions_by_name` + the class's `method_tables`. Also
//!    synthesises a `_new` ctor routed to
//!    `__axle_stdlib_<module>_<Class>_new`.
//! 3. Records the class in `types_by_name`,
//!    `stdlib_handle_classes`, and `field_layouts`.
//!
//! Field and parameter types carried as `HirTypeRef::User(name)`
//! are resolved against `types_by_name`; unresolved references
//! fall back to [`HirType::Error`] so codegen fails loudly rather
//! than silently substituting `Unit`.

mod free_function;
mod instantiate;
mod native_fn;
mod register;
mod synthesize;
mod type_ref;

pub(super) use instantiate::{method_substitution, substitute, try_instantiate};
pub(super) use synthesize::synthesize;

use super::ctx::LowerCtx;
use axle_diagnostics::Span;

/// Register a Rust-style module-import namespace (`use std::math;`
/// or `use std;`) and pre-synthesise every stdlib free function
/// in the matching modules under a qualified key derived from the
/// alias path. Callers reach a function via
/// `<alias>::[sub::module::]<name>(args)`.
///
/// The qualified key is what `IdTable::functions_by_name` stores —
/// resolution at the call site flattens the AST `ScopedPath` chain
/// (`a::b::c::name`) into the same `"a::b::c::name"` shape and
/// performs a single lookup. Class methods are skipped here; they
/// remain reachable through the existing `Class.method` mangling
/// path. Existing FFI symbols are reused (the first synthesis
/// wins) so codegen sees one native declaration per stdlib fn no
/// matter how many qualified keys reference it.
pub(super) fn synthesize_module_namespace(
    ctx: &mut LowerCtx,
    alias: &str,
    prefix: &str,
    span: Span,
) {
    // Register the alias up-front so resolution at the call site
    // can detect that this namespace exists even when the module
    // has zero exported functions.
    ctx.naming
        .ids
        .insert_module_alias(alias.to_string(), prefix.to_string());
    // Snapshot the matching modules — we hold a `&mut LowerCtx`
    // through `synthesize_qualified`, so the metadata can't stay
    // borrowed.
    let modules: Vec<(String, Vec<axle_hir::stdlib_metadata::HirFunctionExport>)> = ctx
        .stdlib_meta
        .modules
        .iter()
        .filter(|m| m.path == prefix || m.path.starts_with(&format!("{}/", prefix)))
        .map(|m| (m.path.clone(), m.hir.functions.clone()))
        .collect();
    for (module_path, functions) in modules {
        let suffix = if module_path == prefix {
            String::new()
        } else {
            module_path[prefix.len() + 1..].replace('/', "::")
        };
        for export in functions {
            // Class methods are exported as `"Class.method"` — skip
            // them; they're reachable through `Class.method` /
            // `instance.method` paths.
            if export.name.contains('.') {
                continue;
            }
            let qualified = if suffix.is_empty() {
                format!("{}::{}", alias, export.name)
            } else {
                format!("{}::{}::{}", alias, suffix, export.name)
            };
            // Walk the function's signature for any `User(name)`
            // references. `use std;` / `use std::concurrent;` pulls
            // in every function the namespace covers, and many
            // touch handle classes (`File`, `Socket`, …) or
            // interfaces (`Runnable`) the user never explicitly
            // imported. Only functions whose every user-type
            // reference is a synthesisable class are pulled in —
            // anything depending on an interface / enum / type
            // alias stays unreachable through the namespace until
            // the user adds an explicit `use std::module::fn;`.
            let mut referenced_classes: Vec<String> = Vec::new();
            for p in &export.params {
                collect_user_class_refs(p, &mut referenced_classes);
            }
            collect_user_class_refs(&export.return_type, &mut referenced_classes);
            // Conservative for now: only pull in functions whose
            // signature is entirely primitives / strings / arrays of
            // primitives. Stdlib functions taking a `Runnable`,
            // `File`, etc. transitively require class synthesis
            // that can cascade into unresolved interface refs (see
            // `std/concurrent::ThreadPoolExecutor.execute(Runnable)`);
            // until class-synth handles non-class type refs
            // gracefully, those functions stay reachable only
            // through an explicit `use std::module::fn;`.
            if !referenced_classes.is_empty() {
                continue;
            }
            free_function::synthesize_qualified(ctx, &module_path, &export, &qualified, span);
        }
    }
}

/// Walk an `HirTypeRef` and append every `User(name)` it carries
/// to `out`. Used by `synthesize_module_namespace` to autocomplete
/// the class set referenced by an import-pulled function.
fn collect_user_class_refs(r: &axle_hir::stdlib_metadata::HirTypeRef, out: &mut Vec<String>) {
    use axle_hir::stdlib_metadata::HirTypeRef::*;
    match r {
        User(name) => out.push(name.clone()),
        HeapOwned(inner) | HeapShared(inner) | ArenaRef(inner) | Borrow(inner)
        | Nullable(inner) | Range(inner) | Future(inner) | AsyncFuture(inner) => {
            collect_user_class_refs(inner, out)
        }
        Array { elem, .. } => collect_user_class_refs(elem, out),
        Tuple(parts) => parts.iter().for_each(|p| collect_user_class_refs(p, out)),
        _ => {}
    }
}
