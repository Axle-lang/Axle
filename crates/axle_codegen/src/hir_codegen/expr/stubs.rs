//! Internal-error stubs for HIR variants whose runtime lowering is
//! deferred.
//!
//! Sema's `checks::unsupported_features` rejects `Lambda` (E0700) and
//! `AsyncBlock` (E0701) with a span before codegen runs. The stubs
//! here only fire when the check was bypassed (test fixture that
//! builds HIR directly, or a sema regression). They surface as
//! `internal_err` rather than `Unsupported` because in a sema-clean
//! compilation they're unreachable. Audit
//! `AXLE_HIR_AUDIT_REPORT.md` §4.6.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use inkwell::values::BasicValueEnum;

/// `async { block }` — sema rejects with E0701 before codegen runs.
pub(in crate::hir_codegen) fn async_block<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _block: &axle_hir::HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(internal_err(msg::ASYNC_BLOCK_LEAKED_PAST_SEMA))
}

/// `LambdaId` — sema rejects with E0700 before codegen runs.
pub(in crate::hir_codegen) fn lambda<'ctx, 'hir>(
    _cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(internal_err(msg::LAMBDA_LEAKED_PAST_SEMA))
}
