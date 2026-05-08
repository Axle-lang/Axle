//! Synthesise a `native` `HirFunction` mirroring a stdlib method.
//!
//! Stdlib methods don't have an Axle-side body — at LLVM time they
//! emit an extern declaration that the linker pairs with the Rust
//! `#[axle_native]` impl in `axle_stdlib/native/*.rs`. The HIR side
//! still needs a `HirFunction` slot so calls type-check and codegen
//! has somewhere to attach the FFI signature.

use super::type_ref::lower_type_ref;
use super::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirFunctionExport;
use axle_hir::{FunctionId, HirBlock, HirFunction, HirParameter, HirType, TypeId};

/// Build the parameter list for a native stdlib method. Param 0 is
/// the `self` receiver typed as plain `User(class_id)` — bypassing
/// whatever shape the metadata stored (`HeapOwned(User(_))` for
/// regular classes) so `type_mapper` lowers it to LLVM `i32` for
/// handle-based classes, matching the native FFI's
/// `_method(handle, …)` shape. Remaining params take their declared
/// type via [`lower_type_ref`].
pub(super) fn make_native_params(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    export: &HirFunctionExport,
    span: Span,
) -> Vec<HirParameter> {
    let mut params: Vec<HirParameter> = Vec::with_capacity(export.params.len());
    for (i, p_ty) in export.params.iter().enumerate() {
        let (name, ownership, ty) = if i == 0 {
            (
                axle_hir::naming::SELF_PARAM_NAME.to_string(),
                axle_ast::OwnershipKind::Borrowed,
                HirType::User(class_id),
            )
        } else {
            (
                format!("arg{}", i - 1),
                axle_ast::OwnershipKind::default(),
                lower_type_ref(ctx, p_ty, span),
            )
        };
        params.push(HirParameter {
            id: ctx.alloc_param_id(),
            name,
            ownership,
            ty,
            span,
            noalias: false,
            slot_class: axle_hir::SlotClass::default(),
        });
    }
    params
}

/// Synthesise a native HIR function mirroring a stdlib method. The
/// `name` field carries the FFI-mangled symbol so codegen's extern
/// decl pairs with the Rust `#[axle_native]` impl.
pub(super) fn synthesise_native_fn(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    module_path: &str,
    class_name: &str,
    method_name: &str,
    export: &HirFunctionExport,
    span: Span,
) -> FunctionId {
    // The stdlib's `HirFunctionExport.name` / `ffi_symbol` still
    // carry the unmangled `"Class.method"` form — the mangled LLVM
    // symbol is computed by the stdlib's build script right before
    // emitting bitcode (see `rewrite_stdlib_names` in
    // `axle_stdlib/build.rs`). Recompute it here so the extern
    // decl's name matches the compiled bitcode's symbol.
    let ffi_symbol =
        axle_common::abi::stdlib_symbol::mangle_method(module_path, class_name, method_name);
    let params = make_native_params(ctx, class_id, export, span);
    let return_type = lower_type_ref(ctx, &export.return_type, span);

    let body = HirBlock::empty(span);
    let hf = HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: ffi_symbol.clone(),
        params,
        return_type: return_type.clone(),
        body,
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
    // Reset the param id counter so subsequent real function
    // conversions start at ParamId(0). `alloc_param_id` was only
    // called for the synthesised method above.
    ctx.reset_function_ids();
    fid
}
