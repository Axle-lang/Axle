//! Leaf-literal lowerings: `IntLiteral`, `FloatLiteral`, `BoolLiteral`,
//! `CharLiteral`, `NullLiteral`.
//!
//! Every scalar literal routes here so the dispatcher stays a pure
//! router that emits no IR itself — even the one-line bool / char / null
//! constructions, for symmetry with `lower_int` / `lower_float`.

use inkwell::values::BasicValueEnum;

use axle_hir::HirType;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// Lower an integer literal to a constant of its own type's width.
///
/// The **one** place a source literal stops being a mathematical integer and
/// becomes machine bits. It arrives carried at the width a literal may denote
/// (`i128` — no 64-bit integer holds both `i64::MIN` and `u64::MAX`) and leaves
/// as an LLVM constant of the type's width, through the kernel's
/// `const_of_kind`. The type picks the width; nothing here enumerates one.
pub(in crate::hir_codegen) fn lower_int<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: i128,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let Some(kind) = ty.int_kind() else {
        return Err(internal_err(msg::int_literal_non_integer_type(ty)));
    };
    Ok(cg.ir().const_of_kind(kind, value).into())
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
    Ok(cg.const_bool(value).as_int().into())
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
