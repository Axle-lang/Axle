//! Synthesise HIR declarations for stdlib classes referenced via `use path::Foo;`.
//!
//! User code brings Axle-visible class names into scope from modules the stdlib
//! precompiled into `stdlib.bc`; sema only has the serialised `StdlibMetadata`.
//! This pass re-materialises each referenced class as a `HirTypeDef::Class` so
//! `resolve_type` works against the same tables as user-declared types.
//!
//! A synthesised class lands on one of three circuits, decided per class by
//! [`synthesize`]: a **throwable** (`is_exception`, or a throwable parent)
//! becomes a `HirTypeDef::Exception` with a real `(message)` constructor; a
//! **native handle** (declaring an `extern "C" fn m(self, …)`, the discriminator
//! [`handle_verdict`] states) keeps `i64` registry handles owned by the FFI side
//! and routes `new Foo(args)` to the native `_new` (`heap::stdlib_handle_new`);
//! every other class is a **regular heap class** compiled into `stdlib.bc` and
//! reached through the standard struct-alloc path.
//!
//! Each class gets a fresh [`TypeId`] registered by name, a [`HirFunction`] per
//! method (an `extern "C"` declaration under the mangled FFI symbol, or a carried
//! generic body) registered against `functions_by_name` + the class's
//! `method_tables`, and its constructor shape ([`register`], [`ctor_shape`]); the
//! class is recorded in `stdlib_classes`, `field_layouts`, and — on the handle
//! circuit — `stdlib_handle_classes`.
//!
//! Field and parameter types carried as `HirTypeRef::User(name)` are resolved
//! against `types_by_name`; unresolved references fall back to [`HirType::Error`]
//! so codegen fails loudly rather than silently substituting `Unit`.

mod abstract_instances;
mod body_remap;
mod ctor_shape;
mod definition;
mod free_function;
mod generic_template;
mod handle_verdict;
mod instantiate;
mod native_fn;
mod register;
mod register_dtor;
mod register_methods;
mod synthesize;
mod synthesize_const;
mod synthesize_struct;
mod synthesize_trait;
mod type_ref;

pub(in crate::hir_builder) use free_function::bind_internal;
pub(crate) use instantiate::settle_awaited_elements;
pub use instantiate::TemplateKind;
pub(in crate::hir_builder) use instantiate::{
    contains_type_param,
    instantiated_type_id,
    map_user_ids,
    monomorphise_free_fn_call,
    rebind_kind_class,
    remap_signature_ids,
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
    synthesize_declarers, synthesize_enum, synthesize_trait,
};

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir_core::naming;

use axle_hir_exports::{HirFunctionExport, HirTypeRef};

use super::ctx::LowerCtx;

/// The span of a declaration imported from the compiled stdlib at `site`, the
/// `use` or the call that reached it: a diagnostic still points there, and no
/// reader takes the declaration for one the file wrote.
fn imported_at(site: Span) -> Span {
    Span::inherited_from(site, SyntheticReason::StdlibImport)
}

/// Register a Rust-style module-import namespace (`use std::math;` or `use std;`)
/// and pre-synthesise every stdlib free function in the matching modules under
/// the qualified key `<alias>::[sub::module::]<name>`.
///
/// That key is what `IdTable::functions_by_name` stores: resolution flattens the
/// AST `ScopedPath` chain (`a::b::c::name`) into the same shape and does a single
/// lookup. Class methods are skipped (reachable through `Class.method` mangling),
/// and existing FFI symbols are reused — first synthesis wins, so codegen sees one
/// native declaration per stdlib fn however many qualified keys reach it.
///
/// A pulled-in function stays reachable only if every user-type in its signature
/// is synthesisable: a class, trait **or** enum the stdlib metadata declares,
/// each of which `lower_type_ref` materialises on demand. A signature bottoming
/// out in a name we cannot materialise keeps the function reachable only through
/// an explicit `use std::module::fn;`.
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
            // Reachable through the namespace only if every user-type ref is
            // synthesisable (see the doc above).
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
    use axle_hir_exports::HirTypeRef::*;
    match r {
        User(name) => out.push(name.clone()),
        HeapOwned(inner) | HeapShared(inner) | ArenaRef(inner) | Borrow(inner)
        | Nullable(inner) | Range(inner) | Future(inner) => collect_user_class_refs(inner, out),
        Array { elem, .. } => collect_user_class_refs(elem, out),
        Tuple(parts) => parts.iter().for_each(|p| collect_user_class_refs(p, out)),
        // A callback parameter (`cmp : (T, T) => i32`) or a `ptr<Class>` nests named
        // references `lower_type_ref` later descends into. Missing them here would
        // over-report `all_synthesisable` and let `synthesize_qualified` push a spurious E0001
        // for an unreferenced class; walk them so the gate sees the full class set.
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
        // (no bare `_`) so a new type-bearing `HirTypeRef` variant breaks
        // compilation here instead of silently escaping the class-set scan.
        Ptr(None) | TypeParam(_) | Void | Bool | I8 | I16 | I32 | I64 | U8 | U16 | U32 | U64
        | F32 | F64 | Char | String => {}
    }
}
