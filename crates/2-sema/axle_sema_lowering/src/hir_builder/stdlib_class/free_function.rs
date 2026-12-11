//! Synthesise a native HIR function for a stdlib free function
//! imported by name.
//!
//! Unlike class methods, free functions don't take an implicit
//! `self`; the stdlib's `HirFunctionExport.params` is used verbatim
//! as the function's parameter list.

use axle_common::abi::symbol_dispatch;
use axle_common::id_alloc::IdAllocator;
use axle_diagnostics::Span;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_ast::declaration::OwnershipKind;
use axle_hir::program::{HirFunction, HirParameter};
use axle_hir::stmt::HirBlock;
use axle_hir_exports::HirFunctionExport;

use super::type_ref::{lower_type_ref, resolve_throws_names};
use crate::hir_builder::ctx::LowerCtx;

/// Run `f` with `ctx.fn_ctx`'s `next_local_id` / `next_param_id` saved
/// and restored. Used by every stdlib-class / free-function synthesis
/// site so a mid-lowering synthesise call cannot leak its id counters
/// into the active function being lowered.
pub(super) fn with_saved_fn_counters<R>(
    ctx: &mut LowerCtx,
    f: impl FnOnce(&mut LowerCtx) -> R,
) -> R {
    let saved_local = ctx.fn_ctx.next_local_id.high_water();
    let saved_param = ctx.fn_ctx.next_param_id.high_water();
    // Param ids on the synthesised fn restart at 0 — the fn is
    // standalone, not nested inside the caller.
    ctx.fn_ctx.next_param_id = IdAllocator::new(0);
    let out = f(ctx);
    ctx.fn_ctx.next_local_id = IdAllocator::new(saved_local);
    ctx.fn_ctx.next_param_id = IdAllocator::new(saved_param);
    out
}

/// What a synthesised native `HirFunction` is built from.
pub(super) struct NativeFnSpec {
    /// The LLVM symbol the extern declaration carries (`link_name ?? name`).
    pub(super) ffi_symbol: String,
    pub(super) params: Vec<HirParameter>,
    pub(super) return_type: HirType,
    pub(super) throws: Vec<HirType>,
    pub(super) span: Span,
}

/// Build an `extern "C"` (extern-body) `HirFunction` carrying the FFI
/// symbol name. Shared by free-function synthesis (`synthesize`,
/// `synthesize_qualified`) and the synthetic-ctor synthesis in
/// `register.rs` — only the `name`, params, return type and `throws`
/// vary between call sites; every other field has the same default.
pub(super) fn build_native_hir_function(spec: NativeFnSpec) -> HirFunction {
    HirFunction {
        kind: HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: spec.ffi_symbol,
        params: spec.params,
        return_type: spec.return_type,
        body: HirBlock::empty(spec.span),
        throws: spec.throws,
        is_native: true,
        span: spec.span,
        ..Default::default()
    }
}

/// Resolve the LLVM symbol an `HirFunctionExport` lowers to. When
/// the original `extern "C" fn` declaration carried a
/// `@link(symbol = "...")` annotation, the stdlib build skipped its
/// standard `__axle_stdlib_*` mangling (see `rewrite_stdlib_names`
/// in `axle_stdlib/build.rs`) and emitted the user-supplied symbol
/// verbatim — match that here so the user-side extern decl
/// resolves at link time.
fn ffi_symbol_for(module_path: &str, export: &HirFunctionExport) -> String {
    match &export.link_symbol {
        Some(sym) => sym.clone(),
        None => symbol_dispatch::mangle(module_path, &export.name),
    }
}

/// The identity of a stdlib binding: its module and its Axle name, spelled as
/// the owner-module mangling. Not its FFI symbol — `cstr::strlen(string)` and
/// `mem::libc_strlen(ptr)` link one `strlen` through two signatures, and each
/// call must be typed against its own; the one C declaration they share is
/// codegen's (`functions::declare`).
fn binding_key(module_path: &str, export: &HirFunctionExport) -> String {
    symbol_dispatch::mangle(module_path, &export.name)
}

