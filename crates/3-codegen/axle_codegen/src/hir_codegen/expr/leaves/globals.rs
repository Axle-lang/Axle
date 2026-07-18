//! Top-level global-constant reads.
//!
//! A `const` / `let` global is a compile-time constant: sema stamps its
//! value as a [`HirConstValue`] on the [`HirGlobal`], and a
//! `HirExprKind::Global(id)` use materialises that constant inline here —
//! no module-level storage or load. Scalars become LLVM constants;
//! strings reuse the string-literal path (the interned bytes).
//!
//! [`HirGlobal`]: axle_hir::HirGlobal

use super::{literals, string_literal, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use axle_hir::HirConstValue;
use inkwell::values::BasicValueEnum;

/// Materialise the constant value of global `id` at the use site.
pub(in crate::hir_codegen) fn load_global<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: u32,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let global = cg
        .hir
        .globals
        .get(id as usize)
        .ok_or_else(|| internal_err(msg::GLOBAL_ID_OUT_OF_RANGE))?;
    // Copy the value and type out so the immutable `cg.hir` borrow ends
    // before the materialisers (the string path needs `&mut cg`).
    let init = global.init.clone();
    let ty = global.ty.clone();
    match init {
        HirConstValue::Int(v) => literals::lower_int(cg, v, &ty),
        HirConstValue::Float(v) => literals::lower_float(cg, v, &ty),
        HirConstValue::Bool(b) => Ok(cg.const_bool(b).into()),
        HirConstValue::Char(c) => Ok(cg
            .ir()
            .const_int_of(cg.context.i32_type(), c as u64, false)
            .into()),
        HirConstValue::Str(sid) => string_literal::lower(cg, sid.0),
    }
}
