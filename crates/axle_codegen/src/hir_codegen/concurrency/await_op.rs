//! `await future` lowering — call `axle_await_i64` on the handle
//! and narrow the resulting `i64` back to the expression's HIR
//! type.
//!
//! Named `await_op` rather than `await` because the latter is a
//! reserved keyword in Rust 2018+ and can't be used as an
//! unescaped module path.

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicType;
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
        // Composite results were boxed by the thunk via
        // `axle_raw_alloc`. Mirror that: inttoptr to a struct
        // pointer, load the value, free the box. The user-visible
        // semantic is "the box exists exactly long enough for the
        // await to copy out" — same lifetime contract as the spawn
        // args struct.
        HirType::Tuple(_) | HirType::User(_) | HirType::Array { .. } => {
            unbox_composite_result(cg, raw, target_ty)
        }
        other => Err(unsupported(msg::await_cannot_produce(other))),
    }
}

/// Inverse of `super::thunk::box_composite_result`. Cast the i64
/// handle to a struct pointer, load the value, free the heap box
/// (paired by size with the matching `axle_raw_alloc`), and return
/// the SSA value.
fn unbox_composite_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    raw: IntValue<'ctx>,
    target_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let i64_ty = cg.context.i64_type();
    let llvm_ty = cg.mcg.type_mapper.map(target_ty)?;
    let size_const = llvm_ty.size_of().ok_or_else(|| {
        internal_err("await composite result has no computable size_of")
    })?;
    let box_ptr = cg.mcg.builder.build_int_to_ptr(
        raw,
        ptr_ty,
        labels::LL_AWAIT_I64_TO_PTR,
    )?;
    let value = cg
        .mcg
        .builder
        .build_load(llvm_ty, box_ptr, labels::LL_AWAIT_BOX_LOAD)?;
    let free_fn_ty = cg
        .context
        .void_type()
        .fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let free_fn = cg.declare_runtime_fn(symbol::RAW_FREE, free_fn_ty);
    cg.mcg.builder.build_call(
        free_fn,
        &[box_ptr.into(), size_const.into()],
        labels::LL_AWAIT_BOX_FREE,
    )?;
    Ok(value)
}
