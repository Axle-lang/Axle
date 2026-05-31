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
///
/// A dynamic array (`T[]`, `HirType::Array { size: Dynamic, .. }`)
/// carries the `[ capacity | length ]` header written by
/// `malloc<T>(n)`, so the address libc must release is the header
/// base, not the user-visible element-0 pointer. Every other freeable
/// operand (`HeapOwned<T>`, raw `ptr<T>`, …) has no such prefix and is
/// freed as-is.
pub(in crate::hir_codegen) fn lower_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let arg = v.expect_pointer("free")?;
    let arg = if operand.ty.is_dynamic_array() {
        crate::hir_codegen::mem::dynamic_array_alloc_base(cg, arg)?
    } else {
        arg
    };
    let sym = cg.abi().resolve_runtime(fn_name::FREE)?;
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(arg)
        .build(labels::LL_FREE_CALL)?;
    Ok(())
}
