//! The sized 8-aligned heap pair every concurrency allocation rides
//! — spawn args struct, composite result box, coroutine frame. One
//! declare+call helper so the three sites cannot drift; the matching
//! free is `axle_spawn_args_free` with the same size.

use axle_common::abi::symbol;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{Int, Pointer};

use crate::error::CodegenError;
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::ProgramCodegen;

/// Call `axle_spawn_args_alloc(size)` and return the raw pointer.
pub(super) fn alloc_raw_struct<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size: Int<'ctx>,
    label: &str,
) -> Result<Pointer<'ctx>, CodegenError> {
    let alloc_fn = cg.declare_runtime(symbol::SPAWN_ARGS_ALLOC)?;
    let site = cg.ir().call(alloc_fn, &CallArgs::new().and(size), label)?;
    returned::of_call(site, symbol::SPAWN_ARGS_ALLOC)
}
