//! `!align` metadata on a load whose **loaded value** is a pointer whose type
//! proves an alignment.
//!
//! Tells LLVM that pointer is aligned to at least the advertised number of
//! bytes — without it LLVM falls back to the type's ABI alignment, which may be
//! looser than what the source type guarantees.
//!
//! One door, one fact. The only caller is the aligned pointer load
//! (`ctx::llvm_helpers::load_with`), and the alignment it passes is
//! `HirType::loaded_pointer_alignment` read off the type, never a site
//! re-deriving it. Only a `Shared` handle's type proves one; a scalar load or
//! any other pointer kind stays unattributed — better silent than wrong, and
//! LLVM's verifier rejects `!align` on a non-pointer load.

use axle_common::abi::llvm_md;
use axle_common::IntKind;

use axle_codegen_llvm_kernel::annotate::MdBuilder;
use axle_codegen_llvm_kernel::ir::Instruction;

use crate::error::CodegenError;

/// Stamp `!align !{ i64 N }` on a load whose loaded value is a pointer of
/// statically-known alignment.
///
/// `alignment_bytes` comes from `HirType::loaded_pointer_alignment`, so it is a
/// power of two by construction and the `0` / non-power-of-two branch below is
/// unreachable through that caller — it stands as a guard on the parameter, not
/// as a live path. A scalar load never reaches here: only a `Shared` handle's
/// type proves an alignment.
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

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::{Context, Value};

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
        // gate: `HirType::loaded_pointer_alignment` states one only for a
        // pointer whose kind proves it. Load a pointer value from a
        // pointer-to-pointer.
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
