//! Value-to-pointer spill: a `StructInit` or register-sized aggregate lowers to a
//! value, but a `field` load or a memcpy needs a pointer. The spill goes through
//! `entry_slot` so no consumer emits a mid-block alloca.

use axle_codegen_llvm_kernel::ir::{Pointer, Value};

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// `val` as a pointer, spilled into an entry-block slot when it is not one,
    /// so a loop does not grow the stack per iteration.
    pub(in crate::hir_codegen) fn as_ptr_or_spill(
        &mut self,
        val: Value<'ctx>,
        label: &str,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        match val.as_pointer() {
            Some(p) => Ok(p),
            None => Ok(self.entry_alloca_init(val.repr(), val, label)?.ptr()),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::widths::SignFill;
    use axle_common::IntBits;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;

    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use crate::labels;

    fn fresh_in_function<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "spill_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
        let host_ty = FnParams::new().fn_type_void(context.types());
        let host = cg.mcg.module.declare_function("spill_host", host_ty, None);
        let entry = cg.ir().append_in(host, labels::LL_ENTRY_BB);
        cg.ir().position(entry);
        cg
    }

    /// A pointer already has an address, so it is returned as is and no slot is
    /// spent on it.
    #[test]
    fn test_as_ptr_or_spill_passes_a_pointer_through_without_a_slot() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let pointer = cg.pointer_type().const_null();
        cg.as_ptr_or_spill(pointer.into(), labels::LL_TEST_LOCAL)
            .expect("a pointer needs no spill");
        assert!(
            !cg.mcg.module.ir_text().contains("alloca"),
            "a pointer value must not be copied into a slot"
        );
    }

    /// A scalar has no address, so it is stored into an entry-block slot whose
    /// pointer the consumer then reads through.
    #[test]
    fn test_as_ptr_or_spill_stores_a_scalar_into_an_entry_slot() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let scalar = cg.types().int(IntBits::B32).const_bits(7, SignFill::Zeroed);
        cg.as_ptr_or_spill(scalar.into(), labels::LL_TEST_LOCAL)
            .expect("a scalar spills into a slot");
        let ir = cg.mcg.module.ir_text();
        assert!(
            ir.contains("= alloca i32"),
            "the scalar gets an alloca — IR:\n{ir}"
        );
        assert!(
            ir.contains("store i32 7"),
            "the scalar is stored into its slot — IR:\n{ir}"
        );
    }
}
