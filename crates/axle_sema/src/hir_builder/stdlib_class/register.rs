//! Method-table registration helpers — one entry per stdlib class
//! method (`register_methods`) plus a synthetic `new` ctor
//! (`register_synthetic_ctor`). Both pick up a class's FFI symbols
//! from `StdlibMetadata` and wire them into the
//! `naming.sigs.method_tables` lookup codegen consults at every
//! `instance.method(args)` / `new Class(args)` site.

use super::free_function::{build_native_hir_function, with_saved_fn_counters};
use super::native_fn::synthesise_native_fn;
use super::type_ref::lower_type_ref;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{LowerCtx, MethodEntry};
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirClassExport;
use axle_hir::{FunctionId, HirParameter, HirType, MethodId, TypeId};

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

    // Ctor synthesis runs mid-lowering of a real function (`new
    // HashMap()` inside `main`); `with_saved_fn_counters` guards the
    // caller's `next_local_id` / `next_param_id` so the next `let`
    // can't collide on `LocalId(0)` with an earlier local.
    let fid = with_saved_fn_counters(ctx, |ctx| {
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
        let hf =
            build_native_hir_function(ffi_symbol.clone(), params, return_type, Vec::new(), span);
        let fid = ctx.program.push_function(hf);
        ctx.naming.ids.insert_function(ffi_symbol.clone(), fid);
        // Register under the canonical `Class::__ctor` key so
        // `check_ctor_signature` can validate `new Class(args)` arity.
        ctx.naming
            .ids
            .insert_function(axle_hir::naming::ctor_of(class_name), fid);
        fid
    });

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

/// Synthesise a **real** `(message : string)` constructor for an
/// exception class — body `this.message = message`.
///
/// Exception roots are pure data classes, not FFI handles: there is no
/// native `_new` symbol to call, so a native stub (as
/// [`register_synthetic_ctor`] emits) would leave `super(message)` and
/// `new X(msg)` pointing at an undefined symbol at link time. This emits
/// a genuine `HirFunctionKind::Constructor` with a field-store body, so
/// the ctor links and writes the message into the inherited slot.
/// `message` is the only base-exception field — a `code` (or any other
/// channel) is a field the throwing exception declares for itself.
pub(super) fn register_exception_ctor(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    method_idx: u32,
    message_field_index: u32,
    span: Span,
) -> FunctionId {
    use axle_hir::{
        HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue,
        HirStmt, HirStmtKind,
    };
    let fid = with_saved_fn_counters(ctx, |ctx| {
        let self_id = ctx.alloc_param_id();
        let msg_id = ctx.alloc_param_id();
        let self_ty = HirType::HeapOwned(Box::new(HirType::User(class_id)));
        let params = vec![
            HirParameter {
                id: self_id,
                ty: self_ty.clone(),
                ..HirParameter::self_param(class_id, span)
            },
            HirParameter {
                id: msg_id,
                name: "message".to_string(),
                ty: HirType::String,
                ownership: axle_ast::OwnershipKind::default(),
                span,
                noalias: false,
                slot_class: axle_hir::SlotClass::default(),
                abi_attrs: axle_hir::ParamAbiAttrs::default(),
            },
        ];
        // `this.message = message` — receiver is `This` (not the self
        // param) so the ctor-init analysis and codegen field-write path
        // recognise it like any hand-written ctor body.
        let receiver = HirExpr::new(ctx.alloc_hir_node_id(), span, self_ty, HirExprKind::This);
        let target = HirLValue::Field {
            receiver: Box::new(receiver),
            index: message_field_index,
            origin: class_id,
        };
        let value = HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            HirType::String,
            HirExprKind::Param(msg_id),
        );
        let assign = HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            HirType::String,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), span)],
            span,
        );
        let hf = HirFunction {
            id: FunctionId::new(0),
            name: axle_hir::naming::ctor_of(class_name),
            kind: HirFunctionKind::Constructor {
                class: class_id,
                self_param: self_id,
            },
            params,
            return_type: HirType::Unit,
            body,
            span,
            ..Default::default()
        };
        let fid = ctx.program.push_function(hf);
        ctx.naming
            .ids
            .insert_function(axle_hir::naming::ctor_of(class_name), fid);
        fid
    });
    ctx.naming
        .sigs
        .method_tables
        .entry(class_id)
        .or_default()
        .entry(axle_hir::naming::CTOR_NAME.to_string())
        .or_default()
        .push(MethodEntry {
            method: MethodId::new(method_idx),
            function: fid,
        });
    fid
}

