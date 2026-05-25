//! `free(expr)` statement — manual heap deallocation via the libc
//! `free` FFI symbol.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::labels;
use axle_common::abi::fn_name;
use axle_hir::HirExpr;

/// `free(expr)` — emit the libc `free(ptr)` FFI call. Sema is
/// responsible for rejecting non-pointer operands.
pub(in crate::hir_codegen) fn lower_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let arg = v.expect_pointer("free")?;
    let sym = cg.abi().resolve_runtime(fn_name::FREE)?;
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(arg)
        .build(labels::LL_FREE_CALL)?;
    Ok(())
}
