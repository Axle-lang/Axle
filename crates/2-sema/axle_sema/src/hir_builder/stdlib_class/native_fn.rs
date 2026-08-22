//! Synthesise an `extern "C"` `HirFunction` mirroring a stdlib method.
//!
//! Stdlib methods don't have an Axle-side body — at LLVM time they
//! emit an extern declaration that the linker pairs with the Rust
//! `#[axle_native]` impl in `axle_stdlib/native/*.rs`. The HIR side
//! still needs a `HirFunction` slot so calls type-check and codegen
//! has somewhere to attach the FFI signature.

use super::type_ref::{lower_type_ref, resolve_throws_names};
use super::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirFunctionExport;
use axle_hir::{FunctionId, HirBlock, HirFunction, HirParameter, HirType, TypeId};

/// How the receiver of a native stdlib method crosses the ABI — the contract
/// behind the `User(class_id)` receiver type [`make_native_params`] gives it.
///
/// A **handle class** lowers `User(class)` to an LLVM `i64`: the instance *is*
/// the registry index the `_method(handle, …)` shim consumes, and there is no
/// pointer anywhere. Every other class lowers it to the instance pointer. A
/// `static fn` declares no receiver at all, which is the default.
fn method_self_abi(ctx: &LowerCtx, class_id: TypeId, is_static: bool) -> axle_hir::SelfAbiKind {
    if is_static {
        axle_hir::SelfAbiKind::None
    } else if ctx.program.stdlib_handle_classes.contains(&class_id) {
        axle_hir::SelfAbiKind::HandleIndex
    } else {
        axle_hir::SelfAbiKind::Pointer
    }
}

/// Build the parameter list for a native stdlib method. Param 0 is
/// the `self` receiver typed as plain `User(class_id)` — bypassing
/// whatever shape the metadata stored (`HeapOwned(User(_))` for
/// regular classes) so `type_mapper` lowers it to LLVM `i64` for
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
        // For instance methods, param 0 is the implicit `self`
        // receiver, typed as plain `User(class_id)` so handle-
        // based classes lower to LLVM `i64`. For `static fn`
        // declarations (`export.is_static`), every entry in
        // `export.params` is a user-visible param — no `self`
        // prefix, no receiver name.
        let is_self_slot = i == 0 && !export.is_static;
        let (name, ownership, ty) = if is_self_slot {
            (
                axle_hir::naming::SELF_PARAM_NAME.to_string(),
                axle_ast::OwnershipKind::Borrowed,
                HirType::User(class_id),
            )
        } else {
            let user_idx = if export.is_static { i } else { i - 1 };
            // Prefer the source parameter name carried in the metadata
            // (`param_names` is index-aligned with `params`) so hover /
            // signature help show `sin(x: f64)`; fall back to the
            // positional `argN` only for blobs predating that field.
            let name = export
                .param_names
                .get(i)
                .filter(|n| !n.is_empty())
                .cloned()
                .unwrap_or_else(|| axle_hir::naming::synthetic_arg_name(user_idx));
            (
                name,
                axle_ast::OwnershipKind::default(),
                lower_type_ref(ctx, p_ty, span),
            )
        };
        params.push(HirParameter::new(
            ctx.alloc_param_id(),
            name,
            ty,
            ownership,
            span,
        ));
    }
    params
}

