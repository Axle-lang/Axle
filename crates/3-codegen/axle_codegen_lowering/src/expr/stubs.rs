//! Internal-error stubs for HIR variants that have no runtime lowering.
//!
//! Sema's `checks::unsupported_features` rejects `AsyncBlock` (E0701) with a
//! span before codegen runs. The stub here only fires when the check was
//! bypassed (test fixture that builds HIR directly, or a sema regression). It
//! surfaces as `internal_err` rather than `Unsupported` because in a sema-clean
//! compilation it is unreachable.

use axle_codegen_llvm_kernel::ir::Value;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// `async { block }` — sema rejects with E0701 before codegen runs.
pub(crate) fn async_block<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _block: &axle_hir::stmt::HirBlock,
) -> Result<Value<'ctx>, CodegenError> {
    Err(internal_err(msg::ASYNC_BLOCK_LEAKED_PAST_SEMA))
}
