//! Internal-error stubs for HIR variants that have no runtime lowering.
//!
//! Sema's `checks::unsupported_features` rejects a capturing `Lambda` (E0700) and
//! `AsyncBlock` (E0701) with a span before codegen runs. The stubs
//! here only fire when the check was bypassed (test fixture that
//! builds HIR directly, or a sema regression). They surface as
//! `internal_err` rather than `Unsupported` because in a sema-clean
//! compilation they're unreachable.

use axle_codegen_llvm_kernel::ir::Value;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// `async { block }` — sema rejects with E0701 before codegen runs.
pub(in crate::hir_codegen) fn async_block<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _block: &axle_hir::HirBlock,
) -> Result<Value<'ctx>, CodegenError> {
    Err(internal_err(msg::ASYNC_BLOCK_LEAKED_PAST_SEMA))
}

/// A capturing `LambdaId` — sema rejects with E0700 before codegen runs.
pub(in crate::hir_codegen) fn lambda<'ctx, 'hir>(
    _cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<Value<'ctx>, CodegenError> {
    Err(internal_err(msg::LAMBDA_LEAKED_PAST_SEMA))
}
