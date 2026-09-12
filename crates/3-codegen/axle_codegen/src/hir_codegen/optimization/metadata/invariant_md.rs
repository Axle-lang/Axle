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

use axle_common::abi::llvm_md;

use axle_codegen_kernel::annotate::MdBuilder;
use axle_codegen_kernel::ir::{Instruction, Value};

use crate::error::CodegenError;

/// Stamp `!invariant.load !{}` onto `inst`. Caller must guarantee
/// the loaded location never observes a write after the load
/// becomes reachable — e.g. the RTTI tag load (`__type_id` is
/// written exactly once at allocation, never re-stored) so LLVM may
/// CSE / hoist the tag fetch across repeated `is T` checks.
///
/// The low-level primitive: a caller that already holds the load
/// `Instruction` uses this directly; [`attach_to_load_value`] is
/// the convenience wrapper for a `Value`.
///
/// # Errors
/// Surfaces [`CodegenError`] when LLVM refuses the metadata attach.
pub(in crate::hir_codegen) fn attach<'ctx>(
    md: MdBuilder<'ctx>,
    inst: Instruction<'ctx>,
) -> Result<(), CodegenError> {
    md.stamp(inst, llvm_md::KIND_INVARIANT_LOAD, &[])?;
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
    md: MdBuilder<'ctx>,
    value: Value<'ctx>,
) -> Result<(), CodegenError> {
    let Some(inst) = super::underlying_load(value) else {
        return Ok(());
    };
    attach(md, inst)
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use axle_codegen_kernel::bounds::IndexProof;
    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::{Context, ElemGep};

    use super::*;
    use axle_codegen_kernel::widths::SignFill;

    /// `!invariant.load` on a real load must keep the module valid;
    /// a non-load value (here a GEP) is a no-op.
    #[test]
    fn invariant_load_stamped_only_on_load_and_verifies() {
        let context = Context::new();
        let module = context.open_module("invariant_md_test");
        let builder = context.open_builder();

        let i32_ty = context.types().int(IntBits::B32);
        let ptr_ty = context.types().pointer();
        let fn_ty = FnParams::new().and(ptr_ty).fn_type(i32_ty);
        let f = module.declare_function("read_const", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);

        let ptr = f.param(0).and_then(Value::as_pointer).expect("p0");
        // A GEP is not a load — must be skipped silently.
        let gep = builder
            .ir()
            .element_addr(
                ElemGep::Flat(i32_ty.into()),
                ptr,
                i32_ty.const_bits(0, SignFill::Zeroed),
                IndexProof::Unbounded {
                    because: "a test address nothing dereferences",
                },
                "gep",
            )
            .expect("gep");
        attach_to_load_value(MdBuilder::new(&context), gep.ptr().into()).expect("no-op attach");

        let loaded = builder.ir().load(i32_ty, ptr, "v").expect("load");
        attach_to_load_value(MdBuilder::new(&context), loaded.into())
            .expect("attach invariant.load");
        builder.ir().ret(Some(loaded.into())).expect("ret");

        let ir = module.ir_text();
        assert!(
            ir.contains("!invariant.load"),
            "load must carry !invariant.load; got:\n{ir}"
        );
        module
            .verify()
            .expect("module with !invariant.load must verify");
    }
}
