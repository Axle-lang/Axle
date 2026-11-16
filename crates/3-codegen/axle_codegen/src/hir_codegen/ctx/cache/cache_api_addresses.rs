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
use axle_codegen_kernel::ir::{Pointer, Value};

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

    /// Look up a **field** value loaded earlier at the same SSA field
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

    /// The heap-buffer pointer behind `slot`, loaded or stored earlier in this
    /// block.
    ///
    /// Block-scoped on purpose, a declaration's pointer included: a pointer
    /// whose def dominates a later block is still not that block's value of
    /// the slot when a store on a loop path re-binds it, and the block's reads
    /// are emitted before that store is. The slot is reloaded once per block,
    /// which mem2reg folds away wherever it is redundant.
    pub(in crate::hir_codegen) fn cached_heap_ptr(
        &mut self,
        slot: HeapPtrSlot,
    ) -> Option<Pointer<'ctx>> {
        self.cached_in(&slot, |c| &c.heap_ptr_cache)
    }

    /// Per-block update, after a `load ptr, ptr %slot` at an access site or the
    /// store a declaration makes.
    pub(in crate::hir_codegen) fn record_heap_ptr(
        &mut self,
        slot: HeapPtrSlot,
        value: Pointer<'ctx>,
    ) {
        self.record_in(slot, value, |c| &mut c.heap_ptr_cache);
    }

    /// Drop the buffer pointer of `slot` after `local = otherArr`: the next
    /// access must reload.
    pub(in crate::hir_codegen) fn invalidate_heap_ptr(&mut self, slot: HeapPtrSlot) {
        self.state.caches.heap_ptr_cache.remove(&slot);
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
