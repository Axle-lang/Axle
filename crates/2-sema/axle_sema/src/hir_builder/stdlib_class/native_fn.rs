//! Synthesise an `extern "C"` `HirFunction` mirroring a stdlib method.
//!
//! Stdlib methods don't have an Axle-side body — at LLVM time they
//! emit an extern declaration that the linker pairs with the Rust
//! `#[axle_native]` impl in `axle_stdlib/native/*.rs`. The HIR side
//! still needs a `HirFunction` slot so calls type-check and codegen
//! has somewhere to attach the FFI signature.

use axle_common::abi::symbol_dispatch;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirFunctionExport;
use axle_hir::{
    naming, FunctionId, HirBlock, HirFunction, HirFunctionKind, HirParameter, HirType, SelfAbiKind,
    TypeId,
};

use super::type_ref::{lower_type_ref, resolve_throws_names};
use super::{free_function, LowerCtx};

/// How the receiver of a native stdlib method crosses the ABI — the contract
/// behind the `User(class_id)` receiver type [`make_native_params`] gives it.
///
/// A **handle class** lowers `User(class)` to an LLVM `i64`: the instance *is*
/// the registry index the `_method(handle, …)` shim consumes, and there is no
/// pointer anywhere. Every other class lowers it to the instance pointer. A
/// `static fn` declares no receiver at all, which is the default.
fn method_self_abi(ctx: &LowerCtx, class_id: TypeId, is_static: bool) -> axle_hir::SelfAbiKind {
    if is_static {
        SelfAbiKind::None
    } else if ctx.program.stdlib_handle_classes.contains(&class_id) {
        SelfAbiKind::HandleIndex
    } else {
        SelfAbiKind::Pointer
    }
}

/// Build the parameter list for a native stdlib method. Param 0 is the `self`
/// receiver typed as plain `User(class_id)` — bypassing whatever shape the
/// metadata stored (`HeapOwned(User(_))` for regular classes) so `type_mapper`
/// lowers it to LLVM `i64` for handle-based classes, matching the native FFI's
/// `_method(handle, …)` shape.
///
/// Remaining params take their declared type via [`lower_type_ref`].
pub(super) fn make_native_params(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    export: &HirFunctionExport,
    span: Span,
) -> Vec<HirParameter> {
    let mut params: Vec<HirParameter> = Vec::with_capacity(export.params.len());
    for (i, p_ty) in export.params.iter().enumerate() {
        // Param 0 of an instance method is the implicit `self`, typed plain
        // `User(class_id)` so a handle class lowers to LLVM `i64`; a `static fn`
        // has no `self` prefix — every entry is user-visible.
        let is_self_slot = i == 0 && !export.is_static;
        let (name, ownership, ty) = if is_self_slot {
            (
                naming::SELF_PARAM_NAME.to_string(),
                export.ownership_of_param(i),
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
                .unwrap_or_else(|| naming::synthetic_arg_name(user_idx));
            (
                name,
                export.ownership_of_param(i),
                lower_type_ref(ctx, p_ty, span),
            )
        };
        let mut param = HirParameter::new(ctx.alloc_param_id(), name, ty, ownership, span);

        // The body is in `stdlib.bc`; what it does with the argument is what
        // the build that compiled it wrote down.
        param.set_body_keep(export.kept_param(i));
        params.push(param);
    }
    params
}

/// The stdlib method a native function is synthesised for.
#[derive(Clone, Copy)]
pub(super) struct NativeMethod<'a> {
    pub(super) class_id: TypeId,
    pub(super) module_path: &'a str,
    pub(super) class_name: &'a str,
    pub(super) method_name: &'a str,
}

