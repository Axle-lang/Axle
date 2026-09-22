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

/// Feed the GEP store-forwarding cache after a write through
/// `target`. Three cases:
///
/// * `Index { ... }` — the canonical case. Records `value` against
///   `ptr` so a subsequent `arr[i]` read of the same SSA pointer in
///   the same block forwards instead of reloading.
/// * `Field { ... }` / `Deref(...)` — the write may alias an
///   address we've cached through an `arr[i]` GEP (e.g. a struct
///   field that overlaps a heap-array slot, or `*p = x` where `p`
///   was synthesised from `&arr[i]`). Without alias analysis we
///   can't prove non-aliasing, so the cache is conservatively
///   cleared.
/// * `Local` / `Param` — writes the alloca slot of a local /
///   parameter, never an indexed-into heap address. The
///   `local_load_cache` and `heap_ptr_cache` paths already track
///   those slots; the GEP value cache is unaffected.
///
/// `value` is the storage-shaped value actually written to memory
/// (post `widen_to_storage`). Read-side consumers run it back
/// through `narrow_to_hir` to recover the HIR shape.
///
/// Shared with `super::inc_dec` (`arr[i]++` writes through the same
/// GEP and must keep the cache coherent — otherwise a subsequent
/// `arr[i]` read in the same block would forward a stale value).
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
/// For `HirLValue::Local`, the value we just stored is exactly what
/// a subsequent read of the same local in the same block must
/// observe — record it directly so the next `load_local(id)` is a
/// cache hit instead of an `alloca` reload. This is store-forwarding
/// at the codegen level: at -O2+ mem2reg + GVN produce the same
/// shape, but at -O0 the unoptimised IR pays a load+store+load on
/// every `x = x + 1` style update. Dropping the second load matters
/// most in tight inner loops (rolling hash, accumulators, induction
/// counters that don't fit the for-of phi shape).
///
/// The heap-pointer cache for the same slot is **invalidated** in
/// the same call: `arr = otherArr` rebinds the buffer pointer, so
/// any cached `arr[i]` base pointer is stale. Caching the new
/// pointer would also be sound — the stored value *is* the new
/// buffer for pointer-typed locals — but it would mean threading
/// the pointer-typed `Value` through a narrow channel for
/// little gain in practice. Pessimistic invalidation keeps the
/// rule simple.
///
/// `Field` / `Deref` writes can mutate a by-value struct stored
/// inline in a local's slot (`p.x = …` stores into `p`'s own alloca),
/// so the whole-struct value cached for that local is stale: they
/// clear the load cache. `Index` writes mutate the pointed-to buffer
/// rather than the receiver local's own value, so they keep their
/// GEP-forwarding path. Other aliasing concerns (call clobbers,
/// `&local`) conservatively full-clear the cache elsewhere; only the
/// single-local store here forwards the written value.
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
        // A field / deref write can mutate a by-value struct held
        // inline in a local's slot, so the whole-struct value cached
        // for that local is stale. Without alias analysis to pinpoint
        // the receiver local, drop the load cache wholesale — the next
        // read reloads the mutated slot.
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
