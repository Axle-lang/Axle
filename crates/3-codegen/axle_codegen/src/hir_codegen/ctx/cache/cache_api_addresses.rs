//! The **address** half of the block-scoped caches: a GEP's SSA identity, the
//! value most recently stored through it, a field load forwarded from one, and
//! the heap-buffer pointer behind a slot.
//!
//! Split from [`super::cache_api`] (the mechanism and the **value** caches) at
//! the line `invalidate_loads_through_buffer` draws: a write through a known
//! buffer changes its contents, not its SSA identity, so the value caches go
//! and these stay.
//!
//! Accessors go through `cached_in` / `record_in`, so rotation precedes every
//! lookup. The ones with a body of their own say why.

use axle_codegen_kernel::caches::SsaIdentity;
use axle_codegen_kernel::ir::{Block, Pointer, Value};

use super::cache_keys;
use crate::hir_codegen::ctx::emit_state::HeapPtrSlot;
use crate::hir_codegen::ctx::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// The value last stored through the same SSA GEP in this block, with no
    /// aliasing event since (block change, call, store through another GEP).
    /// **Storage-typed**: HIR-typed callers narrow it through
    /// [`crate::hir_codegen::array_storage::narrow_to_hir`].
    pub(in crate::hir_codegen) fn cached_gep_value(
        &mut self,
        gep: Pointer<'ctx>,
    ) -> Option<Value<'ctx>> {
        self.cached_in(&gep.ssa_id(), |c| &c.gep_value_cache)
    }

    /// Record `value` as the content of `gep` after a **store**, leaving the
    /// cache holding that one entry: another SSA GEP could alias `gep`, so its
    /// pre-store value is now wrong.
    pub(in crate::hir_codegen) fn record_gep_value(
        &mut self,
        gep: Pointer<'ctx>,
        value: Value<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.caches.gep_value_cache.clear();
        self.state
            .caches
            .gep_value_cache
            .insert(gep.ssa_id(), value);
    }

    /// Seed the cache from a **load**, keeping other GEPs' entries: a load
    /// changes no memory.
    pub(in crate::hir_codegen) fn seed_gep_value_from_load(
        &mut self,
        gep: Pointer<'ctx>,
        value: Value<'ctx>,
    ) {
        self.record_in(gep.ssa_id(), value, |c| &mut c.gep_value_cache);
    }

    /// Drop every field-load forwarding entry after a write that may have
    /// landed inside an aggregate a cached `obj.field` read named — an element
    /// store has no alias analysis proving its field GEP is another address.
    pub(in crate::hir_codegen) fn invalidate_field_loads(&mut self) {
        self.rotate_caches_for_current_block();
        self.state.caches.field_load_cache.clear();
    }

    /// Drop every store-forwarding entry after a `Field` / `Deref` write, whose
    /// address may alias a cached `arr[i]` with no analysis to prove otherwise.
    /// The other caches track SSA identities, which a write does not change.
    pub(in crate::hir_codegen) fn invalidate_all_gep_values(&mut self) {
        self.rotate_caches_for_current_block();
        self.state.caches.gep_value_cache.clear();
        // A `Field` / `Deref` store may write the very field a cached
        // load reads (no alias analysis proves otherwise), so drop the
        // field-load forwarding cache on the same event.
        self.state.caches.field_load_cache.clear();
    }

    /// Look up a previously-loaded **field** value at the same SSA field
    /// GEP for the current basic block. Returns `Some(V)` — already at
    /// the field's HIR type — when `obj.field` was read earlier in this
    /// block through the same GEP and no store/call has invalidated it.
    pub(in crate::hir_codegen) fn cached_field_load(
        &mut self,
        gep: Pointer<'ctx>,
    ) -> Option<Value<'ctx>> {
        self.cached_in(&gep.ssa_id(), |c| &c.field_load_cache)
    }

    /// Seed the field-load cache from a field **load**. `value` is HIR-typed,
    /// so a hit needs no narrow; never called on a store, which would have to
    /// widen.
    pub(in crate::hir_codegen) fn seed_field_load(
        &mut self,
        gep: Pointer<'ctx>,
        value: Value<'ctx>,
    ) {
        self.record_in(gep.ssa_id(), value, |c| &mut c.field_load_cache);
    }

    /// The heap-buffer pointer behind `slot`. The function-scoped cache goes
    /// first: its entries dominate every block, so they hold whatever the
    /// current one.
    pub(in crate::hir_codegen) fn cached_heap_ptr(
        &mut self,
        slot: HeapPtrSlot,
    ) -> Option<Pointer<'ctx>> {
        if let Some(p) = self.state.caches.heap_ptr_cache_fn.get(&slot).copied() {
            return Some(p);
        }
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.caches.heap_ptr_cache.get(&slot).copied()
    }

    /// Per-block update, after a lazy `load ptr, ptr %slot` at an arbitrary
    /// access site: its block may not dominate later uses.
    pub(in crate::hir_codegen) fn record_heap_ptr(
        &mut self,
        slot: HeapPtrSlot,
        value: Pointer<'ctx>,
    ) {
        self.record_in(slot, value, |c| &mut c.heap_ptr_cache);
    }

    /// Update for a **dominator-stable** pointer: its def dominates every later
    /// use of `slot`, which the caller must hold (`lower_variable_decl` does: a
    /// `let` dominates the uses sema's scoping allows). The value lands in both
    /// caches, so later blocks hit without reloading the alloca. A
    /// re-assignment invalidates through `invalidate_heap_ptr` and an
    /// alias-leaking call through `clear_local_load_cache`.
    pub(in crate::hir_codegen) fn record_heap_ptr_dominator_stable(
        &mut self,
        slot: HeapPtrSlot,
        value: Pointer<'ctx>,
    ) {
        // Record time has no use sites to check; the def belonging to another
        // function is the one condition a codegen bug breaks.
        debug_assert!(
            dominator_stable_def_in_current_fn(value, self.state.bindings.entry_block),
            "record_heap_ptr_dominator_stable: value's def block is not in the \
             function being emitted — a conditional-reload pointer must use \
             record_heap_ptr (per-block) instead of the fn-scoped variant"
        );
        self.rotate_caches_for_current_block();
        self.state.caches.heap_ptr_cache.insert(slot, value);
        self.state.caches.heap_ptr_cache_fn.insert(slot, value);
    }

    /// Drop the buffer pointer of `slot` after `local = otherArr`: the next
    /// access must reload.
    pub(in crate::hir_codegen) fn invalidate_heap_ptr(&mut self, slot: HeapPtrSlot) {
        self.state.caches.heap_ptr_cache.remove(&slot);
        self.state.caches.heap_ptr_cache_fn.remove(&slot);
    }

    /// The GEP already emitted in this block for the same key.
    pub(in crate::hir_codegen) fn cached_gep(
        &mut self,
        key: cache_keys::GepCacheKey,
    ) -> Option<Pointer<'ctx>> {
        self.cached_in(&key, |c| &c.gep_cache)
    }

    pub(in crate::hir_codegen) fn record_gep(
        &mut self,
        key: cache_keys::GepCacheKey,
        value: Pointer<'ctx>,
    ) {
        self.record_in(key, value, |c| &mut c.gep_cache);
    }
}

/// Witness for [`ProgramCodegen::record_heap_ptr_dominator_stable`]: the value
/// must belong to the function owning `entry_block`. Assumed valid when it has
/// no defining instruction (a parameter, global or constant dominates every
/// block) or a block is detached; it only rejects a def provably in another
/// function.
fn dominator_stable_def_in_current_fn<'a>(
    value: Pointer<'a>,
    entry_block: Option<Block<'a>>,
) -> bool {
    let (Some(inst), Some(entry)) = (value.instruction(), entry_block) else {
        return true;
    };
    match (inst.block().and_then(|bb| bb.parent()), entry.parent()) {
        (Some(def_fn), Some(entry_fn)) => def_fn == entry_fn,
        _ => true,
    }
}
