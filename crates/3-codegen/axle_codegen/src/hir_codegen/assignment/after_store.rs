//! What a store owes the caches and the metadata after it lands.
//!
//! Split from [`super::assign`], which decides *what* is written where. What
//! follows a write is bookkeeping on four fronts: the path-aware TBAA tag a
//! field access earns, the value the next read in this block may forward from,
//! the binding whose cached load the store just invalidated, and the pending
//! store a later one may kill.
//!
//! Forgetting one is not a crash but a stale answer: a read that returns the
//! value from before the write, with nothing red. So the four are not four
//! calls a store site must remember — [`after_store`] is the single door, and
//! it is the only thing this module exposes to the write paths. The read half
//! ([`attach_field_tbaa_load`]) is separate because it belongs to the load of a
//! read-modify-write, not to its store.
//!
//! That is the same lesson `axle_internal_lint` `bulk-write-outside-facade` was written
//! for one layer down: an invalidation that is a *duty* is an invalidation
//! somebody eventually does not discharge. It belongs to the operation.

use axle_hir::HirLValue;

use axle_codegen_kernel::ir::{Addr, Instruction, Pointer, Value};

use crate::error::CodegenError;
use crate::hir_codegen::optimization::tbaa::{self, AliasTag};
use crate::hir_codegen::{HeapPtrSlot, ProgramCodegen};

/// A write that landed, in the two shapes its readers need.
///
/// The two values are both a `Value` and they are **not** the same
/// value, which is exactly why they are named rather than positional: a `bool`
/// written into a `bool[]` is an `i1` to the next reader of the binding and an
/// `i8` in the slot. Handing one where the other belongs is a wrong answer no
/// type would catch.
pub(super) struct Written<'ctx> {
    /// The `store` that landed the write.
    pub inst: Instruction<'ctx>,
    /// Where it landed.
    pub addr: Addr<'ctx>,
    /// The value in its HIR shape — what a later read of the same binding in
    /// this block must observe.
    pub hir_shaped: Value<'ctx>,
    /// The value in its storage shape — what the GEP forwarding cache hands
    /// back for a reader to run through `narrow_to_hir`.
    pub storage_shaped: Value<'ctx>,
}

/// Discharge everything a store owes, in the one order that is correct.
///
/// # Errors
/// [`CodegenError`] when attaching the field TBAA tag fails.
pub(super) fn after_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    written: Written<'ctx>,
) -> Result<(), CodegenError> {
    attach_field_tbaa_store(cg, target, written.inst)?;
    refresh_local_cache_after_store(cg, target, written.hir_shaped);
    track_pending_store_for_dse(cg, target, written.inst);
    record_gep_store_forwarding(cg, target, written.addr.ptr(), written.storage_shaped);
    Ok(())
}

/// Refine a field store's flat `!tbaa` into its path-aware field tag,
/// so LLVM can prove a write to `obj.x` does not alias a load of
/// `obj.y` (distinct fields of the same struct) and reorder / vectorise
/// across it. No-op for a non-`Field` target or a struct that is not
/// fully describable as single-slot scalar/pointer fields — the flat
/// tag `store_with` already stamped stands, staying conservatively
/// sound. Shared by `assign` / `compound` / `super::inc_dec`.
///
/// A reinterpreting target gets nothing: `(*p).f = v` may not say what its
/// bytes hold, and this refinement is that claim made sharper, not weaker.
fn attach_field_tbaa_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    store_inst: Instruction<'ctx>,
) -> Result<(), CodegenError> {
    if !AliasTag::of_place(target).states_the_bytes() {
        return Ok(());
    }
    if let HirLValue::Field { index, origin, .. } = target {
        if let Some(plan) = tbaa::field_tbaa_plan(cg, *origin, *index) {
            cg.mcg.tbaa.attach_field_store(store_inst, &plan)?;
        }
    }
    Ok(())
}

