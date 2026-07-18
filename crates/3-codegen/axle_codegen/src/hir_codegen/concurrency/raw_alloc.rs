//! The sized 8-aligned heap pair every concurrency allocation rides
//! — spawn args struct, composite result box, coroutine frame. One
//! declare+call helper so the three sites cannot drift; the matching
//! free is `axle_spawn_args_free` with the same size.

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use axle_codegen_kernel::expect_ptr;
use axle_common::abi::symbol;
use inkwell::values::{IntValue, PointerValue};
use inkwell::AddressSpace;

/// Call `axle_spawn_args_alloc(size)` and return the raw pointer.
pub(super) fn alloc_raw_struct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size: IntValue<'ctx>,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let alloc_fn_ty = ptr_ty.fn_type(&[i64_ty.into()], false);
    let alloc_fn = cg.declare_runtime_fn(symbol::SPAWN_ARGS_ALLOC, alloc_fn_ty)?;
    let site = cg.ir().call(alloc_fn, &[size.into()], label)?;
    Ok(expect_ptr(
        cg.call_basic_value(site, "axle_spawn_args_alloc must return a pointer")?,
        "axle_spawn_args_alloc returns a pointer",
    )?)
}
