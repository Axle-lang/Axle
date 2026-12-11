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

use axle_codegen_llvm_kernel::ir::{Addr, Instruction, Value};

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

/// Feeds the address-keyed caches after a write through `target`, so a later
/// `arr[i]` read of the same SSA pointer in the same block forwards instead of
/// reloading.
///
/// An `Index` write records the element it wrote. It also drops every cached
/// field read: the element sits inside whatever aggregate holds it, and no
/// alias analysis proves the field GEP names another address.
///
/// A `Field` / `Deref` write may alias any indexed address, so the cache is
/// cleared. A `Local` write redefines its slot's whole value: for an aggregate
/// held inline there, that is the very memory an element or field GEP names, so
/// both address caches go; a scalar slot, or one holding a buffer pointer,
/// names no address a GEP was keyed on and the cache stays.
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
            cg.invalidate_field_loads();
        }
        HirLValue::Field { .. } | HirLValue::Deref(_) => cg.invalidate_all_gep_values(),
        HirLValue::Local(_) => {
            // The slot's own type decides whether a GEP can name bytes inside
            // it: an array or struct is reachable by an element or field GEP, a
            // scalar or a pointer slot is not.
            let slot = written.addr.holds();
            if slot.as_array().is_some() || slot.as_struct().is_some() {
                cg.invalidate_all_gep_values();
            }
        }
        HirLValue::Param(_) | HirLValue::Error => {}
    }
}

/// Refreshes the slot-keyed caches after writing to `target`.
///
/// A `Local` write records the stored value as that local's cached load, so the
/// next read in the block is a cache hit rather than an `alloca` reload (the
/// load+store+load a `-O0` `x = x + 1` would otherwise pay).
///
/// The heap-pointer cache of the same slot is invalidated instead: `arr =
/// otherArr` rebinds the buffer pointer, so any cached `arr[i]` base is stale.
///
/// An `Index` write reaches a slot only when its receiver is an inline
/// aggregate ([`HirLValue::inline_index_root`]): it redefines part of that slot,
/// and the whole-slot value cached for the binding is stale. The slot keeps its
/// identity — an inline array is not re-bound — so its heap-pointer entry stays.
/// A `Field` / `Deref` write may reach any slot whose address escaped (`&x`
/// handed to a callee, a by-value struct receiver), so the whole cache goes.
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
        HirLValue::Index { .. } => {
            if let Some(root) = target.inline_index_root() {
                cg.invalidate_local_load(root.0);
            }
        }
        HirLValue::Field { .. } | HirLValue::Deref(_) => cg.clear_local_load_cache(),
        HirLValue::Error => {}
    }
}

/// The cache half of [`after_store`] for an in-place construction (`p.a = new
/// A(…)`): it writes the field GEP without a `store` that door sees, so it owes
/// the same two invalidations.
pub(super) fn invalidate_after_in_place_construct(cg: &mut ProgramCodegen) {
    cg.invalidate_all_gep_values();
    cg.clear_local_load_cache();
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
