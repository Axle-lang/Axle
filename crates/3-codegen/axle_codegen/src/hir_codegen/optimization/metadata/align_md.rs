//! `!align` metadata on loads / stores with statically-known alignment.
//!
//! Tells LLVM the pointer operand of a load / store is aligned to at
//! least the advertised number of bytes — without it LLVM falls back
//! to the type's ABI alignment which may be looser than what the
//! source type actually guarantees.
//!
//! Stamping is opportunistic: callers that already know the
//! alignment (typically because they just emitted an `alloca` or a
//! `GEP` over a struct with a known layout) pass it explicitly.
//! Sites without that knowledge stay unattributed — better silent
//! than wrong.

use axle_common::abi::llvm_md;
use axle_common::IntKind;

use axle_codegen_kernel::annotate::MdBuilder;
use axle_codegen_kernel::ir::Instruction;

use crate::error::CodegenError;

/// Stamp `!align !{ i64 N }` on the load / store instruction.
/// `alignment_bytes` MUST be a power of two; passing 0 or a
/// non-power-of-two is a programming error and the helper drops
/// the request silently. Called by `typed_load` / `typed_store`
/// for every HIR primitive scalar whose natural alignment is
/// statically known.
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach
/// (the kernel maps that refusal to a typed error instead of dropping
/// it on the floor).
pub(in crate::hir_codegen) fn attach<'ctx>(
    md: MdBuilder<'ctx>,
    inst: Instruction<'ctx>,
    alignment_bytes: u32,
) -> Result<(), CodegenError> {
    if alignment_bytes == 0 || !alignment_bytes.is_power_of_two() {
        return Ok(());
    }
    md.stamp(
        inst,
        llvm_md::KIND_ALIGN,
        &[md.int_operand(IntKind::I64, u64::from(alignment_bytes))],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::{Context, Value};

    use super::*;

    /// Stamp `!align 4` on a real `i32` load and confirm both that
    /// the metadata lands in the IR *and* that the resulting module
    /// still verifies — an invalid `!align` operand would make LLVM
    /// reject the module.
    #[test]
    fn align_stamped_on_load_keeps_module_valid() {
        let context = Context::new();
        let module = context.open_module("align_md_test");
        let builder = context.open_builder();

        // `!align` is only valid on a load whose result is a pointer
        // (LLVM rejects it on a scalar load), mirroring the production
        // gate in `llvm_helpers::loaded_pointer_alignment`. Load a
        // pointer value from a pointer-to-pointer.
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(ptr_ty);
        let f = module.declare_function("load_aligned", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);

        let ptr = f.param(0).and_then(Value::as_pointer).expect("param 0");
        let loaded = builder
            .ir()
            .load(ptr_ty, ptr, "v")
            .expect("build_load must succeed");
        let inst = loaded.instruction().expect("load lowers to an instruction");
        attach(MdBuilder::new(&context), inst, 8).expect("attach align");
        builder
            .ir()
            .ret(Some(loaded.into()))
            .expect("build_return must succeed");

        let ir = module.ir_text();
        assert!(ir.contains("!align"), "load must carry !align; got:\n{ir}");
        module
            .verify()
            .expect("module with !align metadata must verify");
    }

    /// A zero or non-power-of-two alignment is dropped silently, so
    /// the load stays unannotated and the module still verifies.
    #[test]
    fn non_power_of_two_alignment_is_dropped() {
        let context = Context::new();
        let module = context.open_module("align_md_drop_test");
        let builder = context.open_builder();

        let i32_ty = context.types().int(IntBits::B32);
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(i32_ty);
        let f = module.declare_function("load_unaligned", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);

        let ptr = f.param(0).and_then(Value::as_pointer).expect("param 0");
        let loaded = builder
            .ir()
            .load(i32_ty, ptr, "v")
            .expect("build_load must succeed");
        let inst = loaded.instruction().expect("load lowers to an instruction");
        attach(MdBuilder::new(&context), inst, 3).expect("no-op attach");
        attach(MdBuilder::new(&context), inst, 0).expect("no-op attach");
        builder
            .ir()
            .ret(Some(loaded.into()))
            .expect("build_return must succeed");

        let ir = module.ir_text();
        assert!(
            !ir.contains("!align"),
            "non-power-of-two / zero alignment must be dropped; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }
}
