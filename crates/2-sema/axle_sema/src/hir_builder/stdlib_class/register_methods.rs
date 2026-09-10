//! Per-method registration for a synthesised stdlib class — one
//! `extern "C"` [`axle_hir::HirFunction`] per declared method, wired into
//! the class's `naming.sigs.method_tables` so codegen resolves every
//! `instance.method(args)` call. Constructor synthesis lives in the
//! sibling [`super::register`].

use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirClassExport;
use axle_hir::{FunctionId, MethodId, TypeId};

use super::generic_template::synthesise_generic_template_fn;
use super::native_fn::synthesise_native_fn;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{LowerCtx, MethodEntry};
use crate::hir_builder::visibility::from_export;

/// Synthesise and register one native `HirFunction` per method the
/// class export declares. Returns the per-method `FunctionId`s in
/// declaration order (the index a `MethodId` keys into the class's
/// `method_tables`), or `None` when a method could not be registered.
///
/// A method that cannot be registered — a body absent from the metadata,
/// a carried template body whose ids do not remap — is a
/// `stdlib_meta.bin`-vs-compiler drift, and it is reported at the site
/// that found it. It is never skipped: the returned list is the class's
/// method table, and `remap_template_method_slots` matches a carried
/// body's `self.m(…)` slots to it by (short name, k-th occurrence), so a
/// list missing one overload shifts every later slot of that name onto
/// the wrong method. The whole class gives up its table instead, the way
/// `instantiate` abandons an instance whose method clone fails: a class
/// with no method table dispatches nothing, a class with a compacted one
/// dispatches the wrong thing.
pub(super) fn register_methods(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    module_path: &str,
    export: &HirClassExport,
    span: Span,
) -> Option<Vec<FunctionId>> {
    let mut method_ids: Vec<FunctionId> = Vec::with_capacity(export.methods.len());
    let mut table: std::collections::HashMap<String, Vec<MethodEntry>> =
        std::collections::HashMap::new();
    // Per-qualified-name occurrence counter. A generic class may export
    // several overloads under one `Class.method` key (`ArrayList.sort` /
    // `sort(dir)` / …); the metadata carries one body per overload in the
    // same declaration order we iterate `export.methods` here. Matching the
    // k-th occurrence of the name to the k-th metadata body gives each
    // overload its own signature/body — a unique name resolves at k == 0.
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

    for method_name in &export.methods {
        // Stdlib functions export their class methods as
        // `"ClassName.methodName"` — see `axle_stdlib/build.rs`.
        let qualified = axle_hir::naming::qualified_method_key(class_name, method_name);
        let occ = {
            let c = seen.entry(qualified.clone()).or_insert(0);
            let v = *c;
            *c += 1;
            v
        };
        let Some(export_fn) = ctx
            .stdlib_meta
            .lookup_function_nth(module_path, &qualified, occ)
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
            return None;
        };

        // A generic stdlib class (`HashMap` / `ArrayList` / …) carries its
        // pure-Axle method body in the metadata: reconstruct the real
        // (non-native) template method so user compilation monomorphises
        // it locally. Native-FFI methods keep the empty extern stub.
        // The template synthesiser has already reported the drift that
        // made it return `None`.
        let fn_id = if export_fn.generic_body.is_some() {
            synthesise_generic_template_fn(ctx, class_id, class_name, &export_fn, span)?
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
                visibility: from_export(export_fn.visibility),
                declared_in: ctx.current_module,
            });
    }
    ctx.naming.sigs.method_tables.insert(class_id, table);
    Some(method_ids)
}