/// Synthesise a native HIR function mirroring a stdlib method.
///
/// `name` is the qualified HIR key (`"ProcessBuilder.start"`), the spelling
/// every other method in the program carries and the key the name tables and
/// the editor tools read. A bare method name here would mean a *different*
/// member than a user function of the same name while looking exactly like it,
/// and every scan of `program.functions` keyed on the name reads the first hit.
///
/// The FFI-mangled symbol lives in `link_symbol`, which codegen emits as the
/// extern decl pairing with the Rust `#[axle_native]` impl.
pub(super) fn synthesise_native_fn(
    ctx: &mut LowerCtx,
    method: &NativeMethod<'_>,
    export: &HirFunctionExport,
    span: Span,
) -> FunctionId {
    let NativeMethod {
        class_id,
        module_path,
        class_name,
        method_name,
    } = *method;

    // The export's name / `ffi_symbol` still carry the unmangled `"Class.method"`
    // form; the mangled LLVM symbol is computed by the stdlib build script right
    // before emitting bitcode, so recompute it here to match.
    let ffi_symbol = symbol_dispatch::mangle_method(module_path, class_name, method_name);

    // Can run mid-lowering of a real function, so the counter guard
    // (`with_saved_fn_counters`) saves/restores the caller's `next_local_id` /
    // `next_param_id` — else the synthesised fn would zero them and collide a
    // later `let` on `LocalId(0)`.
    free_function::with_saved_fn_counters(ctx, |ctx| {
        let params = make_native_params(ctx, class_id, export, span);
        let return_type = lower_type_ref(ctx, &export.return_type, span);

        // Carry the declared `throws` contract into the synthesised HIR
        // so `may_throw::compute` classifies the method correctly —
        // without it `HashMap.get`'s post-call exception poll is dropped.
        let throws = resolve_throws_names(ctx, &export.throws, span);

        let body = HirBlock::empty(span);

        // A static stdlib method gets `StaticMethod` so call-site dispatch skips
        // receiver synthesis; an instance method stays `Free` (its `self` is
        // already `params[0]`), the kind carrying grouping metadata only.
        let kind = if export.is_static {
            HirFunctionKind::StaticMethod { class: class_id }
        } else {
            HirFunctionKind::Free
        };

        // The qualified key, as for every other method in the program
        // (`naming::llvm_name` mints it on the user path) and the same key the
        // metadata carries. The mangled symbol moves to `link_symbol`, which is
        // what codegen reads: `link_symbol ?? name`.
        let hf = HirFunction {
            kind,
            id: FunctionId::new(0),
            name: naming::qualified_method_key(class_name, method_name),
            link_symbol: Some(ffi_symbol.clone()),
            params,
            return_type,
            body,
            throws,
            is_native: true,
            span,
            self_abi: method_self_abi(ctx, class_id, export.is_static),
            returns_fresh_alloc: export.returns_fresh_alloc_stamp(),
            wait: export.wait,
            ..Default::default()
        };
        let fid = ctx.program.push_function(hf);
        ctx.naming.ids.insert_function(ffi_symbol.clone(), fid);

        // Registered here, the one place the class/method pair is in hand; see
        // `HirProgram::reraises_captured_exception`.
        if class_name == naming::THREAD_TYPE_NAME && method_name == naming::THREAD_JOIN_METHOD {
            ctx.program.reraises_captured_exception.insert(fid);
        }

        // The stub is bodiless, so the "an `is_native` return is a fresh value" inference cannot
        // be checked here — carry the answer the build that saw the body gave, because the
        // inference is a glibc abort on a method handing back a receiver field. Keying on
        // `!export.is_native` would be too wide (it also demotes genuine Axle-bodied producers).
        if export.returns_borrowed_field {
            ctx.program.stdlib_opaque_returns.insert(fid);
        }
        // Bodiless here too, so a fluent method's `return self` would read as a
        // fresh result and a second owner of its receiver.
        if let Some(position) = export.returned_argument {
            ctx.program.stdlib_returned_arguments.insert(fid, position);
        }
        fid
    })
}

#[cfg(test)]
mod tests {
    use axle_hir::SelfAbiKind;

    use super::*;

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
