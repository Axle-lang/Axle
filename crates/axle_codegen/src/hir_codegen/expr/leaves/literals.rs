//! Numeric-literal lowerings: `IntLiteral` and `FloatLiteral`.
//!
//! Bool / Char / Null stay inline in the dispatcher — they're
//! one-line constructions that don't benefit from a dedicated
//! helper.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use axle_hir::HirType;
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn lower_int<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: i64,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_ty = match ty {
        HirType::I8 => cg.context.i8_type(),
        HirType::I16 => cg.context.i16_type(),
        HirType::I32 => cg.context.i32_type(),
        HirType::I64 => cg.context.i64_type(),
        other => return Err(internal_err(msg::int_literal_non_integer_type(other))),
    };
    Ok(int_ty.const_int(value as u64, true).into())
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
