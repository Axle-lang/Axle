//! Leaf-literal lowerings: `IntLiteral`, `FloatLiteral`, `BoolLiteral`,
//! `CharLiteral`, `NullLiteral`.
//!
//! Every scalar literal routes here so the dispatcher emits no IR itself, even
//! for the one-line bool / char / null constants.

use axle_common::IntBits;
use axle_hir::HirType;

use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::types::FloatBits;
use axle_codegen_llvm_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// Lowers an integer literal to a constant of its own type's width.
///
/// The **one** place a source literal stops being a mathematical integer and
/// becomes machine bits. It arrives as an `i128` (no 64-bit integer holds both
/// `i64::MIN` and `u64::MAX`) and leaves as an LLVM constant of the type's
/// width through the kernel's `const_of_kind`; the type picks the width.
pub(in crate::hir_codegen) fn lower_int<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: i128,
    ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let Some(kind) = ty.int_kind() else {
        return Err(internal_err(msg::int_literal_non_integer_type(ty)));
    };
    Ok(cg.ir().const_of_kind(kind, value).into())
}

/// Lowers a float literal to an `f32` or `f64` constant by its type.
pub(in crate::hir_codegen) fn lower_float<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: f64,
    ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let float_ty = match ty {
        HirType::F32 => cg.types().float(FloatBits::B32),
        HirType::F64 => cg.types().float(FloatBits::B64),
        other => return Err(internal_err(msg::float_literal_non_float_type(other))),
    };
    Ok(float_ty.const_value(value).into())
}

/// `BoolLiteral` → an `i1` constant (0 / 1).
pub(in crate::hir_codegen) fn lower_bool<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: bool,
) -> Result<Value<'ctx>, CodegenError> {
    Ok(cg.const_bool(value).into())
}

/// `CharLiteral` → an `i32` constant (Axle `char` is a Unicode scalar).
pub(in crate::hir_codegen) fn lower_char<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: char,
) -> Result<Value<'ctx>, CodegenError> {
    Ok(cg
        .ir()
        .const_bits(cg.types().int(IntBits::B32), value as u64, SignFill::Zeroed)
        .into())
}

/// `NullLiteral` → a null opaque pointer.
pub(in crate::hir_codegen) fn lower_null<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<Value<'ctx>, CodegenError> {
    Ok(cg.ir().const_null().into())
}
