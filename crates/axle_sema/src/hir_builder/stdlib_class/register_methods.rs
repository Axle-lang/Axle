//! Per-method registration for a synthesised stdlib class — one
//! `native` [`axle_hir::HirFunction`] per declared method, wired into
//! the class's `naming.sigs.method_tables` so codegen resolves every
//! `instance.method(args)` call. Constructor synthesis lives in the
//! sibling [`super::register`].

use super::generic_template::synthesise_generic_template_fn;
use super::native_fn::synthesise_native_fn;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{LowerCtx, MethodEntry};
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirClassExport;
use axle_hir::{FunctionId, MethodId, TypeId};

/// Synthesise and register one native `HirFunction` per method the
/// class export declares. Returns the per-method `FunctionId`s in
/// declaration order (the index a `MethodId` keys into the class's
/// `method_tables`); a missing metadata entry is reported as a
/// diagnostic and skipped rather than aborting the whole class.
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
        let qualified = axle_hir::naming::qualified_method_key(class_name, method_name);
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

        // A generic stdlib class (`HashMap` / `ArrayList` / …) carries its
        // pure-Axle method body in the metadata: reconstruct the real
        // (non-native) template method so user compilation monomorphises
        // it locally. Native-FFI methods keep the empty extern stub.
        let fn_id = if export_fn.generic_body.is_some() {
            match synthesise_generic_template_fn(ctx, class_id, class_name, &export_fn, span) {
                Some(fid) => fid,
                None => continue,
            }
        } else {
            synthesise_native_fn(
                ctx,
                class_id,
                module_path,
                class_name,
                method_name,
                &export_fn,
                span,
            )
        };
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
