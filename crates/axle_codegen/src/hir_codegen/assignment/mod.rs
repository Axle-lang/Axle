//! Assignment family: `=`, compound (`+=`, …), inc/dec, AddrOf, Deref.
//!
//! Every `HirLValue` variant produces an LLVM pointer. `Field`
//! emits a struct-GEP against the user-type layout registered in
//! `type_mapper.user_type`; `Index` emits an array-or-pointer GEP
//! matching the rvalue path in `mem::index`.
//!
//! Split into focused sub-modules — see `lvalue.rs` for the
//! `HirLValue` → `PointerValue` resolver, `assign.rs` for `=` and
//! compound assignment (with their shared cache-refresh + arith
//! helpers), `inc_dec.rs` for the increment / decrement special
//! case. `addr_of` and `deref` stay here in `mod.rs` — they're
//! sibling memory ops that don't really belong in their own files
//! (`addr_of` is ~40 L, `deref` is ~10 L).

mod assign;
mod inc_dec;
mod lvalue;

pub(super) use assign::{assign, compound};
pub(super) use inc_dec::inc_dec;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::labels;
use axle_codegen_kernel::expect_ptr;
use axle_hir::{HirExpr, HirType};
use inkwell::values::BasicValueEnum;

pub(super) fn addr_of<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Anyone holding the resulting pointer can subsequently write
    // through it, invalidating any value the load cache had recorded
    // for the same local. Drop the whole cache rather than guess
    // who took which address.
    cg.clear_local_load_cache();
    // Only locals / params have a stable address today. `as_alloca`
    // fails loudly on `Direct` slots — taking the address of a
    // binding sema marked immutable is a bug that should surface
    // here rather than silently materialise an alloca.
    use axle_hir::HirExprKind;
    match &operand.kind {
        HirExprKind::Local(id) => cg
            .resolve_local(*id, ctx_hint::ADDR_OF)?
            .as_alloca()
            .map(|p| p.into()),
        HirExprKind::Param(id) => cg
            .resolve_param(*id, ctx_hint::ADDR_OF)?
            .as_alloca()
            .map(|p| p.into()),
        _ => {
            // Fallback: evaluate the expression into a fresh alloca
            // and return its address. Not ideal semantically (no
            // stable identity across re-evaluations), but good enough
            // for `&literal` style constructs.
            let v = cg.lower_expr(operand)?;
            let ty = cg.mcg.type_mapper.map(&operand.ty)?;
            let tmp = cg.entry_alloca_init(ty, v, labels::LL_ADDROF_TMP)?;
            Ok(tmp.into())
        }
    }
}

pub(super) fn deref<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = cg.lower_expr(operand)?;
    // sema's `pointer_ops::dereference` gate guarantees a `*p` operand is
    // a pointer; a non-pointer value here is sema↔codegen drift, surfaced
    // as a typed error rather than inkwell's `into_pointer_value()` panic.
    if !v.is_pointer_value() {
        return Err(internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER));
    }
    let ptr = expect_ptr(v, "deref operand is a pointer")?;
    let ty = cg.mcg.type_mapper.map(result_ty)?;
    cg.ir().load(ty, ptr, labels::LL_DEREF).map_err(Into::into)
}

#[cfg(test)]
mod tests;
