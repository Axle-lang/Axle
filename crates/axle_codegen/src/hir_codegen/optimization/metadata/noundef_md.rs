//! `!noundef` metadata on loads — asserts the loaded value carries
//! no `undef` / `poison` bit. Sound only for *scalar* loads (int /
//! float / pointer): Axle requires init-at-decl, so the whole scalar
//! was stored before it is read. An aggregate (struct / fixed-array /
//! tuple) loaded by value carries genuinely-`undef` inter-field
//! padding, so `!noundef` on such a load is UB. The caller
//! (`ctx::llvm_helpers::typed_load`) gates this to scalar loads via
//! `is_scalar_load`; `attach` itself assumes that contract.

use crate::error::CodegenError;
use axle_codegen_kernel::{kind_id, md_node, set_metadata};
use axle_common::abi::llvm_md;
use inkwell::context::Context;
use inkwell::values::InstructionValue;

/// Attach `!noundef !{}` to the load instruction. The metadata
/// node carries no operands — its presence alone is the assertion.
///
/// The caller must only invoke this on a *scalar* load (int / float /
/// pointer); see the module doc for why aggregate loads are excluded.
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach<'ctx>(
    context: &'ctx Context,
    inst: InstructionValue<'ctx>,
) -> Result<(), CodegenError> {
    let node = md_node(context, &[]);
    set_metadata(inst, kind_id(context, llvm_md::KIND_NOUNDEF), node)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;
    use inkwell::values::BasicValue;
    use inkwell::AddressSpace;

    #[test]
    fn noundef_is_stamped_on_load() {
        let context = Context::create();
        let module = context.create_module("noundef_md_test");
        let builder = context.create_builder();

        let i32_ty = context.i32_type();
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = i32_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("load_one", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);

        let ptr = f.get_nth_param(0).unwrap().into_pointer_value();
        let loaded = builder
            .build_load(i32_ty, ptr, "v")
            .expect("build_load must succeed");
        let inst = loaded
            .as_instruction_value()
            .expect("load lowers to an instruction");
        attach(&context, inst).expect("attach noundef");
        builder
            .build_return(Some(&loaded))
            .expect("build_return must succeed");

        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("!noundef"),
            "load must carry !noundef metadata; got:\n{}",
            ir
        );
    }
}
