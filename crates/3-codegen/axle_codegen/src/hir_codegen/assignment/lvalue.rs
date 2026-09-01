//! Resolve a `HirLValue` to its backing LLVM pointer.
//!
//! Shared by every write path in the assignment family (`assign`,
//! `compound`, `inc_dec`, `addr_of`) and by the read-side index
//! reuse: `assign`'s `Index` lvalue funnels through the same
//! `compute_index_gep` the read path uses, so a future change to
//! the GEP shape can't drift between read and write.
//!
//! The two projection resolvers are also reachable on their own
//! ([`field_place_ptr`], [`index_place_ptr`]) because `&<place>`
//! addresses the very same storage a write to that place would reach.
//! An `&arr[i]` that computed its own address — or worse, spilled the
//! element's *value* into a temporary — would hand out a pointer the
//! write path never agrees with.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::mem;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_ptr;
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
        HirLValue::Local(id) => cg.resolve_local(*id, ctx_hint::LVALUE)?.as_alloca(),
        HirLValue::Param(id) => cg.resolve_param(*id, ctx_hint::LVALUE)?.as_alloca(),
        HirLValue::Deref(expr) => {
            let v = cg.lower_expr(expr)?;
            // sema's `deref_non_pointer` gate guarantees the operand of a
            // `Deref` lvalue is a pointer; if a non-pointer value reaches
            // here it is a sema↔codegen drift, surfaced as a typed error
            // rather than inkwell's `into_pointer_value()` panic.
            if !v.is_pointer_value() {
                return Err(internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER));
            }
            Ok(expect_ptr(v, "deref lvalue operand is a pointer")?)
        }
        HirLValue::Field {
            receiver,
            index,
            origin,
        } => field_place_ptr(cg, receiver, *index, origin.0),
        HirLValue::Index {
            receiver,
            idx,
            idx_signedness,
            check,
            len_source,
        } => index_place_ptr(
            cg,
            mem::IndexAccess {
                receiver,
                idx,
                idx_signedness: *idx_signedness,
                check: *check,
                len_source: *len_source,
            },
        ),
        HirLValue::Error => Err(internal_err(msg::HIR_LVALUE_ERROR_REACHED_CODEGEN)),
    }
}

/// GEP that addresses `receiver.field_{index}` as a writable
/// pointer. Mirrors the read-side pattern in `crate::hir_codegen::mem::field`
/// but stops at the GEP — the caller stores into the returned
/// pointer.
///
/// The receiver is resolved to the pointer addressing its *backing
/// storage* via [`crate::hir_codegen::mem::place_base_ptr`],
/// so the store lands on the real slot: a by-value `struct`
/// local/param resolves to its own alloca — `p.x = …` mutates `p` in
/// place (value-type field semantics) — and a heap-pointer receiver (a
/// `HeapOwned` class instance, `self`, …) writes through the object
/// pointer. Sema rejects field writes on by-value temporaries upstream
/// (`cannot_mutate_temporary_field`), so the resolver only ever sees a
/// receiver with real storage here.
pub(super) fn field_place_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: u32,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let origin_ty = axle_hir::TypeId::new(origin);
    let st = cg.resolve_struct_type(origin_ty)?;
    let recv_ptr = mem::place_base_ptr(cg, receiver, labels::LL_LV_RECV_TMP)?;
    // Shift past the class `__type_id` header (no-op for structs), then
    // route through the shared `cached_struct_field_gep` so a read of
    // `obj.x` followed by `obj.x = …` (or vice versa) inside the same
    // block shares the GEP — the cache is keyed on `(recv_ptr,
    // field_index, struct_ty)` only, ignoring the cosmetic label.
    let index = cg.phys_field_index(origin_ty, index);
    mem::cached_struct_field_gep(cg, st, recv_ptr, index, &labels::ll_field_lvalue_gep(index))
}

/// GEP for `receiver[idx] = …` (and for `&receiver[idx]`, which
/// addresses the same element). Delegates to
/// [`crate::hir_codegen::mem::compute_index_gep`] so read, write and
/// address-of paths stay in lockstep — including the guard policy and
/// the length source sema stamped on the access.
pub(super) fn index_place_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    access: mem::IndexAccess<'_>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let plan = mem::GepPlan::place(labels::LL_LV_ARR_TMP, labels::LL_LV_IDX);
    Ok(mem::compute_index_gep(cg, access, plan)?.ptr())
}
