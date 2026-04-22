//! Stubs for HIR variants whose runtime lowering is deferred.
//!
//! Grouping all `CodegenError::Unsupported` returns in one file keeps
//! the feature boundary explicit — each function listed here is a
//! known TODO, not a silent placeholder. Audit v5 Phase F / B-03.

use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{HirExpr, HirType};
use inkwell::values::BasicValueEnum;

/// `a..b` / `a..=b` — B-03 fix. Previously produced a silent `i8 0`
/// placeholder, which compiled to a no-op iteration. Now surfaces
/// as `Unsupported` until `Range<T>` is backed by a stdlib struct
/// and the `InternalRole::RangeExclusive` / `RangeInclusive` paths
/// are wired up.
pub(super) fn range_binary<'ctx, 'hir>(
    _cg: &mut HirCodegen<'ctx, 'hir>,
    _lo: &HirExpr,
    _hi: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "range expression — Range<T> stdlib lowering not yet implemented".into(),
    })
}

/// `spawn e` — concurrency lowering deferred (audit V3 Phase 9).
pub(super) fn spawn<'ctx, 'hir>(
    _cg: &mut HirCodegen<'ctx, 'hir>,
    _inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "spawn — concurrency lowering not yet implemented (Phase 11)".into(),
    })
}

/// `async { block }` — async blocks not yet lowered.
pub(super) fn async_block<'ctx, 'hir>(
    _cg: &mut HirCodegen<'ctx, 'hir>,
    _block: &axle_hir::HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "async block — concurrency lowering not yet implemented (Phase 11)".into(),
    })
}

/// `future.await` — await not yet lowered.
pub(super) fn await_expr<'ctx, 'hir>(
    _cg: &mut HirCodegen<'ctx, 'hir>,
    _future: &HirExpr,
    _timeout: Option<&HirExpr>,
    _result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "await — concurrency lowering not yet implemented (Phase 11)".into(),
    })
}

/// `x is T` — RTTI not yet implemented. Returns `Unsupported` so
/// callers cannot silently depend on a wrong `false` result.
pub(super) fn type_check<'ctx, 'hir>(
    _cg: &HirCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "is-check (RTTI) — vtable lowering not yet implemented".into(),
    })
}

/// `LambdaId` — real lambda lowering walks `HirProgram.lambdas[id]`
/// and emits an LLVM function plus a closure struct.
pub(super) fn lambda<'ctx, 'hir>(
    _cg: &HirCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "lambda — closure lowering not yet implemented".into(),
    })
}