/// Lower an `HirFunctionExport` (signature only, params + return +
/// throws) into a fresh `native HirFunction` and push it onto
/// `ctx.program`. Returns the assigned `FunctionId`. Counter
/// hygiene is delegated to [`with_saved_fn_counters`] so this
/// helper can be invoked mid-lowering of a real user function.
///
/// The caller owns the name-registration policy (bare name,
/// qualified key, ffi-symbol alias, …) — this helper stops at the
/// `push_function` boundary so each synthesis entry point can map
/// the returned id under whichever keys its lookup path consumes.
fn push_native_fn(
    ctx: &mut LowerCtx,
    export: &HirFunctionExport,
    ffi_symbol: String,
    span: Span,
) -> FunctionId {
    with_saved_fn_counters(ctx, |ctx| {
        let mut params = Vec::with_capacity(export.params.len());
        for (i, p_ty) in export.params.iter().enumerate() {
            // Prefer the source parameter name from the metadata so hover
            // shows `sqrt(x: f64)`; `argN` only for pre-`param_names` blobs.
            let name = export
                .param_names
                .get(i)
                .filter(|n| !n.is_empty())
                .cloned()
                .unwrap_or_else(|| naming::synthetic_arg_name(i));
            params.push(HirParameter::new(
                ctx.alloc_param_id(),
                name,
                lower_type_ref(ctx, p_ty, span),
                OwnershipKind::default(),
                span,
            ));
        }
        let return_type = lower_type_ref(ctx, &export.return_type, span);
        // Preserve the declared `throws` contract — see `resolve_throws_names`.
        let throws = resolve_throws_names(ctx, &export.throws, span);
        let mut hf = build_native_hir_function(NativeFnSpec {
            ffi_symbol: ffi_symbol.clone(),
            params,
            return_type,
            throws,
            span,
        });
        // `name` carries the *source* spelling (`println`, `sqrt`) so the
        // LSP and diagnostics render what the user wrote rather than the
        // FFI mangling.
        hf.name = export.name.clone();
        hf.set_wait(export.wait);
        // `ffi_symbol` is already final; pinned so neither codegen nor a
        // consuming stdlib module's `rewrite_stdlib_names` re-mangles it.
        hf.link_symbol = Some(ffi_symbol);
        hf.set_returns_fresh_alloc(export.returns_fresh_alloc_stamp());
        let fid = ctx.program.push_function(hf);
        ctx.program
            .declare_stdlib_result(fid, export.native_result_claims());
        fid
    })
}

/// Try to register a `HirFunction` for a stdlib free function named
/// `name`. Returns `true` if a matching function existed in any
/// stdlib module (already-registered names also count as a hit, so
/// callers can early-exit).
pub(super) fn synthesize(ctx: &mut LowerCtx, name: &str, span: Span) -> bool {
    if ctx.naming.ids.lookup_function(name).is_some() {
        return true;
    }
    // Walk every module looking for a top-level function with this
    // name. Class-method exports are stored as "Class.method" so
    // won't match a bare name — that's what we want.
    let module_and_export = (|| {
        for m in &ctx.stdlib_meta.modules {
            if let Some(f) = m.hir.functions.iter().find(|f| f.name == name) {
                return Some((m.path.clone(), f.clone()));
            }
        }
        None
    })();
    let Some((module_path, export)) = module_and_export else {
        return false;
    };
    // Skip class methods (shape "Class.method") — those are
    // handled by the class-synthesis path.
    if naming::is_qualified_method_key(&export.name) {
        return false;
    }
    let binding = binding_key(&module_path, &export);
    // One binding reached through more than one import name reuses its id.
    if let Some(fid) = ctx.naming.ids.lookup_synth_binding(&binding) {
        ctx.naming.ids.insert_function(name.to_string(), fid);
        return true;
    }
    let fid = push_native_fn(ctx, &export, ffi_symbol_for(&module_path, &export), span);
    ctx.naming.ids.insert_function(name.to_string(), fid);
    ctx.naming.ids.insert_synth_binding(binding, fid);
    true
}

/// Synthesise a stdlib free function under a **qualified** key
/// (e.g. `"math::sqrt"`, `"std::math::sqrt"`) without polluting
/// the bare-name namespace. Used by Rust-style module imports
/// (`use std::math;` then `math::sqrt(...)`).
///
/// `qualified_key` is what callers look up at the call site via
/// the flattened `ScopedPath` chain. The function's `name` is the
/// source spelling (for display) and the stdlib-mangled FFI symbol
/// lives in `link_symbol`, so codegen links against the correct native
/// entry point.
pub(super) fn synthesize_qualified(
    ctx: &mut LowerCtx,
    module_path: &str,
    export: &HirFunctionExport,
    qualified_key: &str,
    span: Span,
) {
    if ctx.naming.ids.lookup_function(qualified_key).is_some() {
        return;
    }
    let binding = binding_key(module_path, export);
    // The same binding synthesised under another key or import name keeps
    // its id.
    if let Some(fid) = ctx.naming.ids.lookup_synth_binding(&binding) {
        ctx.naming
            .ids
            .insert_function(qualified_key.to_string(), fid);
        return;
    }
    let fid = push_native_fn(ctx, export, ffi_symbol_for(module_path, export), span);
    ctx.naming
        .ids
        .insert_function(qualified_key.to_string(), fid);
    ctx.naming.ids.insert_synth_binding(binding, fid);
}
