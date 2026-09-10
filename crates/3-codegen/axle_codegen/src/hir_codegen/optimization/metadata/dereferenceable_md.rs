//! `!dereferenceable` metadata on loads that materialise a pointer to a
//! live, statically-sized object.
//!
//! Tells LLVM the loaded pointer is safe to read for at least `N` bytes,
//! so it may hoist / CSE / speculate loads through it (LICM) without
//! proving each access in-bounds itself. The sibling of the parameter
//! attribute in `optimization/attrs/param_attrs/dereferenceable.rs`,
//! applied to a *loaded* field pointer instead of a function argument.
//!
//! Soundness: `N` must never exceed the truly-live region — an
//! over-stated `N` is UB on a speculative read. The eligibility (an
//! `own` / `shared` / `borrow` / `arenaref` field of a sized user
//! class, `weak` excluded) is decided by sema
//! (`hir_analyses::load_abi_attrs`) and carried as the pointee class id
//! on [`axle_hir::LoadAbiAttrs::dereferenceable`]; the *size* `N` is
//! projected here from codegen's authoritative `TargetData` layout, so
//! the two can never drift on `N`.

use axle_codegen_kernel::{kind_id, md_node, set_metadata};
use axle_common::abi::llvm_md;
use inkwell::context::Context;
use inkwell::values::BasicValueEnum;
use inkwell::values::InstructionOpcode;

use crate::error::CodegenError;

/// Stamp `!dereferenceable !{ i64 n }` onto the load that produced
/// `value`. No-op when `value` is not a pointer-typed `Load`
/// instruction (the LLVM verifier rejects `!dereferenceable` on a
/// non-pointer load) or when `n == 0` (a zero-size pointee carries no
/// readable region to promise).
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
    n: u64,
) -> Result<(), CodegenError> {
    if n == 0 {
        return Ok(());
    }
    let BasicValueEnum::PointerValue(pv) = value else {
        return Ok(());
    };
    let Some(inst) = pv.as_instruction() else {
        return Ok(());
    };
    if inst.get_opcode() != InstructionOpcode::Load {
        return Ok(());
    }
    let node = md_node(context, &[context.i64_type().const_int(n, false).into()]);
    set_metadata(inst, kind_id(context, llvm_md::KIND_DEREFERENCEABLE), node)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::values::BasicValue;
    use inkwell::AddressSpace;

    /// Load a pointer from a pointer-to-pointer, attach
    /// `!dereferenceable(n)`, and return the module IR.
    fn load_ptr_with_deref_ir(n: u64) -> String {
        let context = Context::create();
        let module = context.create_module("dereferenceable_md_test");
        let builder = context.create_builder();
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = ptr_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("load_ptr", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        let pp = f.get_nth_param(0).expect("p0").into_pointer_value();
        let loaded = builder.build_load(ptr_ty, pp, "v").expect("load");
        attach(&context, loaded, n).expect("attach dereferenceable");
        builder
            .build_return(Some(&loaded))
            .expect("build_return must succeed");
        module.verify().expect("module must verify");
        module.print_to_string().to_string()
    }

    /// A positive size stamps `!dereferenceable` on the pointer load and
    /// the module verifies.
    #[test]
    fn test_attach_positive_size_stamps_metadata() {
        let ir = load_ptr_with_deref_ir(16);
        assert!(
            ir.contains("!dereferenceable"),
            "a positive size must attach !dereferenceable; got:\n{ir}"
        );
    }

    /// A zero size is a no-op — no `!dereferenceable` on the load.
    #[test]
    fn test_attach_zero_size_is_noop() {
        let ir = load_ptr_with_deref_ir(0);
        assert!(
            !ir.contains("!dereferenceable"),
            "a zero size must not attach !dereferenceable; got:\n{ir}"
        );
    }

    /// `!dereferenceable` is only valid on a pointer load — a scalar
    /// (`i32`) load is skipped so the module still verifies.
    #[test]
    fn test_attach_non_pointer_load_is_noop() {
        let context = Context::create();
        let module = context.create_module("dereferenceable_md_scalar_test");
        let builder = context.create_builder();
        let i32_ty = context.i32_type();
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = i32_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("load_i32", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        let p = f.get_nth_param(0).expect("p0").into_pointer_value();
        let loaded = builder.build_load(i32_ty, p, "v").expect("load");
        attach(&context, loaded.as_basic_value_enum(), 4).expect("no-op attach");
        builder.build_return(Some(&loaded)).expect("ret");
        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("!dereferenceable"),
            "a non-pointer load must be skipped; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }
}