/// Synthesise a native HIR function mirroring a stdlib method. The
/// `name` field carries the source method spelling (`sin`, `put`) for
/// display; the FFI-mangled symbol lives in `link_name`, which codegen
/// emits as the extern decl pairing with the Rust `#[axle_native]` impl.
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
        axle_common::abi::symbol_dispatch::mangle_method(module_path, class_name, method_name);

    // `synthesise_native_fn` can run mid-lowering of a real function
    // (e.g. `new HashMap()` / `m.put(...)` inside `main`), and
    // `make_native_params` below calls `alloc_param_id`. The shared
    // counter guard saves/restores the caller's `next_local_id` /
    // `next_param_id` (and restarts params at 0) so the synthesised fn
    // cannot zero the caller's counters and collide a later `let` on
    // `LocalId(0)` — one invariant, one helper.
    super::free_function::with_saved_fn_counters(ctx, |ctx| {
        let params = make_native_params(ctx, class_id, export, span);
        let return_type = lower_type_ref(ctx, &export.return_type, span);
        // Carry the declared `throws` contract into the synthesised HIR
        // so `may_throw::compute` classifies the method correctly —
        // without it `HashMap.get`'s post-call exception poll is dropped.
        let throws = resolve_throws_names(ctx, &export.throws, span);

        let body = HirBlock::empty(span);
        // Static stdlib methods get the `StaticMethod` kind so the
        // call-site dispatch knows to skip receiver synthesis. Instance
        // methods stay `Free`: their `self` slot is already materialised
        // as `params[0]` by `make_native_params`, so the kind here only
        // carries class-grouping metadata and never drives call-site
        // behaviour.
        let kind = if export.is_static {
            axle_hir::HirFunctionKind::StaticMethod { class: class_id }
        } else {
            axle_hir::HirFunctionKind::Free
        };
        // `name` carries the *source* spelling (`sin`, `put`) so every
        // surface that renders it — LSP hover / signature help / outline,
        // diagnostics — shows what the user wrote, never the FFI mangling.
        // The mangled symbol moves to `link_name`, which codegen's
        // `declare` reads as the LLVM symbol (`link_name ?? name`), so the
        // extern decl still pairs with the Rust `#[axle_native]` impl.
        let hf = HirFunction {
            kind,
            id: FunctionId::new(0),
            name: method_name.to_string(),
            link_name: Some(ffi_symbol.clone()),
            params,
            return_type,
            body,
            throws,
            is_native: true,
            span,
            self_abi: method_self_abi(ctx, class_id, export.is_static),
            ..Default::default()
        };
        let returns_string = matches!(hf.return_type, axle_hir::HirType::String);
        let fid = ctx.program.push_function(hf);
        ctx.naming.ids.insert_function(ffi_symbol.clone(), fid);
        // The stub is bodiless either way, so the "an `is_native` `string`
        // return is a fresh malloc'd buffer" inference cannot be checked here.
        // The build that *did* see the body says whether it hands back a
        // receiver field; carry that answer, because the inference is a glibc
        // abort on such a method (`Exception::getMessage` → the exception's own
        // `message`). Keying on `!export.is_native` instead would be too wide:
        // it also demotes genuine Axle-bodied producers like `I64::toString`,
        // whose result the caller then leaks.
        if returns_string && export.returns_borrowed_field {
            ctx.program.stdlib_opaque_string_returns.insert(fid);
        }
        fid
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::SelfAbiKind;

    /// A handle class's instance method takes the registry index; a regular
    /// stdlib class's takes the instance pointer. Swapping them passes LLVM
    /// verification and reads a pointer out of an integer.
    #[test]
    fn test_method_self_abi_handle_class_takes_the_registry_index() {
        let mut ctx = LowerCtx::new();
        let handle = TypeId::new(3);
        ctx.program.add_stdlib_handle_class(handle);
        assert_eq!(
            method_self_abi(&ctx, handle, false),
            SelfAbiKind::HandleIndex
        );
        assert_eq!(
            method_self_abi(&ctx, TypeId::new(4), false),
            SelfAbiKind::Pointer
        );
    }

    /// A `static fn` declares no receiver, so it keeps the free-function
    /// default whichever class it is grouped under.
    #[test]
    fn test_method_self_abi_static_method_has_no_receiver() {
        let mut ctx = LowerCtx::new();
        let handle = TypeId::new(3);
        ctx.program.add_stdlib_handle_class(handle);
        assert_eq!(method_self_abi(&ctx, handle, true), SelfAbiKind::None);
        assert_eq!(
            method_self_abi(&ctx, TypeId::new(4), true),
            SelfAbiKind::None
        );
    }
}
