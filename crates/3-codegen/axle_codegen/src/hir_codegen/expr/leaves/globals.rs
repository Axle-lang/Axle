//! Top-level global-constant reads.
//!
//! A `const` / `let` global is a compile-time constant: sema stamps its
//! value as a [`HirConstValue`] on the [`HirGlobal`], and a
//! `HirExprKind::Global(id)` use materialises that constant inline here —
//! no module-level storage or load. Scalars become LLVM constants;
//! strings reuse the string-literal path (the interned bytes).
//!
//! [`HirGlobal`]: axle_hir::HirGlobal

use axle_common::IntBits;
use axle_hir::HirConstValue;

use axle_codegen_kernel::ir::Value;
use axle_codegen_kernel::widths::SignFill;

use super::{literals, string_literal, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::read;

/// Materialise the constant value of global `id` at the use site.
pub(in crate::hir_codegen) fn load_global<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: u32,
) -> Result<Value<'ctx>, CodegenError> {
    let global = read::program::global_const(cg, id)
        .ok_or_else(|| internal_err(msg::GLOBAL_ID_OUT_OF_RANGE))?;
    // The borrow runs to the program, not to `cg`, so the materialisers
    // below can take `&mut cg` (the string path needs it) while the
    // constant is still in hand — no copy of the value or its type.
    match &global.init {
        HirConstValue::Int(v) => literals::lower_int(cg, *v, &global.ty),
        HirConstValue::Float(v) => literals::lower_float(cg, *v, &global.ty),
        HirConstValue::Bool(b) => Ok(cg.const_bool(*b).as_int().into()),
        HirConstValue::Char(c) => Ok(cg
            .ir()
            .const_bits(cg.types().int(IntBits::B32), *c as u64, SignFill::Zeroed)
            .into()),
        HirConstValue::Str(sid) => string_literal::lower(cg, sid.0),
    }
}
