//! Synthesise a native HIR function for a stdlib free function
//! imported by name.
//!
//! Unlike class methods, free functions don't take an implicit
//! `self`; the stdlib's `HirFunctionExport.params` is used verbatim
//! as the function's parameter list.

use axle_common::abi::suspend_form::{self, NativeWait, SuspendForm};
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

/// The function a stdlib binding is in this program, pushed on its first import.
///
/// One binding reached through more than one import name keeps one id. A parking
/// native brings its suspend form along, under no name the source can call:
/// whether a task keeps its stack must not depend on what the program imports.
fn bind(
    ctx: &mut LowerCtx,
    module_path: &str,
    export: &HirFunctionExport,
    span: Span,
) -> FunctionId {
    let binding = binding_key(module_path, export);
    if let Some(fid) = ctx.naming.ids.lookup_synth_binding(&binding) {
        return fid;
    }
    let fid = push_native_fn(ctx, export, ffi_symbol_for(module_path, export), span);
    ctx.naming.ids.insert_synth_binding(binding, fid);
    if let Some((twin_module, twin)) = suspend_form_of(ctx, export) {
        bind(ctx, &twin_module, &twin, span);
    }
    fid
}

/// The stdlib-internal function `name`, for a construct that lowers to a call
/// the source cannot write. Its name stays unbound; `None` when no module
/// exports it.
pub(in crate::hir_builder) fn bind_internal(
    ctx: &mut LowerCtx,
    name: &str,
    span: Span,
) -> Option<FunctionId> {
    let (module_path, export) = exported(ctx, name)?;
    Some(bind(ctx, &module_path, &export, span))
}

/// The export of the suspend form of `export`, with its module.
fn suspend_form_of(
    ctx: &LowerCtx,
    export: &HirFunctionExport,
) -> Option<(String, HirFunctionExport)> {
    match suspend_form::native_wait(&export.name)? {
        NativeWait::Form(SuspendForm::AwaitTwin(twin)) => exported(ctx, twin),
        NativeWait::Lacks(_) => None,
    }
}

/// The export every module's surface holds under `name`, with its module.
fn exported(ctx: &LowerCtx, name: &str) -> Option<(String, HirFunctionExport)> {
    ctx.stdlib_meta.modules.iter().find_map(|m| {
        let f = m.hir.functions.iter().find(|f| f.name == name)?;
        Some((m.path.clone(), f.clone()))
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
    let Some((module_path, export)) = exported(ctx, name) else {
        return false;
    };
    // Skip class methods (shape "Class.method") — those are
    // handled by the class-synthesis path.
    if naming::is_qualified_method_key(&export.name) {
        return false;
    }
    let fid = bind(ctx, &module_path, &export, span);
    ctx.naming.ids.insert_function(name.to_string(), fid);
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
    let fid = bind(ctx, module_path, export, span);
    ctx.naming
        .ids
        .insert_function(qualified_key.to_string(), fid);
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::verdict::Wait;

    use axle_hir_exports::{HirModuleExport, HirTypeRef, StdlibMetadata, StdlibModule};

    use super::*;

    const MODULE: &str = "std/probe";
    const TIMER: &str = "__timer";

    /// A context over one module exporting `names`, natives with no parameter.
    fn ctx_exporting(names: &[&str]) -> LowerCtx {
        let functions = names
            .iter()
            .map(|name| HirFunctionExport {
                name: (*name).into(),
                params: vec![],
                param_names: vec![],
                return_type: HirTypeRef::Void,
                throws: vec![],
                is_native: true,
                is_static: false,
                ffi_symbol: None,
                link_symbol: None,
                visibility: Visibility::Public,
                doc: None,
                generic_body: None,
                generic_body_refs: None,
                returns_borrowed_field: false,
                returns_fresh_alloc: false,
                kept_params: Vec::new(),
                param_ownership: Vec::new(),
                wait: Wait::Returns,
                returned_argument: None,
            })
            .collect();
        let mut meta = StdlibMetadata::empty();
        meta.modules.push(StdlibModule {
            path: MODULE.into(),
            hir: HirModuleExport {
                functions,
                ..Default::default()
            },
        });
        LowerCtx::with_stdlib_metadata(meta)
    }

    /// `use std::sys::sleep;` names the pause alone, and a task that sleeps
    /// still needs the timer to wait without a stack.
    #[test]
    fn test_synthesize_parking_native_brings_its_suspend_form_unnamed() {
        let mut ctx = ctx_exporting(&["sleep", TIMER]);
        assert!(synthesize(&mut ctx, "sleep", Span::dummy()));
        assert!(ctx.program.native_named(TIMER).is_some());
        assert!(ctx.naming.ids.lookup_function(TIMER).is_none());
    }

    /// One construct written twice calls one function, and the source still
    /// cannot name it.
    #[test]
    fn test_bind_internal_answers_one_function_and_leaves_its_name_unbound() {
        let mut ctx = ctx_exporting(&[TIMER]);
        let first = bind_internal(&mut ctx, TIMER, Span::dummy());
        assert!(first.is_some());
        assert_eq!(first, bind_internal(&mut ctx, TIMER, Span::dummy()));
        assert!(ctx.naming.ids.lookup_function(TIMER).is_none());
    }

    #[test]
    fn test_bind_internal_of_a_name_no_module_exports_is_none() {
        let mut ctx = ctx_exporting(&["now"]);
        assert_eq!(bind_internal(&mut ctx, TIMER, Span::dummy()), None);
    }

    #[test]
    fn test_synthesize_native_that_returns_brings_nothing_else() {
        let mut ctx = ctx_exporting(&["now", TIMER]);
        assert!(synthesize(&mut ctx, "now", Span::dummy()));
        assert!(ctx.program.native_named(TIMER).is_none());
    }
}
