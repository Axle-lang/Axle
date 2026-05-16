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
mod type_ref;

pub(super) use instantiate::{method_substitution, substitute, try_instantiate};

use super::ctx::{FieldLayoutEntry, LowerCtx, MethodEntry};
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirClassExport;
use axle_hir::{
    FunctionId, HirBlock, HirField, HirFunction, HirParameter, HirType, HirTypeDef, MethodId,
    TypeId,
};
use native_fn::synthesise_native_fn;
use type_ref::{lower_type_ref, stdlib_visibility_to_ast};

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

/// Synthesise the class named `class_name` if the stdlib metadata
/// knows about it. Returns the newly-allocated [`TypeId`] on hit
/// and `None` if no matching class exists.
///
/// Safe to call redundantly — if `types_by_name` already has the
/// name, the existing id is returned.
pub(super) fn synthesize(ctx: &mut LowerCtx, class_name: &str, span: Span) -> Option<TypeId> {
    if let Some(id) = ctx.naming.ids.lookup_type(class_name) {
        return Some(id);
    }
    // Free-function imports (factories like `atomicIntegerNew`,
    // top-level helpers like `println`) are handled separately —
    // register a native HirFunction so `functions_by_name` can
    // resolve calls to them. Returns `None` for classes so the
    // caller can still try the class path.
    if free_function::synthesize(ctx, class_name, span) {
        return None;
    }
    let (module_path, class_export) = ctx
        .stdlib_meta
        .find_class_any_module(class_name)
        .map(|(m, c)| (m.to_string(), c.clone()))?;

    let (own_fields, own_layout) = lower_fields(ctx, &class_export, span);

    // Inherit the immediate base class's field layout when the current class
    // declares no fields of its own — e.g. `class IOException extends Exception { }`.
    // We synthesise the parent first (idempotent), then prepend its fields.
    let (fields, layout) = if own_fields.is_empty() {
        if let Some(parent_name) = class_export.extends.first() {
            if let Some(parent_id) = synthesize(ctx, parent_name, span) {
                let parent_layout = ctx
                    .naming
                    .sigs
                    .field_layouts
                    .get(&parent_id)
                    .cloned()
                    .unwrap_or_default();
                if !parent_layout.is_empty() {
                    let dummy_span = Span::new(0, 0);
                    let mut inh_fields = Vec::with_capacity(parent_layout.len());
                    let mut inh_layout = Vec::with_capacity(parent_layout.len());
                    for entry in parent_layout {
                        inh_fields.push(HirField {
                            name: entry.name.clone(),
                            ty: entry.ty.clone(),
                            span: dummy_span,
                        });
                        inh_layout.push(entry);
                    }
                    (inh_fields, inh_layout)
                } else {
                    (own_fields, own_layout)
                }
            } else {
                (own_fields, own_layout)
            }
        } else {
            (own_fields, own_layout)
        }
    } else {
        (own_fields, own_layout)
    };

    let type_id = ctx.program.push_type(HirTypeDef::Class {
        name: class_name.to_string(),
        is_abstract: false,
        base: None,
        interfaces: Vec::new(),
        fields: fields.clone(),
        methods: Vec::new(),
        type_params: class_export.generic_params.clone(),
        // Synthesised stdlib classes are templates — the
        // instantiation pass clones them when a `Foo<i32>` site is
        // resolved.
        type_args: Vec::new(),
        template_id: None,
    });
    ctx.naming.ids.insert_type(class_name.to_string(), type_id);
    // Stdlib classes are `i64` handles (`_new() -> i64`, `_method(handle, …)`
    // — the handle is the boxed value's address) unless they're part
    // of the Throwable hierarchy, which lowers to a heap pointer so
    // catch dispatch can store the exception ref into the
    // catch-variable alloca.
    //
    // Exception membership is detected from the (transitive) `extends`
    // chain in the metadata, not a hardcoded name list: a class is
    // heap-lowered iff it IS a runtime root or extends one. This is
    // correct for any depth (`IOException -> RuntimeException ->
    // Exception`) and for future field-bearing exception subclasses —
    // a hardcoded `["Object","Throwable","Exception","Error"]` list
    // would misclassify those as i32 handles and truncate the catch ref.
    const EXCEPTION_ROOTS: &[&str] = &["Object", "Throwable", "Exception", "Error"];
    let is_exception_heap = EXCEPTION_ROOTS.contains(&class_name)
        || class_export
            .extends
            .iter()
            .any(|e| EXCEPTION_ROOTS.contains(&e.as_str()));
    if !class_export.fields.is_empty() && !is_exception_heap {
        ctx.program.add_stdlib_handle_class(type_id);
    } else {
        ctx.naming.sigs.class_type_ids.insert(type_id);
    }
    ctx.naming.sigs.field_layouts.insert(type_id, layout);

    let mut method_ids =
        register_methods(ctx, type_id, class_name, &module_path, &class_export, span);
    // Synthesise a `new` ctor: the stdlib `.axle` sources only declare
    // non-ctor methods, but the native side exposes
    // `__axle_stdlib_<module>_<Class>_new(args)`. MethodId placed after
    // regular methods so it can't collide with their method_tables entries.
    let ctor_method_idx = method_ids.len() as u32;
    if let Some(ctor_fid) = register_synthetic_ctor(
        ctx,
        type_id,
        class_name,
        &module_path,
        ctor_method_idx,
        &class_export.ctor_params,
        span,
    ) {
        method_ids.push(ctor_fid);
    }

    // Back-fill the method list now that every method FunctionId is known.
    if let Some(HirTypeDef::Class { methods: slot, .. }) = ctx.program.types_def_mut(type_id) {
        *slot = method_ids;
    }

    Some(type_id)
}

