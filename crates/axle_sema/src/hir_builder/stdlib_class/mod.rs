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
//! Stdlib classes are **handle-backed**: every instance is an i32
//! registry index owned by the Rust FFI side. No struct is
//! allocated on the Axle side — the `type_mapper`'s
//! `stdlib_handle_classes` check short-circuits `User(id)` lowering
//! to `i32`. `new Foo(args)` routes directly to the native `_new`
//! via `allocation::stdlib_handle_new`.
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
mod native_fn;
mod type_ref;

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

    let (fields, layout) = lower_fields(ctx, &class_export, span);

    let type_id = ctx.program.push_type(HirTypeDef::Class {
        name: class_name.to_string(),
        is_abstract: false,
        base: None,
        interfaces: Vec::new(),
        fields: fields.clone(),
        methods: Vec::new(),
    });
    ctx.naming.ids.insert_type(class_name.to_string(), type_id);
    // Stdlib classes are represented at runtime as i32 handles that
    // the native FFI registry dereferences into real Rust objects.
    // Intentionally **not** added to `class_type_ids` — that would
    // make `resolve_type` wrap the type in `HeapOwned(User(id))`
    // and emit a pointer ABI that collides with the `_new(args) ->
    // i32` / `_method(handle, args)` native surface. The
    // `stdlib_handle_classes` set on `HirProgram` is the LLVM-level
    // marker that drives `hir_codegen::types` to lower `User(id)`
    // as `i32`. Single source of truth.
    ctx.program.add_stdlib_handle_class(type_id);
    ctx.naming.sigs.field_layouts.insert(type_id, layout);

    let mut method_ids =
        register_methods(ctx, type_id, class_name, &module_path, &class_export, span);
    // Also synthesise a `new` ctor — it's not declared as a method
    // in the stdlib `.axle` sources (the `class Foo { ... }` block
    // has only the non-ctor methods), but the native side exposes
    // `__axle_stdlib_<module>_<Class>_new(args)` via `#[axle_native]`.
    // The factory `<lowerFirst(name)>New(args)` carries the signature
    // we need to mirror. `MethodId` for the ctor comes after every
    // regular method so there's no overlap with `method_tables`
    // entries populated by `register_methods` above.
    let ctor_method_idx = method_ids.len() as u32;
    if let Some(ctor_fid) = register_synthetic_ctor(
        ctx,
        type_id,
        class_name,
        &module_path,
        ctor_method_idx,
        span,
    ) {
        method_ids.push(ctor_fid);
    }

    // Back-fill the method list now that every method FunctionId is known.
    // `program.add_type` already consumed the def; rewrite it in place
    // through the V-04 mutator so the invariant guard is preserved.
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
    span: Span,
) -> Option<FunctionId> {
    // Factory naming lives in `axle_common::abi::stdlib_naming` so
    // the contract between `axle_stdlib/build.rs` and this
    // synthesiser can't drift.
    let factory_name = axle_common::abi::stdlib_naming::factory_name_for(class_name);
    let factory = ctx
        .stdlib_meta
        .lookup_function(module_path, &factory_name)
        .cloned();

    let ffi_symbol = axle_common::abi::stdlib_symbol::mangle_method(
        module_path,
        class_name,
        axle_common::abi::stdlib_naming::CTOR_METHOD_KEY,
    );
    // Params: mirror the factory's params (skipping any synthesized
    // self) or default to zero args.
    let mut params = Vec::new();
    if let Some(f) = &factory {
        for (i, p_ty) in f.params.iter().enumerate() {
            params.push(HirParameter {
                id: ctx.alloc_param_id(),
                name: format!("arg{}", i),
                ty: lower_type_ref(ctx, p_ty, span),
                ownership: axle_ast::OwnershipKind::default(),
                span,
                noalias: false,
                slot_class: axle_hir::SlotClass::default(),
            });
        }
    }
    // Return type: the class handle itself, i.e. `User(class_id)`,
    // which lowers to i32 in codegen's type_mapper.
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
    };
    let fid = ctx.program.push_function(hf);
    ctx.naming.ids.insert_function(ffi_symbol, fid);
    ctx.reset_function_ids();

    // Wire into the class's method table under the "new" key.
    // `method_idx` places the ctor after every regular method so it
    // has a distinct `MethodId` if any codepath dispatches via
    // `HirCallTarget::Method { method, .. }` rather than the usual
    // `stdlib_handle_new` shortcut.
    let entry = MethodEntry {
        method: MethodId::new(method_idx),
        function: fid,
    };
    ctx.naming
        .sigs
        .method_tables
        .entry(class_id)
        .or_default()
        .insert(
            axle_common::abi::stdlib_naming::CTOR_METHOD_KEY.to_string(),
            entry,
        );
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
    let mut table: std::collections::HashMap<String, MethodEntry> =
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
        table.insert(
            method_name.clone(),
            MethodEntry {
                method: MethodId::new(method_idx as u32),
                function: fn_id,
            },
        );
    }
    ctx.naming.sigs.method_tables.insert(class_id, table);
    method_ids
}
