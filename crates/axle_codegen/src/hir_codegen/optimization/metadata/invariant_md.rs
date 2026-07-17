//! `!invariant.load` metadata.
//!
//! Tells LLVM the contents of the loaded memory location are
//! immutable for the lifetime of the program — LLVM may then hoist
//! the load out of loops, CSE it across basic blocks, or fold
//! downstream uses into constants once it discovers the pointed-to
//! global.
//!
//! Wired sites:
//!
//!   * **RTTI tag load** (`expr/rtti.rs`) — `__type_id` is written once
//!     at allocation and never re-stored, so the tag fetch is invariant.
//!   * **Array length load** (`mem/index/gep.rs`) — the length header is
//!     fixed once at allocation.
//!
//! `@llvm.invariant.start` / `@llvm.invariant.end` are not emitted: they
//! need an explicit lifetime tracker like the one in `lifetime.rs`.

use crate::error::CodegenError;
use axle_codegen_kernel::{kind_id, md_node, set_metadata};
use axle_common::abi::llvm_md;
use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, InstructionValue};

/// Stamp `!invariant.load !{}` onto `inst`. Caller must guarantee
/// the loaded location never observes a write after the load
/// becomes reachable — e.g. the RTTI tag load (`__type_id` is
/// written exactly once at allocation, never re-stored) so LLVM may
/// CSE / hoist the tag fetch across repeated `is T` checks.
///
/// The low-level primitive: a caller that already holds the load
/// `InstructionValue` uses this directly; [`attach_to_load_value`] is
/// the convenience wrapper for a `BasicValueEnum`.
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach<'ctx>(
    context: &'ctx Context,
    inst: InstructionValue<'ctx>,
) -> Result<(), CodegenError> {
    let node = md_node(context, &[]);
    set_metadata(inst, kind_id(context, llvm_md::KIND_INVARIANT_LOAD), node)?;
    Ok(())
}

/// Convenience: when `value` is the result of an LLVM `load`, stamp
/// `!invariant.load` on the underlying instruction. No-op for
/// constants, GEPs, or anything that didn't come straight out of a
/// `load`. Delegates the actual attach to [`attach`].
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach_to_load_value<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    let Some(inst) = super::underlying_load(value) else {
        return Ok(());
    };
    attach(context, inst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::values::BasicValue;
    use inkwell::AddressSpace;

    /// `!invariant.load` on a real load must keep the module valid;
    /// a non-load value (here a GEP) is a no-op.
    #[test]
    fn invariant_load_stamped_only_on_load_and_verifies() {
        let context = Context::create();
        let module = context.create_module("invariant_md_test");
        let builder = context.create_builder();

        let i32_ty = context.i32_type();
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = i32_ty.fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("read_const", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);

        let ptr = f.get_nth_param(0).expect("p0").into_pointer_value();
        // A GEP is not a load — must be skipped silently.
        let gep = unsafe {
            builder
                .build_gep(i32_ty, ptr, &[i32_ty.const_int(0, false)], "gep")
                .expect("gep")
        };
        attach_to_load_value(&context, gep.as_basic_value_enum()).expect("no-op attach");

        let loaded = builder.build_load(i32_ty, ptr, "v").expect("load");
        attach_to_load_value(&context, loaded).expect("attach invariant.load");
        builder.build_return(Some(&loaded)).expect("ret");

        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("!invariant.load"),
            "load must carry !invariant.load; got:\n{ir}"
        );
        module
            .verify()
            .expect("module with !invariant.load must verify");
    }
}
