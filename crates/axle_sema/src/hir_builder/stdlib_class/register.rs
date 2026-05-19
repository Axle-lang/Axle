//! Method-table registration helpers — one entry per stdlib class
//! method (`register_methods`) plus a synthetic `new` ctor
//! (`register_synthetic_ctor`). Both pick up a class's FFI symbols
//! from `StdlibMetadata` and wire them into the
//! `naming.sigs.method_tables` lookup codegen consults at every
//! `instance.method(args)` / `new Class(args)` site.

use super::native_fn::synthesise_native_fn;
use super::type_ref::lower_type_ref;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{LowerCtx, MethodEntry};
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirClassExport;
use axle_hir::{FunctionId, HirBlock, HirFunction, HirParameter, HirType, MethodId, TypeId};

/// Synthesise a constructor for a stdlib handle class that maps
/// directly to `__axle_stdlib_<module>_<Class>_new(args)`.
/// Signature is inferred from the `<lowerFirst(name)>New` factory
/// in the same module when present; zero-arg otherwise.
///
/// Also registers the ctor in `method_tables` under the key
/// `"new"` so codegen's `stdlib_handle_new` can find it via
/// `find_method(class, "new")`.
pub(super) fn register_synthetic_ctor(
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
    // on the class; fall back to the `<lowerFirst(name)>New` factory's
    // signature for stdlib classes that still expose only the factory
    // form in their metadata.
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

pub(super) fn register_methods(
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
