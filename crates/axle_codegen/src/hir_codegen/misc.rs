//! Placeholder lowerings for HIR variants that need runtime
//! support (strings, concurrency, RTTI, lambdas, exceptions).
//!
//! Each of these compiles to a semantically-vapid but
//! LLVM-verifies-clean value so the rest of the dispatcher
//! stays exhaustive. The real lowering needs the runtime
//! library linked in — that's a dedicated phase after the
//! scaffolding is done.

use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{HirExpr, HirType};
use inkwell::values::BasicValueEnum;

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

/// `RefcountInc(e)` / `RefcountDec(e)` — compiler-inserted
/// reference-counting glue. We evaluate the inner expression for
/// its side effects and pass its value through unchanged; the
/// actual refcount manipulation is a call to the runtime that
/// lands later.
pub(super) fn refcount_passthrough<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    super::expr::lower(cg, inner)
}

/// `a..b` / `a..=b` — today returns `i8 0` (Unit placeholder).
/// Once `Range<T>` is backed by a stdlib struct, this will lower
/// to an alloca + field stores.
pub(super) fn range_binary<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    lo: &HirExpr,
    hi: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Evaluate both endpoints for side effects.
    let _ = super::expr::lower(cg, lo)?;
    let _ = super::expr::lower(cg, hi)?;
    Ok(cg.context.i8_type().const_zero().into())
}

/// `"a" + "b"` / interpolation — today returns a null pointer so
/// the surrounding string-typed slot is well-formed. Once the
/// runtime's `axle_string_concat` is linked this becomes a
/// `build_call`.
pub(super) fn string_concat<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    parts: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    for p in parts {
        let _ = super::expr::lower(cg, p)?;
    }
    Ok(cg
        .context
        .ptr_type(inkwell::AddressSpace::default())
        .const_null()
        .into())
}

/// `spawn e` / `async { block }` / `future.await` — placeholder
/// returning a zero pointer (the future's opaque handle). Real
/// scheduler hookup comes with runtime linking.
pub(super) fn spawn<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let _ = super::expr::lower(cg, inner)?;
    Ok(cg
        .context
        .ptr_type(inkwell::AddressSpace::default())
        .const_null()
        .into())
}

pub(super) fn async_block<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    block: &axle_hir::HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    super::stmt::lower_block(cg, block)?;
    Ok(cg
        .context
        .ptr_type(inkwell::AddressSpace::default())
        .const_null()
        .into())
}

pub(super) fn await_expr<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    future: &HirExpr,
    timeout: Option<&HirExpr>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let _ = super::expr::lower(cg, future)?;
    if let Some(t) = timeout {
        let _ = super::expr::lower(cg, t)?;
    }
    // Return a zero-of-result-type.
    let ty = cg.type_mapper.map(result_ty)?;
    Ok(match ty {
        inkwell::types::BasicTypeEnum::IntType(it) => it.const_zero().into(),
        inkwell::types::BasicTypeEnum::FloatType(ft) => ft.const_zero().into(),
        inkwell::types::BasicTypeEnum::PointerType(pt) => pt.const_null().into(),
        inkwell::types::BasicTypeEnum::ArrayType(at) => at.const_zero().into(),
        inkwell::types::BasicTypeEnum::StructType(st) => st.const_zero().into(),
        inkwell::types::BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
    })
}

/// `x is T` — placeholder returns `i1 false`. Real RTTI comes when
/// class vtables land.
pub(super) fn type_check<'ctx>(
    cg: &HirCodegen<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg.context.bool_type().const_int(0, false).into())
}

/// `match value { ... }` — placeholder: lower `value` for side
/// effects and return a zero of the result type. Real match dispatch
/// lands with enum variant lowering.
pub(super) fn match_expr<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    scrutinee: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let _ = super::expr::lower(cg, scrutinee)?;
    let ty = cg.type_mapper.map(result_ty)?;
    Ok(match ty {
        inkwell::types::BasicTypeEnum::IntType(it) => it.const_zero().into(),
        inkwell::types::BasicTypeEnum::FloatType(ft) => ft.const_zero().into(),
        inkwell::types::BasicTypeEnum::PointerType(pt) => pt.const_null().into(),
        inkwell::types::BasicTypeEnum::ArrayType(at) => at.const_zero().into(),
        inkwell::types::BasicTypeEnum::StructType(st) => st.const_zero().into(),
        inkwell::types::BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
    })
}

/// `Lambda(LambdaId)` — placeholder: return a null pointer.
/// Real lambda lowering walks `HirProgram.lambdas[id]` and emits
/// an LLVM function plus a closure struct.
pub(super) fn lambda<'ctx>(
    cg: &HirCodegen<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg
        .context
        .ptr_type(inkwell::AddressSpace::default())
        .const_null()
        .into())
}

/// `free(expr)` statement — lower the expression for side effects;
/// the real `free(ptr)` runtime call will plug in when that FFI is
/// reachable from hir_codegen.
pub(super) fn free_stmt<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let _ = super::expr::lower(cg, operand)?;
    Ok(())
}

/// `throw expr` — MVP: lower the expression then emit `unreachable`
/// so the function is well-formed. The real unwind is a runtime
/// call.
pub(super) fn throw_stmt<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    value: &HirExpr,
) -> Result<(), CodegenError> {
    let _ = super::expr::lower(cg, value)?;
    cg.builder
        .build_unreachable()
        .map_err(llvm_err)?;
    Ok(())
}
