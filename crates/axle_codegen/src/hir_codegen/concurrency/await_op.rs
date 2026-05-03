//! `await future` lowering — call `axle_await_i64` on the handle
//! and narrow the resulting `i64` back to the expression's HIR
//! type.
//!
//! Named `await_op` rather than `await` because the latter is a
//! reserved keyword in Rust 2018+ and can't be used as an
//! unescaped module path.

use super::super::ProgramCodegen;
use crate::error::{msg, unsupported, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirExpr, HirType};
use inkwell::values::{BasicValueEnum, IntValue};
use inkwell::AddressSpace;

pub(in crate::hir_codegen) fn await_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fut: &HirExpr,
    timeout: Option<&HirExpr>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if timeout.is_some() {
        return Err(unsupported(msg::await_timeout_unsupported()));
    }
    let handle = cg.lower_expr(fut)?;
    let handle_i64 = handle.into_int_value();

    let i64_ty = cg.context.i64_type();
    let await_fn_ty = i64_ty.fn_type(&[i64_ty.into()], false);
    let await_fn = cg.declare_runtime_fn(symbol::AWAIT_I64, await_fn_ty);

    let site = cg
        .mcg
        .builder
        .build_call(await_fn, &[handle_i64.into()], labels::LL_AWAIT_CALL)?;
    let raw_i64 = cg
        .call_basic_value(site, "axle_await_i64 must return an i64")?
        .into_int_value();

    narrow_i64_to_hir_type(cg, raw_i64, result_ty)
}

/// Convert the `i64` returned by `axle_await_i64` into a value of
/// `target_ty`. Inverse of `super::thunk::widen_value_to_i64`.
fn narrow_i64_to_hir_type<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    raw: IntValue<'ctx>,
    target_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();

    match target_ty {
        HirType::Unit => Ok(i64_ty.const_zero().into()),
        HirType::Bool => Ok(cg
            .mcg
            .builder
            .build_int_truncate(raw, cg.context.bool_type(), labels::LL_AWAIT_TRUNC_BOOL)?
            .into()),
        HirType::I8 => Ok(cg
            .mcg
            .builder
            .build_int_truncate(raw, cg.context.i8_type(), labels::LL_AWAIT_TRUNC_I8)?
            .into()),
        HirType::I16 => Ok(cg
            .mcg
            .builder
            .build_int_truncate(raw, cg.context.i16_type(), labels::LL_AWAIT_TRUNC_I16)?
            .into()),
        HirType::I32 => Ok(cg
            .mcg
            .builder
            .build_int_truncate(raw, cg.context.i32_type(), labels::LL_AWAIT_TRUNC_I32)?
            .into()),
        HirType::I64 => Ok(raw.into()),
        HirType::F32 => {
            let f64v = cg
                .mcg
                .builder
                .build_bit_cast(raw, cg.context.f64_type(), labels::LL_AWAIT_F64_BITS)?
                .into_float_value();
            let f32v = cg.mcg.builder.build_float_trunc(
                f64v,
                cg.context.f32_type(),
                labels::LL_AWAIT_F64_TO_F32,
            )?;
            Ok(f32v.into())
        }
        HirType::F64 => Ok(cg.mcg.builder.build_bit_cast(
            raw,
            cg.context.f64_type(),
            labels::LL_AWAIT_F64_BITS,
        )?),
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::ArenaRef(..)
        | HirType::Borrow(_)
        | HirType::String => Ok(cg
            .mcg
            .builder
            .build_int_to_ptr(
                raw,
                cg.context.ptr_type(AddressSpace::default()),
                labels::LL_AWAIT_I64_TO_PTR,
            )?
            .into()),
        other => Err(unsupported(msg::await_cannot_produce(other))),
    }
}