/// Read-side counterpart of [`attach_field_tbaa_store`]: refine the flat
/// `!tbaa` on a field load (the read half of a `+=` / `++` RMW on
/// `obj.field`) into its path-aware field tag. Same describability
/// guard, same conservative fallback, same refusal on a reinterpreting
/// target.
pub(super) fn attach_field_tbaa_load<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    loaded: Value<'ctx>,
) -> Result<(), CodegenError> {
    if !AliasTag::of_place(target).states_the_bytes() {
        return Ok(());
    }
    if let HirLValue::Field { index, origin, .. } = target {
        if let Some(plan) = tbaa::field_tbaa_plan(cg, *origin, *index) {
            cg.mcg.tbaa.attach_field_load(loaded, &plan)?;
        }
    }
    Ok(())
}

/// Feed the GEP store-forwarding cache after a write through `target`, so a
/// later `arr[i]` read of the same SSA pointer in the same block forwards
/// instead of reloading.
///
/// An `Index` write is the case the cache is for, and it records. A `Field` /
/// `Deref` write may alias an address cached through an `arr[i]` GEP (a struct
/// field overlapping a heap-array slot, `*p = x` where `p` came from `&arr[i]`),
/// and with no alias analysis to prove otherwise the cache is cleared. A
/// `Local` / `Param` write touches an alloca slot, never an indexed heap
/// address, so the GEP cache is untouched.
///
/// `value` is the storage-shaped value written to memory; read-side consumers
/// run it back through `narrow_to_hir`. Shared with `super::inc_dec`, whose
/// `arr[i]++` writes through the same GEP and must keep the same coherence.
fn record_gep_store_forwarding<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    ptr: Pointer<'ctx>,
    value: Value<'ctx>,
) {
    match target {
        HirLValue::Index { .. } => cg.record_gep_value(ptr, value),
        HirLValue::Field { .. } | HirLValue::Deref(_) => cg.invalidate_all_gep_values(),
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
    }
}

/// Refresh the per-block load cache after writing to `target`.
///
/// A `Local` write records the stored value as that local's cached load: a
/// later read of the same local in the same block must observe exactly it, so
/// the read becomes a cache hit rather than an `alloca` reload. At `-O2` mem2reg
/// and GVN reach the same shape, but at `-O0` every `x = x + 1` would otherwise
/// pay a load+store+load — which matters most in the accumulators and induction
/// counters that do not fit the for-of phi shape.
///
/// The same slot's heap-pointer cache is **invalidated** instead: `arr =
/// otherArr` rebinds the buffer pointer, so any cached `arr[i]` base is stale.
/// Caching the new pointer would be sound, but threading a pointer-typed value
/// through this narrow channel buys little; pessimistic invalidation keeps the
/// rule simple.
///
/// A `Field` / `Deref` write can mutate a by-value struct stored inline in the
/// receiver local's slot, so that local's cached whole-struct value is stale and
/// the load cache is cleared; an `Index` write mutates the pointed-to buffer
/// rather than the receiver's own value, so it keeps its GEP-forwarding path.
/// Every other aliasing concern (call clobbers, `&local`) full-clears elsewhere.
fn refresh_local_cache_after_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    new_value: Value<'ctx>,
) {
    match target {
        HirLValue::Local(id) => {
            // Local stores never go through the array-element widening
            // (`is_array_element_target` returns false for `Local`), so
            // `new_value` matches the alloca's HIR-typed shape and is
            // safe to feed back into `load_local`.
            cg.record_local_load(id.0, new_value);
            cg.invalidate_heap_ptr(HeapPtrSlot::Local(id.0));
        }
        HirLValue::Param(id) => {
            // `load_param` doesn't currently consult the load cache,
            // but a heap-pointer-typed param assigned through a
            // mutable param slot still must drop the cached buffer
            // pointer.
            cg.invalidate_heap_ptr(HeapPtrSlot::Param(id.0));
        }
        // A field / deref write can mutate a by-value struct held inline in a
        // local's slot, so its cached whole-struct value is stale. Without alias
        // analysis to pinpoint the receiver, drop the load cache wholesale.
        HirLValue::Field { .. } | HirLValue::Deref(_) => cg.clear_local_load_cache(),
        HirLValue::Index { .. } | HirLValue::Error => {}
    }
}

/// Register `store_inst` with the per-block dead-store tracker when
/// the target is a `Local` — the tracker erases any prior pending
/// store to the same slot.
fn track_pending_store_for_dse<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    store_inst: Instruction<'ctx>,
) {
    if let Some(id) = target.as_local() {
        cg.record_pending_local_store(id.0, store_inst);
    }
}
