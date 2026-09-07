//! `noalias` parameter attribute — pure projection of the sema-stamped
//! `HirParameter.abi_attrs.noalias`.
//!
//! The boolean is decided once in sema
//! (`axle_sema::hir_analyses::param_abi_attrs`): it OR-es the explicit
//! source `@noalias` annotation with the structural "lone `own<T>`
//! pointer parameter" rule. Codegen does not re-derive it — it reads
//! the field and attaches LLVM `noalias` on every pointer-shaped slot
//! that carries it, the same `restrict`-style invariant LLVM's
//! vectoriser uses to emit SIMD loops instead of the scalar safe path.
//!
//! The attribute is silently skipped when the parameter doesn't lower
//! to a pointer (an `i32` slot with the flag has nothing to apply to)
//! — `noalias` is only meaningful on a pointer-shaped LLVM slot.

use crate::error::CodegenError;
use axle_codegen_kernel::{apply_param_attr, nth_param, AttrKind};
use axle_hir::HirParameter;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply the `noalias` attribute to every parameter sema stamped with
/// `abi_attrs.noalias`. Public entry point used by `functions::declare`.
/// No-op when no parameter carries the flag.
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) -> Result<(), CodegenError> {
    for (i, p) in params.iter().enumerate() {
        if p.abi_attrs.noalias {
            apply_noalias_if_pointer(context, llvm_fn, i)?;
        }
    }
    Ok(())
}

/// Attach the LLVM `noalias` attribute to parameter `index` when
/// the LLVM type is a pointer. Anything else (the flag landed on a
/// non-pointer slot) silently no-ops — the attribute is only
/// meaningful on pointer-shaped slots.
fn apply_noalias_if_pointer<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    index: usize,
) -> Result<(), CodegenError> {
    let param_value = nth_param(llvm_fn, index)?;
    if !matches!(param_value.get_type(), BasicTypeEnum::PointerType(_)) {
        return Ok(());
    }
    apply_param_attr(context, llvm_fn, AttrKind::Noalias, index as u32);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::ParamAbiAttrs;
    use inkwell::context::Context;
    use inkwell::AddressSpace;

    /// One [`HirParameter`] with the requested `noalias` flag; the
    /// other fields are irrelevant to `annotated::apply` (it reads
    /// only `abi_attrs.noalias` and the LLVM slot type).
    fn param(noalias: bool) -> HirParameter {
        HirParameter {
            abi_attrs: ParamAbiAttrs {
                noalias,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// A pointer parameter sema stamped with `noalias` lands the LLVM
    /// `noalias` attribute on exactly that slot; a sibling pointer
    /// param without the flag stays bare.
    #[test]
    fn noalias_lands_on_the_stamped_pointer_slot_only() {
        let context = Context::create();
        // Module name must avoid the substring "noalias" — it would
        // inflate the `matches("noalias")` count below.
        let module = context.create_module("na_lands");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = context
            .void_type()
            .fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
        let f = module.add_function("two_ptrs", fn_ty, None);

        // Slot 0 stamped, slot 1 not.
        apply(&context, f, &[param(true), param(false)])
            .expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert_eq!(
            ir.matches("noalias").count(),
            1,
            "exactly one slot must carry noalias; got:\n{ir}"
        );
        // The attribute must sit on the first param: the signature
        // prints `(ptr noalias, ptr)` — slot 0 carries it, slot 1 is bare.
        assert!(
            ir.contains("(ptr noalias, ptr)"),
            "noalias must land on slot 0 only; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }

    /// The flag stamped on a non-pointer slot (e.g. an `i64` lowered
    /// from a handle) silently no-ops — `noalias` is meaningless on a
    /// non-pointer LLVM slot.
    #[test]
    fn noalias_on_non_pointer_slot_is_noop() {
        let context = Context::create();
        let module = context.create_module("na_nonptr");
        let i64_ty = context.i64_type();
        let fn_ty = context.void_type().fn_type(&[i64_ty.into()], false);
        let f = module.add_function("int_param", fn_ty, None);

        apply(&context, f, &[param(true)])
            .expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("noalias"),
            "noalias must not attach to a non-pointer slot; got:\n{ir}"
        );
    }

    /// No parameter carries the flag → no attribute emitted at all.
    #[test]
    fn no_flag_emits_no_attribute() {
        let context = Context::create();
        let module = context.create_module("na_none");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = context.void_type().fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("one_ptr", fn_ty, None);

        apply(&context, f, &[param(false)])
            .expect("the fixture's LLVM signature matches its parameter list");

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("noalias"),
            "no stamped param means no noalias; got:\n{ir}"
        );
    }
}
