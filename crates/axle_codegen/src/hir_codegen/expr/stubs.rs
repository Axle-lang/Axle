//! Stubs for HIR variants whose runtime lowering is deferred.
//!
//! Grouping all `CodegenError::Unsupported` returns in one file keeps
//! the feature boundary explicit — each function listed here is a
//! known TODO, not a silent placeholder.

use super::ProgramCodegen;
use crate::error::{unsupported, CodegenError};
use inkwell::values::BasicValueEnum;

// ── Feature descriptions — centralised so renaming or rewording
// a message happens in one place and tests that pattern-match on
// the diagnostic text stay in sync.

const FEATURE_ASYNC_BLOCK: &str =
    "async block — closure conversion for async bodies not yet implemented";
const FEATURE_LAMBDA: &str = "lambda — closure lowering not yet implemented";

/// `async { block }` — async blocks not yet lowered. The thread-based
/// `spawn`/`await` MVP (see `concurrency.rs`) supports spawn on a
/// named function only; `async { ... }` would require closure
/// conversion to lift the block body into its own function. Kept
/// `Unsupported` until that work lands.
pub(in crate::hir_codegen) fn async_block<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _block: &axle_hir::HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(FEATURE_ASYNC_BLOCK))
}

/// `LambdaId` — real lambda lowering walks `HirProgram.lambdas[id]`
/// and emits an LLVM function plus a closure struct.
pub(in crate::hir_codegen) fn lambda<'ctx, 'hir>(
    _cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(FEATURE_LAMBDA))
}
