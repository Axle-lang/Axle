//! `nonnull` + `noundef` parameter attributes — lowering only.
//!
//! The classification rule lives in sema
//! (`axle_sema::hir_analyses::param_abi_attrs`) and is
//! stamped onto each [`HirParameter::abi_attrs`] before codegen
//! runs. This file reads the stamp and applies the matching LLVM
//! attributes; it does NOT inspect `HirType` itself — keeping the
//! decision in sema means the classification is testable without
//! standing up an LLVM context.
//!
//! The companion `dereferenceable(N)` attribute — which needs the
//! pointee's `size_of`, so it also reads the class layout — lives in
//! the sibling [`super::dereferenceable`] module.
//!
//! ## `noundef` invariant
//!
//! `noundef` is applied to *every* parameter slot the stamp marks,
//! across all types. That is sound only because every Axle parameter
//! is fully initialised by the caller at the call site — Axle exposes
//! no `mem::uninitialized`, no by-value `union`, and no read of a
//! not-yet-written field passed by value. A `noundef` parameter that
//! received `undef` / `poison` would be UB, so the day a feature can
//! pass a partially-initialised value, the sema stamp
//! (`param_abi_attrs::derive`) must stop setting `noundef` for it —
//! this emission site trusts that decision and does not re-check it.

use crate::error::CodegenError;
use axle_codegen_kernel::{apply_param_attr, nth_param, AttrKind};
use axle_hir::HirParameter;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply `nonnull` / `noundef` to every parameter that supports them.
/// No-op when the LLVM build doesn't expose either attribute kind id.
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) -> Result<(), CodegenError> {
    for (i, p) in params.iter().enumerate() {
        let param_value = nth_param(llvm_fn, i)?;
        let is_ptr = matches!(param_value.get_type(), BasicTypeEnum::PointerType(_));

        if is_ptr && p.abi_attrs.nonnull {
            apply_param_attr(context, llvm_fn, AttrKind::Nonnull, i as u32);
        }
        if p.abi_attrs.noundef {
            apply_param_attr(context, llvm_fn, AttrKind::Noundef, i as u32);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::ParamAbiAttrs;
    use inkwell::context::Context;
    use inkwell::AddressSpace;

    fn param(nonnull: bool, noundef: bool) -> HirParameter {
        HirParameter {
            abi_attrs: ParamAbiAttrs {
                nonnull,
                noundef,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// A pointer param stamped `nonnull` + `noundef` gets both LLVM
    /// attributes on its slot; the module verifies.
    #[test]
    fn nonnull_and_noundef_land_on_pointer_slot() {
        let context = Context::create();
        let module = context.create_module("nullness_ptr_test");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = context.void_type().fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("one_ptr", fn_ty, None);

        apply(&context, f, &[param(true, true)])
            .expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert!(ir.contains("nonnull"), "expected nonnull; got:\n{ir}");
        assert!(ir.contains("noundef"), "expected noundef; got:\n{ir}");
        module.verify().expect("module must verify");
    }

    /// `nonnull` is pointer-only: stamped on a non-pointer slot it is
    /// skipped, while `noundef` (valid on any scalar) still applies.
    #[test]
    fn nonnull_skipped_on_non_pointer_noundef_kept() {
        let context = Context::create();
        let module = context.create_module("nullness_int_test");
        let i64_ty = context.i64_type();
        let fn_ty = context.void_type().fn_type(&[i64_ty.into()], false);
        let f = module.add_function("int_param", fn_ty, None);

        apply(&context, f, &[param(true, true)])
            .expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("nonnull"),
            "nonnull must not attach to a non-pointer slot; got:\n{ir}"
        );
        assert!(
            ir.contains("noundef"),
            "noundef applies to any scalar slot; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }

    /// No stamps → no attributes.
    #[test]
    fn no_stamp_emits_no_attribute() {
        let context = Context::create();
        let module = context.create_module("nullness_none_test");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = context.void_type().fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("one_ptr", fn_ty, None);

        apply(&context, f, &[param(false, false)])
            .expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("nonnull") && !ir.contains("noundef"),
            "no stamps means no attributes; got:\n{ir}"
        );
    }
}
