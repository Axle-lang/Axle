//! `readonly` + `writeonly` + `nocapture` parameter attributes —
//! lowering only.
//!
//! The three facts are decided in sema
//! (`axle_sema::hir_analyses::param_ref_attrs`): `readonly` when a
//! writes-through walk proves the body never writes through the pointer
//! and the pointer never escapes; `writeonly` the mirror — the body
//! writes through the pointer but never reads its pointee and never
//! captures it; `nocapture` when the pointer's escapable-ref value never
//! escapes the call. This file reads the stamped
//! `HirParameter.abi_attrs.{readonly, writeonly, nocapture}` and applies
//! the matching LLVM attribute — it never inspects `HirType` or the body
//! (CONV-001). `readonly` and `writeonly` are mutually exclusive by
//! construction in sema, so at most one attaches.
//!
//! All three are meaningful only on a pointer-shaped LLVM slot, so a
//! stamp landing on a non-pointer slot (an `i64`-lowered handle, a
//! scalar) is silently skipped. A wrong `readonly` would let `-O2`
//! delete a store, a wrong `writeonly` would let it drop a load, and a
//! wrong `nocapture` would let it reuse a live allocation — all silent
//! miscompiles — so the soundness lives wholly in the sema proof this
//! module transcribes.

use crate::error::CodegenError;
use axle_codegen_kernel::{apply_param_attr, nth_param, AttrKind};
use axle_hir::HirParameter;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply `readonly` / `writeonly` / `nocapture` to every parameter sema
/// stamped, on its pointer-shaped LLVM slot. No-op for a parameter
/// carrying none of the bits or lowered to a non-pointer slot.
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) -> Result<(), CodegenError> {
    for (i, p) in params.iter().enumerate() {
        if !p.abi_attrs.readonly && !p.abi_attrs.writeonly && !p.abi_attrs.nocapture {
            continue;
        }
        let param_value = nth_param(llvm_fn, i)?;
        if !matches!(param_value.get_type(), BasicTypeEnum::PointerType(_)) {
            continue;
        }
        if p.abi_attrs.readonly {
            apply_param_attr(context, llvm_fn, AttrKind::ReadonlyParam, i as u32);
        }
        // `writeonly` is mutually exclusive with `readonly` in sema, so
        // the two `if`s never both fire.
        if p.abi_attrs.writeonly {
            apply_param_attr(context, llvm_fn, AttrKind::WriteonlyParam, i as u32);
        }
        if p.abi_attrs.nocapture {
            apply_param_attr(context, llvm_fn, AttrKind::CapturesNone, i as u32);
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

    fn param(readonly: bool, nocapture: bool) -> HirParameter {
        HirParameter {
            abi_attrs: ParamAbiAttrs {
                readonly,
                nocapture,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// A pointer param stamped both bits carries both LLVM attributes on
    /// its slot; the module verifies.
    #[test]
    fn readonly_and_nocapture_land_on_pointer_slot() {
        let context = Context::create();
        let module = context.create_module("ref_attrs_ptr");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = context.void_type().fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("one_ptr", fn_ty, None);

        apply(&context, f, &[param(true, true)])
            .expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert!(ir.contains("readonly"), "expected readonly; got:\n{ir}");
        assert!(
            ir.contains("captures(none)"),
            "expected captures(none) (LLVM 21 spelling of nocapture); got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }

    /// A pointer param stamped `writeonly` carries the LLVM attribute on
    /// its slot (and not `readonly`); the module verifies.
    #[test]
    fn writeonly_lands_on_pointer_slot() {
        let context = Context::create();
        let module = context.create_module("ref_attrs_wo");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = context.void_type().fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("wo_ptr", fn_ty, None);

        let p = HirParameter {
            abi_attrs: ParamAbiAttrs {
                writeonly: true,
                ..Default::default()
            },
            ..Default::default()
        };
        apply(&context, f, &[p]).expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert!(ir.contains("writeonly"), "expected writeonly; got:\n{ir}");
        assert!(
            !ir.contains("readonly"),
            "writeonly slot must not also carry readonly; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }

    /// The attributes are pointer-only: a stamp on a non-pointer slot is
    /// silently skipped (they are invalid on a scalar slot).
    #[test]
    fn ref_attrs_skipped_on_non_pointer_slot() {
        let context = Context::create();
        let module = context.create_module("ref_attrs_int");
        let i64_ty = context.i64_type();
        let fn_ty = context.void_type().fn_type(&[i64_ty.into()], false);
        let f = module.add_function("int_param", fn_ty, None);

        apply(&context, f, &[param(true, true)])
            .expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("readonly") && !ir.contains("captures(none)"),
            "neither attribute may attach to a non-pointer slot; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }

    /// End-to-end through `compile_hir_to_module`: a function whose first
    /// pointer parameter is sema-stamped `readonly` (a read-only receiver)
    /// carries `readonly` in the emitted IR, while an un-stamped
    /// (written-through) sibling pointer parameter does not — and the
    /// module verifies. Mirrors the miscompile-critical contract: only the
    /// proven-clean slot earns the attribute.
    #[test]
    fn stamped_param_carries_readonly_in_emitted_ir() {
        use crate::hir_codegen::compile_hir_to_module;
        use axle_hir::{
            HirBlock, HirFunction, HirParameter, HirProgram, HirType, ParamAbiAttrs, ParamId,
        };

        let ptr_param = |id: u32, name: &str, attrs: ParamAbiAttrs| HirParameter {
            id: ParamId::new(id),
            name: name.into(),
            ty: HirType::HeapOwned(Box::new(HirType::I32)),
            abi_attrs: attrs,
            ..Default::default()
        };
        let clean = ParamAbiAttrs {
            readonly: true,
            nocapture: true,
            ..Default::default()
        };
        let f = HirFunction {
            name: "touch".into(),
            params: vec![
                ptr_param(0, "ro", clean),
                ptr_param(1, "rw", ParamAbiAttrs::default()),
            ],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], axle_diagnostics::Span::dummy()),
            span: axle_diagnostics::Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("module compiles");
        module.verify().expect("module must verify");
        let ir = module.print_to_string().to_string();
        // The stamped slot carries both attributes; the written-through
        // sibling slot stays bare. Assert the exact signature so the
        // `captures(none)` on the `llvm.lifetime.*` intrinsic declarations
        // does not inflate a bare substring count. `captures(none)` is the
        // LLVM 21 spelling of the dropped `nocapture` enum attribute.
        assert!(
            ir.contains("@touch(ptr readonly captures(none) %0, ptr %1)"),
            "readonly / captures(none) must land on the stamped slot 0 only; IR:\n{ir}"
        );
        // The written-through sibling must not carry `readonly`.
        assert_eq!(
            ir.matches("readonly").count(),
            1,
            "only the stamped slot may carry readonly; IR:\n{ir}"
        );
    }

    /// No stamp → no attribute.
    #[test]
    fn no_stamp_emits_no_attribute() {
        let context = Context::create();
        let module = context.create_module("ref_attrs_none");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = context.void_type().fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("one_ptr", fn_ty, None);

        apply(&context, f, &[param(false, false)])
            .expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("readonly") && !ir.contains("captures(none)"),
            "no stamps means no attributes; got:\n{ir}"
        );
    }
}
