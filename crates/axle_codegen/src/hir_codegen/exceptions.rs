//! Exception-related statement lowering — `throw` and `try/catch`.
//!
//! Real `invoke` / `landingpad` / `resume` dispatch is still
//! pending. Current behaviour:
//!
//! - `throw` lowers to a direct call to the `__axle_throw` runtime
//!   stub followed by an `unreachable` terminator. The stub aborts
//!   the process; no stack unwinding happens.
//! - `try/catch` lowers the try body inline and drops the catch
//!   handlers. The sample
//!   `tests/samples/compile_pass/control_flow/try_catch_basic.axle`
//!   documents this contract — the try body must run to completion
//!   when nothing throws.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::HirExpr;

pub(super) fn throw_stmt<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: &HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(value)?;
    let arg = match v {
        inkwell::values::BasicValueEnum::PointerValue(p) => p,
        other => {
            return Err(internal_err(msg::throw_operand_not_pointer(
                other.get_type(),
            )));
        }
    };
    RuntimeCall::new(cg, symbol::THROW, RuntimeReturn::Void)
        .arg_ptr(arg)
        .build(labels::LL_THROW_CALL)?;
    cg.builder.build_unreachable()?;
    Ok(())
}

/// Handlers are intentionally dropped here — real dispatch via
/// LLVM `invoke` / `landingpad` is pending. Non-throwing execution
/// runs to completion (the common path, exercised by
/// `tests/samples/compile_pass/control_flow/try_catch_basic.axle`);
/// any throw bypasses the stub and aborts via `__axle_throw`.
pub(super) fn try_catch_stmt<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    try_block: &axle_hir::HirBlock,
    _catches: &[axle_hir::HirCatchClause],
) -> Result<(), CodegenError> {
    super::stmt::lower_block(cg, try_block)
}
