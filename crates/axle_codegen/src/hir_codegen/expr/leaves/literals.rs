//! Leaf-literal lowerings: `IntLiteral`, `FloatLiteral`, `BoolLiteral`,
//! `CharLiteral`, `NullLiteral`.
//!
//! Every scalar literal routes here so the dispatcher stays a pure
//! router that emits no IR itself — even the one-line bool / char / null
//! constructions, for symmetry with `lower_int` / `lower_float`.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use axle_hir::HirType;
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn lower_int<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: i64,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let konst = match ty {
        HirType::I8 => cg.ir().const_i8(value),
        HirType::I16 => cg.ir().const_i16(value),
        HirType::I32 => cg.ir().const_i32(value),
        HirType::I64 => cg.ir().const_i64(value),
        other => return Err(internal_err(msg::int_literal_non_integer_type(other))),
    };
    Ok(konst.into())
}

pub(in crate::hir_codegen) fn lower_float<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: f64,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let float_ty = match ty {
        HirType::F32 => cg.context.f32_type(),
        HirType::F64 => cg.context.f64_type(),
        other => return Err(internal_err(msg::float_literal_non_float_type(other))),
    };
    Ok(float_ty.const_float(value).into())
}

/// `BoolLiteral` → an `i1` constant (0 / 1).
pub(in crate::hir_codegen) fn lower_bool<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg.const_bool(value).into())
}

/// `CharLiteral` → an `i32` constant (Axle `char` is a Unicode scalar).
pub(in crate::hir_codegen) fn lower_char<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: char,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg
        .ir()
        .const_int_of(cg.context.i32_type(), value as u64, false)
        .into())
}

/// `NullLiteral` → a null opaque pointer.
pub(in crate::hir_codegen) fn lower_null<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg.ir().const_null().into())
}
