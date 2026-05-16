//! Synthesise a native HIR function for a stdlib free function
//! imported by name.
//!
//! Unlike class methods, free functions don't take an implicit
//! `self`; the stdlib's `HirFunctionExport.params` is used verbatim
//! as the function's parameter list.

use super::super::ctx::LowerCtx;
use super::lower_type_ref;
use super::type_ref::resolve_throws_names;
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirBlock, HirFunction, HirParameter};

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
    if export.name.contains('.') {
        return false;
    }
    // Reconstruct the mangled FFI symbol that the stdlib bitcode
    // carries. See `rewrite_stdlib_names` in `axle_stdlib/build.rs`.
    let ffi_symbol = axle_common::abi::symbol_dispatch::mangle(&module_path, &export.name);

    // Save the caller's next_local_id / next_param_id so the
    // synth's `alloc_param_id` calls below don't leak into the
    // active function's counters. Without this guard, calling
    // `synthesize` mid-lowering (e.g. through the primitive-method
    // dispatch for `"x".repeat(n)`) used to reset the caller's
    // local-id counter to zero, causing every `let` after the
    // chained method call to collide on `LocalId(0)`.
    let saved_local = ctx.fn_ctx.next_local_id;
    let saved_param = ctx.fn_ctx.next_param_id;
    // Param ids on the synthesised fn restart at 0 — the fn is
    // standalone, not nested inside the caller. We restore the
    // caller's counters at the bottom.
    ctx.fn_ctx.next_param_id = 0;
    let mut params = Vec::with_capacity(export.params.len());
    for (i, p_ty) in export.params.iter().enumerate() {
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
    let return_type = lower_type_ref(ctx, &export.return_type, span);
    // Preserve the declared `throws` contract — see `resolve_throws_names`.
    let throws = resolve_throws_names(ctx, &export.throws, span);
    let hf = HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: ffi_symbol.clone(),
        params,
        return_type: return_type.clone(),
        body: HirBlock::empty(span),
        throws,
        is_async: false,
        is_native: true,
        locals: Vec::new(),
        span,
        fp_mode: axle_hir::FpMode::default(),
        may_throw: false,
        uses_arena: false,
        ctor_inits_all: false,
        effective_return_type: axle_hir::HirType::Unit,

        inline_hint: axle_hir::InlineHint::default(),
    };
    let fid = ctx.program.push_function(hf);
    // Register under the unmangled name so `foo(...)` in user code
    // resolves. The `ffi_symbol` is what the LLVM decl carries.
    ctx.naming.ids.insert_function(name.to_string(), fid);
    ctx.naming.ids.insert_function(ffi_symbol, fid);
    // Restore the caller's counters — see the save block above.
    ctx.fn_ctx.next_local_id = saved_local;
    ctx.fn_ctx.next_param_id = saved_param;
    true
}

/// Synthesise a stdlib free function under a **qualified** key
/// (e.g. `"math::sqrt"`, `"std::math::sqrt"`) without polluting
/// the bare-name namespace. Used by Rust-style module imports
/// (`use std::math;` then `math::sqrt(...)`).
///
/// `qualified_key` is what callers look up at the call site via
/// the flattened `ScopedPath` chain. The function still uses the
/// stdlib-mangled FFI symbol as its `HirFunction.name` so codegen
/// links against the correct native entry point.
pub(super) fn synthesize_qualified(
    ctx: &mut LowerCtx,
    module_path: &str,
    export: &axle_hir::stdlib_metadata::HirFunctionExport,
    qualified_key: &str,
    span: Span,
) {
    if ctx.naming.ids.lookup_function(qualified_key).is_some() {
        return;
    }
    let ffi_symbol = axle_common::abi::symbol_dispatch::mangle(module_path, &export.name);
    // If the same FFI symbol was already synthesised under a
    // different qualified key (or its bare name), reuse the
    // existing FunctionId so codegen sees one declaration.
    if let Some(fid) = ctx.naming.ids.lookup_function(&ffi_symbol) {
        ctx.naming
            .ids
            .insert_function(qualified_key.to_string(), fid);
        return;
    }
    // Save/restore the caller's id counters — `synthesize_qualified`
    // runs mid-lowering of a real function, and a bare
    // `reset_function_ids()` at the bottom would zero the caller's
    // `next_local_id` (see the mirrored guard in `synthesize`).
    let saved_local = ctx.fn_ctx.next_local_id;
    let saved_param = ctx.fn_ctx.next_param_id;
    ctx.fn_ctx.next_param_id = 0;
    let mut params = Vec::with_capacity(export.params.len());
    for (i, p_ty) in export.params.iter().enumerate() {
        params.push(HirParameter {
            id: ctx.alloc_param_id(),
            name: axle_hir::naming::synthetic_arg_name(i),
            ty: super::lower_type_ref(ctx, p_ty, span),
            ownership: axle_ast::OwnershipKind::default(),
            span,
            noalias: false,
            slot_class: axle_hir::SlotClass::default(),
            abi_attrs: axle_hir::ParamAbiAttrs::default(),
        });
    }
    let return_type = super::lower_type_ref(ctx, &export.return_type, span);
    // Preserve the declared `throws` contract — see `resolve_throws_names`.
    let throws = resolve_throws_names(ctx, &export.throws, span);
    let hf = HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: ffi_symbol.clone(),
        params,
        return_type: return_type.clone(),
        body: HirBlock::empty(span),
        throws,
        is_async: false,
        is_native: true,
        locals: Vec::new(),
        span,
        fp_mode: axle_hir::FpMode::default(),
        may_throw: false,
        uses_arena: false,
        ctor_inits_all: false,
        effective_return_type: axle_hir::HirType::Unit,

        inline_hint: axle_hir::InlineHint::default(),
    };
    let fid = ctx.program.push_function(hf);
    ctx.naming
        .ids
        .insert_function(qualified_key.to_string(), fid);
    ctx.naming.ids.insert_function(ffi_symbol, fid);
    ctx.fn_ctx.next_local_id = saved_local;
    ctx.fn_ctx.next_param_id = saved_param;
}
