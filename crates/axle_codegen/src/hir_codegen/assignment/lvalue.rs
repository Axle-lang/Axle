//! Resolve a `HirLValue` to its backing LLVM pointer.
//!
//! Shared by every write path in the assignment family (`assign`,
//! `compound`, `inc_dec`, `addr_of`) and by the read-side index
//! reuse: `assign`'s `Index` lvalue funnels through the same
//! `compute_index_gep` the read path uses, so a future change to
//! the GEP shape can't drift between read and write.

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirLValue};
use inkwell::values::PointerValue;

/// Resolve a `HirLValue` to its backing LLVM pointer.
///
/// `Local` / `Param` go through `LocalSlot::as_alloca` /
/// `ParamSlot::as_alloca`, which fail loudly if the slot is
/// `Direct` — sema's `param_analysis` and `for_of_range` should
/// route mutable / address-taken bindings through `Alloca` so a
/// write site here is unreachable on `Direct`.
pub(in crate::hir_codegen) fn lvalue_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lv: &HirLValue,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match lv {
        HirLValue::Local(id) => cg
            .state
            .locals
            .get(&id.0)
            .ok_or_else(|| internal_err(msg::local_not_bound("lvalue", id.0)))?
            .as_alloca(),
        HirLValue::Param(id) => cg
            .state
            .params
            .get(&id.0)
            .ok_or_else(|| internal_err(msg::param_not_bound("lvalue", id.0)))?
            .as_alloca(),
        HirLValue::Deref(expr) => {
            let v = cg.lower_expr(expr)?;
            Ok(v.into_pointer_value())
        }
        HirLValue::Field {
            receiver,
            index,
            origin,
        } => field_lvalue_ptr(cg, receiver, *index, origin.0),
        HirLValue::Index { receiver, idx } => index_lvalue_ptr(cg, receiver, idx),
        HirLValue::Error => Err(internal_err(
            "HirLValue::Error reached codegen — sema should have stopped compilation",
        )),
    }
}

/// GEP that addresses `receiver.field_{index}` as a writable
/// pointer. Mirrors the read-side pattern in `super::super::mem::field`
/// but stops at the GEP — the caller stores into the returned
/// pointer.
///
/// If the receiver is already a `PointerValue` (the common case
/// for class instances via `HirType::HeapOwned`), we GEP directly.
/// Otherwise we spill the by-value struct into a fresh alloca so
/// the GEP has a valid base pointer. The alloca write is
/// discarded at end of function, which mirrors the semantics of
/// mutating a non-reference struct literal: the write compiles
/// but has no observable effect. That's consistent with how the
/// legacy codegen treats the same pattern.
fn field_lvalue_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: u32,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let st =
        cg.mcg.type_mapper.user_type(origin).ok_or_else(|| {
            internal_err(msg::struct_layout_missing(axle_hir::TypeId::new(origin)))
        })?;
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_LV_RECV_TMP)?;
    // Route through the per-block GEP CSE cache: a read of `obj.x`
    // followed by `obj.x = …` (or vice versa) inside the same block
    // can share the field GEP — the cache is keyed on `(recv_ptr,
    // field_index, struct_ty)` only, ignoring the cosmetic label.
    use inkwell::types::AsTypeRef;
    use inkwell::values::AsValueRef;
    let key = super::super::ctx::GepCacheKey {
        base: recv_ptr.as_value_ref() as usize,
        index: index as usize,
        elem_ty: st.as_type_ref() as usize,
        two_index: false,
        struct_field: true,
    };
    if let Some(cached) = cg.cached_gep(key) {
        return Ok(cached);
    }
    let gep =
        cg.mcg
            .builder
            .build_struct_gep(st, recv_ptr, index, &labels::ll_field_lvalue_gep(index))?;
    cg.record_gep(key, gep);
    Ok(gep)
}

/// GEP for `receiver[idx] = …`. Delegates to
/// [`crate::hir_codegen::mem::compute_index_gep`] so read and write
/// paths stay in lockstep.
fn index_lvalue_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
) -> Result<PointerValue<'ctx>, CodegenError> {
    super::super::mem::compute_index_gep(
        cg,
        receiver,
        idx,
        labels::LL_LV_ARR_TMP,
        labels::LL_LV_IDX,
    )
}
