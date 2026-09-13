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
//! A synthesised class lands on one of three circuits, decided per class
//! by [`synthesize`]:
//!
//! - a **throwable** (`is_exception`, or a throwable parent) becomes a
//!   `HirTypeDef::Exception` with a real `(message)` constructor;
//! - a **native handle** class — one declaring an `extern "C" fn m(self, …)`,
//!   the discriminator [`handle_verdict`] states — keeps its instances as
//!   `i64` registry handles owned by the FFI side, and `new Foo(args)` routes
//!   to the native `_new` (`allocation::stdlib_handle_new`);
//! - every other class is a **regular heap class** whose constructor and
//!   methods are compiled into `stdlib.bc` and reached through the standard
//!   struct-alloc path.
//!
//! For every referenced class this module:
//!
//! 1. Reserves a fresh [`TypeId`], registers the name, then builds the
//!    definition (its parent's layout first, its own fields after) and
//!    replaces the reservation with it.
//! 2. Looks up each method name in the module's `functions` list and
//!    registers a [`HirFunction`] for it — an `extern "C"` declaration under
//!    the mangled FFI symbol, or a carried generic body reconstructed
//!    locally — against `functions_by_name` + the class's `method_tables`,
//!    plus the constructor shape its circuit calls for ([`register`],
//!    [`ctor_shape`]).
//! 3. Records the class in `stdlib_classes`, `field_layouts`, and — on the
//!    handle circuit — `stdlib_handle_classes`.
//!
//! Field and parameter types carried as `HirTypeRef::User(name)`
//! are resolved against `types_by_name`; unresolved references
//! fall back to [`HirType::Error`] so codegen fails loudly rather
//! than silently substituting `Unit`.

mod body_remap;
mod ctor_shape;
mod definition;
mod free_function;
mod generic_template;
mod handle_verdict;
mod instantiate;
mod native_fn;
mod register;
mod register_methods;
mod synthesize;
mod synthesize_const;
mod synthesize_struct;
mod synthesize_trait;
mod type_ref;

pub(in crate::hir_builder) use instantiate::{
    contains_type_param,
    instantiated_type_id,
    monomorphise_free_fn_call,
    try_instantiate,
    // Renamed on export: `instance_type_name` says *whose* name it is at the
    // call site, where a bare `type_name` would read as any type's.
    type_name as instance_type_name,
};
pub(super) use instantiate::{method_substitution, substitute};
pub(in crate::hir_builder) use synthesize::synthesize;
pub(in crate::hir_builder) use synthesize_const::synthesize_const;
pub(in crate::hir_builder) use synthesize_struct::synthesize_value_type;
pub(in crate::hir_builder) use synthesize_trait::{
    synthesize_enum, synthesize_implementors, synthesize_trait,
};

use axle_diagnostics::Span;
use axle_hir::naming;
use axle_hir::stdlib_metadata::{HirFunctionExport, HirTypeRef};

use super::ctx::LowerCtx;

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
    // borrowed. The submodule prefix (`std/math/`) is computed once
    // rather than re-allocated per module inside the filter.
    let sub_prefix = format!("{}/", prefix);
    let modules: Vec<(String, Vec<HirFunctionExport>)> = ctx
        .stdlib_meta
        .modules
        .iter()
        .filter(|m| m.path == prefix || m.path.starts_with(&sub_prefix))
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
            if naming::is_qualified_method_key(&export.name) {
                continue;
            }
            let qualified = if suffix.is_empty() {
                format!("{}::{}", alias, export.name)
            } else {
                format!("{}::{}::{}", alias, suffix, export.name)
            };
            // Walk the function's signature for every `User(name)`
            // reference. `use std;` / `use std::concurrent;` pulls
            // in every function the namespace covers, and many
            // touch handle classes (`File`, `Socket`, …), traits
            // (`Runnable`, `Closeable`) or enums (`LogLevel`,
            // `FileOpenMode`). A function is reachable through the
            // namespace iff every user-type reference resolves to a
            // synthesisable class, trait **or** enum in the stdlib
            // metadata — each one `lower_type_ref` materialises on
            // demand (`synthesize` / `synthesize_trait` /
            // `synthesize_enum`); a name that bottoms out in
            // something we can't materialise keeps the function
            // reachable only through an explicit `use std::module::fn;`.
            let mut referenced_classes: Vec<String> = Vec::new();
            for p in &export.params {
                collect_user_class_refs(p, &mut referenced_classes);
            }
            collect_user_class_refs(&export.return_type, &mut referenced_classes);
            let all_synthesisable = referenced_classes
                .iter()
                .all(|n| ctx.stdlib_meta.declares_type_anywhere(n));
            if !all_synthesisable {
                continue;
            }
            free_function::synthesize_qualified(ctx, &module_path, &export, &qualified, span);
        }
    }
}

/// Walk an `HirTypeRef` and append every `User(name)` it carries
/// to `out`. Used by `synthesize_module_namespace` to autocomplete
/// the class set referenced by an import-pulled function.
fn collect_user_class_refs(r: &HirTypeRef, out: &mut Vec<String>) {
    use axle_hir::stdlib_metadata::HirTypeRef::*;
    match r {
        User(name) => out.push(name.clone()),
        HeapOwned(inner) | HeapShared(inner) | ArenaRef(inner) | Borrow(inner)
        | Nullable(inner) | Range(inner) | Task(inner) | Future(inner) => {
            collect_user_class_refs(inner, out)
        }
        Array { elem, .. } => collect_user_class_refs(elem, out),
        Tuple(parts) => parts.iter().for_each(|p| collect_user_class_refs(p, out)),
        // A callback parameter (`cmp : (T, T) => i32`) or a `ptr<Class>` nests
        // named references that `lower_type_ref` later descends into. Missing
        // them here would over-report `all_synthesisable` and let
        // `synthesize_qualified` push a spurious E0001 for a class the caller
        // never referenced. Walk them so the gate sees the full class set.
        Function {
            params,
            return_type,
            ..
        } => {
            params.iter().for_each(|p| collect_user_class_refs(p, out));
            collect_user_class_refs(return_type, out);
        }
        Ptr(Some(inner)) => collect_user_class_refs(inner, out),
        // Ground / sentinel refs carry no nested named reference. Enumerated
        // (no bare `_`) so a future type-bearing `HirTypeRef` variant breaks
        // compilation here instead of silently escaping the class-set scan.
        Ptr(None) | TypeParam(_) | Void | Bool | I8 | I16 | I32 | I64 | U8 | U16 | U32 | U64
        | F32 | F64 | Char | String => {}
    }
}
