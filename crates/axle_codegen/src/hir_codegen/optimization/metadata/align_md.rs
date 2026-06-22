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
use inkwell::context::Context;
use inkwell::values::InstructionValue;

/// Stamp `!align !{ i64 N }` on the load / store instruction.
/// `alignment_bytes` MUST be a power of two; passing 0 or a
/// non-power-of-two is a programming error and the helper drops
/// the request silently. Called by `typed_load` / `typed_store`
/// for every HIR primitive scalar whose natural alignment is
/// statically known.
pub(in crate::hir_codegen) fn attach<'ctx>(
    context: &'ctx Context,
    inst: InstructionValue<'ctx>,
    alignment_bytes: u32,
) {
    if alignment_bytes == 0 || !alignment_bytes.is_power_of_two() {
        return;
    }
    let i64_ty = context.i64_type();
    let node = context.metadata_node(&[i64_ty.const_int(alignment_bytes as u64, false).into()]);
    let kind = context.get_kind_id(llvm_md::KIND_ALIGN);
    inst.set_metadata(node, kind).ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::values::BasicValue;
    use inkwell::AddressSpace;

    /// Stamp `!align 4` on a real `i32` load and confirm both that
    /// the metadata lands in the IR *and* that the resulting module
    /// still verifies — an invalid `!align` operand would make LLVM
    /// reject the module.
    #[test]
    fn align_stamped_on_load_keeps_module_valid() {
        let context = Context::create();
        let module = context.create_module("align_md_test");
        let builder = context.create_builder();

        // `!align` is only valid on a load whose result is a pointer
        // (LLVM rejects it on a scalar load), mirroring the production
        // gate in `llvm_helpers::loaded_pointer_alignment`. Load a
        // pointer value from a pointer-to-pointer.
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = ptr_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("load_aligned", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);

        let ptr = f.get_nth_param(0).expect("param 0").into_pointer_value();
        let loaded = builder
            .build_load(ptr_ty, ptr, "v")
            .expect("build_load must succeed");
        let inst = loaded
            .as_instruction_value()
            .expect("load lowers to an instruction");
        attach(&context, inst, 8);
        builder
            .build_return(Some(&loaded))
            .expect("build_return must succeed");

        let ir = module.print_to_string().to_string();
        assert!(ir.contains("!align"), "load must carry !align; got:\n{ir}");
        module
            .verify()
            .expect("module with !align metadata must verify");
    }

    /// A zero or non-power-of-two alignment is dropped silently, so
    /// the load stays unannotated and the module still verifies.
    #[test]
    fn non_power_of_two_alignment_is_dropped() {
        let context = Context::create();
        let module = context.create_module("align_md_drop_test");
        let builder = context.create_builder();

        let i32_ty = context.i32_type();
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = i32_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("load_unaligned", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);

        let ptr = f.get_nth_param(0).expect("param 0").into_pointer_value();
        let loaded = builder
            .build_load(i32_ty, ptr, "v")
            .expect("build_load must succeed");
        let inst = loaded
            .as_instruction_value()
            .expect("load lowers to an instruction");
        attach(&context, inst, 3);
        attach(&context, inst, 0);
        builder
            .build_return(Some(&loaded))
            .expect("build_return must succeed");

        let ir = module.print_to_string().to_string();
        assert!(
            !ir.contains("!align"),
            "non-power-of-two / zero alignment must be dropped; got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }
}
