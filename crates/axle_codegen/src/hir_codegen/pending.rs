//! Stubs for HIR variants whose runtime lowering is deferred.
//!
//! Grouping all `CodegenError::Unsupported` returns in one file keeps
//! the feature boundary explicit — each function listed here is a
//! known TODO, not a silent placeholder.

use super::ProgramCodegen;
use crate::error::{unsupported, CodegenError};
use axle_hir::HirExpr;
use inkwell::values::BasicValueEnum;

// ── Feature descriptions — centralised so renaming or rewording
// a message happens in one place and tests that pattern-match on
// the diagnostic text stay in sync.

const FEATURE_RANGE: &str = "range expression — Range<T> stdlib lowering not yet implemented";
const FEATURE_ASYNC_BLOCK: &str =
    "async block — closure conversion for async bodies not yet implemented";
const FEATURE_IS_CHECK: &str = "is-check (RTTI) — vtable lowering not yet implemented";
const FEATURE_LAMBDA: &str = "lambda — closure lowering not yet implemented";

/// `a..b` / `a..=b` — surfaces as `Unsupported` until `Range<T>`
/// is backed by a stdlib struct and the `InternalRole::RangeExclusive`
/// / `RangeInclusive` paths are wired up.
pub(super) fn range_binary<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _lo: &HirExpr,
    _hi: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(FEATURE_RANGE))
}

/// `async { block }` — async blocks not yet lowered. The thread-based
/// `spawn`/`await` MVP (see `concurrency.rs`) supports spawn on a
/// named function only; `async { ... }` would require closure
/// conversion to lift the block body into its own function. Kept
/// `Unsupported` until that work lands.
pub(super) fn async_block<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _block: &axle_hir::HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(FEATURE_ASYNC_BLOCK))
}

/// `x is T` — RTTI not yet implemented. Returns `Unsupported` so
/// callers cannot silently depend on a wrong `false` result.
pub(super) fn type_check<'ctx, 'hir>(
    _cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(FEATURE_IS_CHECK))
}

/// `LambdaId` — real lambda lowering walks `HirProgram.lambdas[id]`
/// and emits an LLVM function plus a closure struct.
pub(super) fn lambda<'ctx, 'hir>(
    _cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(FEATURE_LAMBDA))
}
