//! `!noundef` metadata on loads — asserts the loaded value carries
//! no `undef` / `poison` bit. Sound only for *scalar* loads (int /
//! float / pointer): Axle requires init-at-decl, so the whole scalar
//! was stored before it is read. An aggregate (struct / fixed-array /
//! tuple) loaded by value carries genuinely-`undef` inter-field
//! padding, so `!noundef` on such a load is UB. The caller
//! (`ctx::llvm_helpers::typed_load`) gates this to scalar loads via
//! `is_scalar_load`; `attach` itself assumes that contract.

use axle_common::abi::llvm_md;

use axle_codegen_kernel::annotate::MdBuilder;
use axle_codegen_kernel::ir::Instruction;

use crate::error::CodegenError;

/// Attach `!noundef !{}` to the load instruction. The metadata
/// node carries no operands — its presence alone is the assertion.
///
/// The caller must only invoke this on a *scalar* load (int / float /
/// pointer); see the module doc for why aggregate loads are excluded.
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach<'ctx>(
    md: MdBuilder<'ctx>,
    inst: Instruction<'ctx>,
) -> Result<(), CodegenError> {
    md.stamp(inst, llvm_md::KIND_NOUNDEF, &[])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::{Context, Value};

    use super::*;

    #[test]
    fn noundef_is_stamped_on_load() {
        let context = Context::new();
        let module = context.open_module("noundef_md_test");
        let builder = context.open_builder();

        let i32_ty = context.types().int(IntBits::B32);
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(i32_ty);
        let f = module.declare_function("load_one", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);

        let ptr = f.param(0).and_then(Value::as_pointer).unwrap();
        let loaded = builder
            .ir()
            .load(i32_ty, ptr, "v")
            .expect("build_load must succeed");
        let inst = loaded.instruction().expect("load lowers to an instruction");
        attach(MdBuilder::new(&context), inst).expect("attach noundef");
        builder
            .ir()
            .ret(Some(loaded.into()))
            .expect("build_return must succeed");

        let ir = module.ir_text();
        assert!(
            ir.contains("!noundef"),
            "load must carry !noundef metadata; got:\n{}",
            ir
        );
    }
}
