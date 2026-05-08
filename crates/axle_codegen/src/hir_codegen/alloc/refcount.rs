//! `RefcountInc` / `RefcountDec` lowering — increment/decrement the
//! strong count of a refcounted heap pointer via the runtime ABI.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::abi_resolver::AbiResolver;
use crate::error::CodegenError;
use crate::labels;
use axle_common::abi::fn_name;
use axle_hir::HirExpr;
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

/// `RefcountInc(e)` — emit `axle_refcount_increment(ptr)` then
/// return the pointer unchanged.
pub(in crate::hir_codegen) fn refcount_inc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let sym = AbiResolver::new(&cg.stdlib_meta).resolve_runtime(fn_name::REFCOUNT_INCREMENT)?;
    let ptr = val.into_pointer_value();
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_INC)?;
    Ok(val)
}

/// `RefcountDec(e)` — emit `axle_refcount_decrement(ptr)` then
/// return the pointer unchanged. The runtime decrements the strong
/// count; drop insertion (destructor run on reaching zero) is a
/// follow-up.
pub(in crate::hir_codegen) fn refcount_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let sym = AbiResolver::new(&cg.stdlib_meta).resolve_runtime(fn_name::REFCOUNT_DECREMENT)?;
    let i32_ty = cg.context.i32_type().as_basic_type_enum();
    let ptr = val.into_pointer_value();
    RuntimeCall::new(cg, &sym, RuntimeReturn::Basic(i32_ty))
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_DEC)?;
    Ok(val)
}