fn lower_fields(
    ctx: &mut LowerCtx,
    export: &HirClassExport,
    span: Span,
) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
    let mut fields = Vec::with_capacity(export.fields.len());
    let mut layout = Vec::with_capacity(export.fields.len());
    for f in &export.fields {
        let ty = lower_type_ref(ctx, &f.ty, span);
        fields.push(HirField {
            name: f.name.clone(),
            ty: ty.clone(),
            span,
        });
        layout.push(FieldLayoutEntry {
            name: f.name.clone(),
            ty,
            visibility: stdlib_visibility_to_ast(f.visibility),
        });
    }
    (fields, layout)
}

/// Synthesise a constructor for a stdlib handle class that maps
/// directly to `__axle_stdlib_<module>_<Class>_new(args)`.
/// Signature is inferred from the `<lowerFirst(name)>New` factory
/// in the same module when present; zero-arg otherwise.
///
/// Also registers the ctor in `method_tables` under the key
/// `"new"` so codegen's `stdlib_handle_new` can find it via
/// `find_method(class, "new")`.
fn register_synthetic_ctor(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    module_path: &str,
    method_idx: u32,
    ctor_params_meta: &[axle_hir::stdlib_metadata::HirTypeRef],
    span: Span,
) -> Option<FunctionId> {
    let ffi_symbol = axle_common::abi::symbol_dispatch::mangle_method(
        module_path,
        class_name,
        axle_common::abi::stdlib_naming::CTOR_METHOD_KEY,
    );

    // Save/restore the caller's id counters: ctor synthesis runs
    // mid-lowering of a real function (`new HashMap()` inside
    // `main`), and a bare `reset_function_ids()` at the bottom would
    // zero the caller's `next_local_id` — the next `let` would then
    // collide on `LocalId(0)` with an earlier local.
    let saved_local = ctx.fn_ctx.next_local_id;
    let saved_param = ctx.fn_ctx.next_param_id;
    ctx.fn_ctx.next_param_id = 0;

    // Mirrors the user-defined ctor shape: implicit `self` at index 0
    // (required — `check_ctor_signature` does `params.iter().skip(1)`),
    // then user args. Prefer the explicit `constructor(args)` declared
    // on the class; fall back to the legacy `<lowerFirst(name)>New`
    // factory's signature when the class hasn't migrated yet.
    let mut params = vec![HirParameter {
        id: ctx.alloc_param_id(),
        name: axle_hir::naming::SELF_PARAM_NAME.to_string(),
        ty: HirType::User(class_id),
        ownership: axle_ast::OwnershipKind::default(),
        span,
        noalias: false,
        slot_class: axle_hir::SlotClass::default(),
        abi_attrs: axle_hir::ParamAbiAttrs::default(),
    }];
    let factory_params: Vec<axle_hir::stdlib_metadata::HirTypeRef>;
    let param_tys: &[axle_hir::stdlib_metadata::HirTypeRef] = if !ctor_params_meta.is_empty() {
        ctor_params_meta
    } else {
        let factory_name = axle_common::abi::stdlib_naming::factory_name_for(class_name);
        match ctx.stdlib_meta.lookup_function(module_path, &factory_name) {
            Some(f) => {
                factory_params = f.params.clone();
                &factory_params
            }
            None => &[],
        }
    };
    for (i, p_ty) in param_tys.iter().enumerate() {
        params.push(HirParameter {
            id: ctx.alloc_param_id(),
            name: axle_hir::naming::synthetic_arg_name(i),
            ty: lower_type_ref(ctx, p_ty, span),
            ownership: axle_ast::OwnershipKind::default(),
            span,
            noalias: false,
            slot_class: axle_hir::SlotClass::default(),
            abi_attrs: axle_hir::ParamAbiAttrs::default(),
        });
    }
    let return_type = HirType::User(class_id);

    let hf = HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: ffi_symbol.clone(),
        params,
        return_type: return_type.clone(),
        body: HirBlock::empty(span),
        throws: Vec::new(),
        is_async: false,
        is_native: true,
        locals: Vec::new(),
        span,
        fp_mode: axle_hir::FpMode::default(),
        may_throw: false,
        uses_arena: false,
        ctor_inits_all: false,
        effective_return_type: HirType::Unit,

        inline_hint: axle_hir::InlineHint::default(),
    };
    let fid = ctx.program.push_function(hf);
    ctx.naming.ids.insert_function(ffi_symbol, fid);
    // Register under the canonical `Class::__ctor` key so
    // `check_ctor_signature` can validate `new Class(args)` arity.
    ctx.naming
        .ids
        .insert_function(axle_hir::naming::ctor_of(class_name), fid);
    // Restore the caller's counters — see the save block above.
    ctx.fn_ctx.next_local_id = saved_local;
    ctx.fn_ctx.next_param_id = saved_param;

    let entry = MethodEntry {
        method: MethodId::new(method_idx),
        function: fid,
    };
    ctx.naming
        .sigs
        .method_tables
        .entry(class_id)
        .or_default()
        .entry(axle_common::abi::stdlib_naming::CTOR_METHOD_KEY.to_string())
        .or_default()
        .push(entry);
    Some(fid)
}

