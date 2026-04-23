//! Exception-related statement lowering — `throw` and `try/catch`.
//!
//! The real `invoke` / `landingpad` / `resume` story is Phase F
//! material (audit V4 §18 Phase H.6). Until it lands:
//!
//! - `throw` lowers to a direct call to the `__axle_throw` runtime
//!   stub followed by an `unreachable` terminator. The stub aborts
//!   the process; no stack unwinding happens.
//! - `try/catch` lowers the try body inline and drops the catch
//!   handlers (BUG-CG-07). The sample
//!   `tests/samples/compile_pass/control_flow/try_catch_basic.axle`
//!   documents this contract explicitly — it expects the try body
//!   to run to completion when nothing throws. Real handler
//!   dispatch ships with Phase F.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::HirCodegen;
use crate::error::{internal_err, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::HirExpr;

pub(super) fn throw_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    value: &HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(value)?;
    let arg = match v {
        inkwell::values::BasicValueEnum::PointerValue(p) => p,
        other => {
            return Err(internal_err(format!(
                "throw operand is not a pointer — got {:?}; sema should have rejected this",
                other.get_type()
            )));
        }
    };
    RuntimeCall::new(cg, symbol::THROW, RuntimeReturn::Void)
        .arg_ptr(arg)
        .build(labels::LL_THROW_CALL)?;
    cg.builder.build_unreachable()?;
    Ok(())
}

/// Audit E6 / BUG-CG-07. The handlers list is intentionally dropped
/// here — real dispatch via LLVM `invoke` / `landingpad` is a Phase F
/// chantier. Until then the try body is inlined: a non-throwing
/// execution runs to completion (the common path, exercised by
/// `tests/samples/compile_pass/control_flow/try_catch_basic.axle`),
/// and any throw bypasses the stub and aborts via `__axle_throw`.
pub(super) fn try_catch_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    try_block: &axle_hir::HirBlock,
    _catches: &[axle_hir::HirCatchClause],
) -> Result<(), CodegenError> {
    super::stmt::lower_block(cg, try_block)
}
