//! Exception-related statement lowering — `throw` and the
//! MVP `try/catch` (audit V4 §18 Phase H.6). Real propagation via
//! LLVM `invoke` / `landingpad` / `resume` is deferred to a
//! follow-up; for now the try body runs inline and the catches are
//! validated by sema but dropped at codegen — a `throw` aborts via
//! the runtime stub instead of jumping to the handler.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::HirCodegen;
use crate::error::CodegenError;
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
            return Err(CodegenError::Internal {
                message: format!(
                    "throw operand is not a pointer — got {:?}; sema should have rejected this",
                    other.get_type()
                ),
            });
        }
    };
    RuntimeCall::new(cg, symbol::THROW, RuntimeReturn::Void)
        .arg_ptr(arg)
        .build(labels::LL_THROW_CALL)?;
    cg.builder.build_unreachable()?;
    Ok(())
}

pub(super) fn try_catch_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    try_block: &axle_hir::HirBlock,
    _catches: &[axle_hir::HirCatchClause],
) -> Result<(), CodegenError> {
    super::stmt::lower_block(cg, try_block)?;
    Ok(())
}