fn register_methods(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    module_path: &str,
    export: &HirClassExport,
    span: Span,
) -> Vec<FunctionId> {
    let mut method_ids: Vec<FunctionId> = Vec::with_capacity(export.methods.len());
    let mut table: std::collections::HashMap<String, Vec<MethodEntry>> =
        std::collections::HashMap::new();

    for method_name in &export.methods {
        // Stdlib functions export their class methods as
        // `"ClassName.methodName"` — see `axle_stdlib/build.rs`.
        let qualified = format!("{}.{}", class_name, method_name);
        let Some(export_fn) = ctx
            .stdlib_meta
            .lookup_function(module_path, &qualified)
            .cloned()
        else {
            // Drift between a class's declared methods and the
            // bitcode metadata surfaces through the normal
            // diagnostic channel (user code never hits this path
            // — stdlib-only callers).
            ctx.err(SemanticError::stdlib_method_missing_metadata(
                method_name,
                class_name,
                module_path,
                span,
            ));
            continue;
        };

        let fn_id = synthesise_native_fn(
            ctx,
            class_id,
            module_path,
            class_name,
            method_name,
            &export_fn,
            span,
        );
        let method_idx = method_ids.len();
        method_ids.push(fn_id);
        table
            .entry(method_name.clone())
            .or_default()
            .push(MethodEntry {
                method: MethodId::new(method_idx as u32),
                function: fn_id,
            });
    }
    ctx.naming.sigs.method_tables.insert(class_id, table);
    method_ids
}