/// Synthesise an **external** constructor for a regular (body-bearing)
/// stdlib class — one whose ctor + method bodies are compiled into
/// `stdlib.bc` (not native Rust, not an `i64` handle).
///
/// Unlike [`register_exception_ctor`] (which synthesises a real
/// `this.message = message` body) and [`register_synthetic_ctor`]
/// (which emits the native `_new` handle stub), this ctor has **no
/// Axle-side body**: its `name` is the FFI-mangled `__ctor` symbol —
/// identical to what `rewrite_stdlib_names` (`axle_stdlib/build.rs`)
/// emits for `Class::__ctor` — and `is_native` makes codegen emit an
/// extern decl that links to the compiled body in `stdlib.bc`.
/// `kind = Constructor` so `TypeIndices` registers it as the class
/// ctor and `lower_alloc`'s `invoke_ctor` calls it with the
/// struct-pointer `self` prepended (the standard heap-class path).
pub(super) fn register_external_ctor(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    module_path: &str,
    method_idx: u32,
    ctor_params_meta: &[axle_hir::stdlib_metadata::HirTypeRef],
    span: Span,
) -> FunctionId {
    use axle_hir::{HirBlock, HirFunction, HirFunctionKind};
    let ffi_symbol = axle_common::abi::symbol_dispatch::mangle_method(
        module_path,
        class_name,
        axle_hir::naming::CTOR_NAME,
    );
    let fid = with_saved_fn_counters(ctx, |ctx| {
        let self_id = ctx.alloc_param_id();
        // `HeapOwned(User(_))` self lowers to a struct pointer (the
        // class is not a handle), matching the `self` ABI of the
        // ctor compiled into `stdlib.bc`.
        let self_ty = HirType::HeapOwned(Box::new(HirType::User(class_id)));
        let mut params = vec![HirParameter {
            id: self_id,
            ty: self_ty,
            ..HirParameter::self_param(class_id, span)
        }];
        for (i, p_ty) in ctor_params_meta.iter().enumerate() {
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
        let mut hf = HirFunction {
            id: FunctionId::new(0),
            // Keep the canonical `Class::__ctor` name so
            // `may_throw::compute`'s by-name ctor lookup resolves this
            // ctor and reads its real (empty) `throws` — otherwise every
            // `new C()` caller is conservatively tainted as may-throw.
            name: axle_hir::naming::ctor_of(class_name),
            kind: HirFunctionKind::Constructor {
                class: class_id,
                self_param: self_id,
            },
            params,
            return_type: HirType::Unit,
            body: HirBlock::empty(span),
            is_native: true,
            span,
            ..Default::default()
        };
        // The extern's LLVM symbol is the mangled `__ctor` symbol the
        // ctor body is compiled under in `stdlib.bc` (codegen reads
        // `link_name` before `name` — see `functions::declare`).
        hf.link_name = Some(ffi_symbol.clone());
        let fid = ctx.program.push_function(hf);
        // Register under the canonical `Class::__ctor` key so
        // `check_ctor_signature` validates `new Class(args)` arity.
        ctx.naming
            .ids
            .insert_function(axle_hir::naming::ctor_of(class_name), fid);
        fid
    });
    ctx.naming
        .sigs
        .method_tables
        .entry(class_id)
        .or_default()
        .entry(axle_hir::naming::CTOR_NAME.to_string())
        .or_default()
        .push(MethodEntry {
            method: MethodId::new(method_idx),
            function: fid,
        });
    fid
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
