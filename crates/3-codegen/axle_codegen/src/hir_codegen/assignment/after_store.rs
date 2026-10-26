//! What a store owes the caches and the metadata after it lands.
//!
//! Split from [`super::assign`], which decides *what* is written where. What
//! follows a write is bookkeeping on four fronts: the path-aware TBAA tag a
//! field access earns, the value the next read in this block may forward from,
//! the binding whose cached load the store just invalidated, and the pending
//! store a later one may kill.
//!
//! Forgetting one is not a crash but a stale answer: a read that returns the
//! value from before the write. So [`after_store`] is the single door to the
//! write paths rather than four calls each store site must remember. The read
//! half ([`attach_field_tbaa_load`]) is separate because it belongs to the load
//! of a read-modify-write, not to its store.

use axle_hir::HirLValue;

use axle_codegen_kernel::ir::{Addr, Instruction, Value};

use crate::error::CodegenError;
use crate::hir_codegen::optimization::tbaa::{self, AliasTag};
use crate::hir_codegen::{HeapPtrSlot, ProgramCodegen};

/// A write that landed, in the two shapes its readers need.
///
/// The two values share the `Value` type yet differ, which is why they are
/// named: a `bool` written into a `bool[]` is an `i1` to the next reader of the
/// binding and an `i8` in the slot, and swapping them is a wrong answer no type
/// would catch.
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

/// Discharges everything a store owes the caches and the metadata, in the one
/// order that is correct.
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
    record_gep_store_forwarding(cg, target, written);
    Ok(())
}

/// Refines a field store's flat `!tbaa` into its path-aware field tag, so LLVM
/// can prove a write to `obj.x` does not alias a load of `obj.y` and reorder or
/// vectorise across it.
///
/// No-op for a non-`Field` target or a struct not describable as single-slot
/// scalar/pointer fields: the flat tag `store_with` stamped stands, which errs
/// towards aliasing. A reinterpreting target gets nothing either: `(*p).f = v`
/// may not say what its bytes hold, and this refinement is a sharper claim about
/// them.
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

/// Read-side counterpart of [`attach_field_tbaa_store`], for the load half of
/// a `+=` / `++` read-modify-write on `obj.field`. Same describability guard,
/// same fallback, same refusal on a reinterpreting target.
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

/// Feeds the GEP store-forwarding cache after a write through `target`, so a
/// later `arr[i]` read of the same SSA pointer in the same block forwards
/// instead of reloading.
///
/// An `Index` write records. A `Field` / `Deref` write may alias an address
/// cached through an `arr[i]` GEP (`*p = x` where `p` came from `&arr[i]`), and
/// with no alias analysis the cache is cleared. A `Local` / `Param` write
/// touches an alloca slot, never an indexed heap address, so the cache is left
/// alone.
///
/// The recorded `written.storage_shaped` is what read-side consumers run back
/// through `narrow_to_hir`.
fn record_gep_store_forwarding<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    written: Written<'ctx>,
) {
    match target {
        HirLValue::Index { .. } => {
            cg.record_gep_value(written.addr.ptr(), written.storage_shaped);
        }
        HirLValue::Field { .. } | HirLValue::Deref(_) => cg.invalidate_all_gep_values(),
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
    }
}

/// Refreshes the per-block load cache after writing to `target`.
///
/// A `Local` write records the stored value as that local's cached load, so the
/// next read in the block is a cache hit rather than an `alloca` reload (the
/// load+store+load a `-O0` `x = x + 1` would otherwise pay).
///
/// The heap-pointer cache of the same slot is invalidated instead: `arr =
/// otherArr` rebinds the buffer pointer, so any cached `arr[i]` base is stale.
///
/// A `Field` / `Deref` write can mutate a by-value struct stored inline in the
/// receiver local's slot, so the whole load cache is cleared; an `Index` write
/// mutates the pointed-to buffer and keeps its GEP-forwarding path. Call
/// clobbers and `&local` full-clear elsewhere.
fn refresh_local_cache_after_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    new_value: Value<'ctx>,
) {
    match target {
        HirLValue::Local(id) => {
            // `is_array_element_target` is false for `Local`, so `new_value`
            // has the alloca's HIR-typed shape `load_local` expects.
            cg.record_local_load(id.0, new_value);
            cg.invalidate_heap_ptr(HeapPtrSlot::Local(id.0));
        }
        HirLValue::Param(id) => {
            // `load_param` does not consult the load cache, but a reassigned
            // heap-pointer param still must drop its cached buffer pointer.
            cg.invalidate_heap_ptr(HeapPtrSlot::Param(id.0));
        }
        // A field / deref write can mutate a by-value struct held inline in a
        // local's slot, so its cached whole-struct value is stale. Without alias
        // analysis to pinpoint the receiver, drop the load cache wholesale.
        HirLValue::Field { .. } | HirLValue::Deref(_) => cg.clear_local_load_cache(),
        HirLValue::Index { .. } | HirLValue::Error => {}
    }
}

/// Registers a `Local` store with the per-block dead-store tracker, which erases
/// the prior pending store to the same slot.
fn track_pending_store_for_dse<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    store_inst: Instruction<'ctx>,
) {
    if let Some(id) = target.as_local() {
        cg.record_pending_local_store(id.0, store_inst);
    }
}
