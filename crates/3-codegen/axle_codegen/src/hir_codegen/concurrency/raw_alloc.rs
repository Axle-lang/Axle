//! The sized 8-aligned heap pair every concurrency allocation rides
//! — spawn args struct, composite result box, coroutine frame. One
//! declare+call helper so the three sites cannot drift; the matching
//! free is `axle_spawn_args_free` with the same size.

use inkwell::values::{IntValue, PointerValue};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::downcast;
use axle_common::abi::symbol;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

/// Call `axle_spawn_args_alloc(size)` and return the raw pointer.
pub(super) fn alloc_raw_struct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size: IntValue<'ctx>,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let alloc_fn = cg.declare_runtime(symbol::SPAWN_ARGS_ALLOC)?;
    let site = cg.ir().call(alloc_fn, &CallArgs::new().and(size), label)?;
    Ok(downcast::expect_ptr(
        cg.call_basic_value(site, "axle_spawn_args_alloc must return a pointer")?,
        "axle_spawn_args_alloc returns a pointer",
    )?)
}
