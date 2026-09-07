//! The block-scoped cache **mechanism**, and the value caches that use it: a
//! local load, an integer-arith result, a cast, a pending store.
//!
//! `cached_in` / `record_in` are the two doors every accessor goes through,
//! here and in [`super::cache_api_addresses`], which holds the address half —
//! a GEP, the value stored through one, a field load, a heap-buffer pointer.
//! The split is the line `invalidate_loads_through_buffer` already draws: a
//! write through a known buffer changes what memory holds, so the value caches
//! go and the address ones stay.
//!
//! Sibling API: [`super::cache_api_array_spill`].
//!
//! Each cache is keyed on SSA-value identity (where applicable) and
//! invalidated by:
//! - **block change** (auto, via `rotate_caches_for_current_block`),
//! - **alias-leaking call** (`clear_local_load_cache`),
//! - **store** (per-cache invalidation rules).
//!
//! Methods on `impl ProgramCodegen` so call sites read
//! `cg.cached_local_load(id)` rather than poking at `cg.state.*`.

use super::block_cache_state::BlockCaches;
use std::collections::HashMap;
use std::hash::Hash;

use super::ProgramCodegen;
use super::{block_caches, cache_keys};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Both per-block caches (`local_load_cache` + `heap_ptr_cache`)
    /// share a single `load_cache_block` sentinel. Whenever any
    /// cache lookup or insertion observes that the builder has moved
    /// to a new basic block, **both** caches must be flushed in
    /// lockstep — clearing only one and updating the sentinel would
    /// leave stale entries in the other accessible from the next
    /// query against the new block (correctness bug: an earlier
    /// implementation cleared only `local_load_cache`, which let a
    /// `heap.ptr.load` defined in `for.body` survive into a
    /// dominator-disjoint `while.body`).
    ///
    /// Returns `true` if the block changed and a flush actually
    /// happened — useful as a one-shot gate for "miss ⇒ return
    /// `None`" lookup helpers below.
    pub(in crate::hir_codegen) fn rotate_caches_for_current_block(&mut self) -> bool {
        let current = self.ir().insert_block();
        if self.state.caches.load_cache_block != current {
            // Route the per-block cache flush through the typed
            // `BlockCacheRegistry` so adding a new cache
            // means adding one line in `block_caches::rotate_for_new_block`
            // — the rest of the codegen reads this method without
            // having to remember which fields are per-block versus
            // function-scoped.
            block_caches::BlockCacheRegistry::new(&mut self.state).rotate_for_new_block();
            self.state.caches.load_cache_block = current;
            true
        } else {
            false
        }
    }

    /// Look up a previously-cached `Local(id)` load for the current
    /// basic block. Returns `None` if no cache entry exists or the
    /// builder has moved to a different block since the cache was
    /// populated.
    /// A read through a block-scoped cache. **Every** one goes through here,
    /// and that is the point: the rotation happens before the lookup, once,
    /// rather than as a four-line preamble each accessor is trusted to repeat.
    ///
    /// Omitting it is not a compile error and not a failing test — it is a hit
    /// from a block that does not dominate this one, which is a value reused
    /// where it was never defined.
    pub(super) fn cached_in<K, V>(
        &mut self,
        key: &K,
        pick: impl for<'c> FnOnce(&'c BlockCaches<'ctx>) -> &'c HashMap<K, V>,
    ) -> Option<V>
    where
        K: Eq + Hash,
        V: Copy,
    {
        if self.rotate_caches_for_current_block() {
            return None;
        }
        pick(&self.state.caches).get(key).copied()
    }

    /// A write into a block-scoped cache, rotating first for the same reason
    /// [`Self::cached_in`] does: an entry recorded without the rotation lands
    /// in the previous block's cache and is read back in this one.
    pub(super) fn record_in<K, V>(
        &mut self,
        key: K,
        value: V,
        pick: impl for<'c> FnOnce(&'c mut BlockCaches<'ctx>) -> &'c mut HashMap<K, V>,
    ) where
        K: Eq + Hash,
    {
        self.rotate_caches_for_current_block();
        pick(&mut self.state.caches).insert(key, value);
    }

    /// The key a pointer-addressed cache uses: the SSA identity of the GEP.
    pub(super) fn ssa_key(gep: inkwell::values::PointerValue<'ctx>) -> u64 {
        use inkwell::values::AsValueRef;
        gep.as_value_ref() as u64
    }

    pub(in crate::hir_codegen) fn cached_local_load(
        &mut self,
        id: u32,
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        self.cached_in(&id, |c| &c.local_load_cache)
    }

    /// Record a freshly-emitted `Local(id)` load so the next read
    /// in the same block can short-circuit. Mirrors
    /// [`Self::cached_local_load`]'s block-change reset.
    pub(in crate::hir_codegen) fn record_local_load(
        &mut self,
        id: u32,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        self.record_in(id, value, |c| &mut c.local_load_cache);
    }

    /// Drop every cached load — used after function calls
    /// (callee may write through aliased pointers) and on `&local`
    /// (defensively pessimistic). Heap-pointer entries follow the
    /// same fate: a callee that observed `&arr` could `realloc`
    /// behind our back, so any cached buffer pointer is suspect —
    /// including the function-scoped cache, since the callee can
    /// observe whichever alias was passed to it.
    pub(in crate::hir_codegen) fn clear_local_load_cache(&mut self) {
        // For cache purposes an alias-leaking call is exactly a block
        // rotation PLUS the loss of the dominator-stable pointer cache:
        // the callee may have written through an aliased pointer or
        // `realloc`'d a buffer, so even the fn-scoped `heap_ptr_cache_fn`
        // is suspect here (unlike on a plain block change). Route the
        // per-block flush through the single `BlockCacheRegistry`
        // enumeration — guarded by `rotate_clears_all_per_block_caches`
        // — so this operation can never drift from the block-rotation
        // membership; the fn-scoped pointer cache is the only extra.
        // (Casts of the same SSA source stay valid across calls, but the
        // cache is block-scoped and rotation drops it anyway, keeping the
        // value-cache family's invalidation uniform.)
        block_caches::BlockCacheRegistry::new(&mut self.state).clear_for_alias_leaking_call();
    }

    /// Narrower variant of [`Self::clear_local_load_cache`] for
    /// memory writes through a known buffer pointer (memset / memcpy
    /// idioms). The buffer-pointer SSA identity is unchanged — only
    /// the contents shift — so we drop the value caches
    /// (`local_load_cache`, `gep_value_cache`, `arith_cache`) but keep
    /// the pointer caches (`heap_ptr_cache`, `heap_ptr_cache_fn`)
    /// alive so subsequent `arr[i]` accesses across BBs hit without
    /// re-loading the alloca slot. Without this split, a `for (idx of
    /// 0..N) { arr[idx] = c; }` zero-fill right after a `let arr =
    /// T[N]()` would wipe the dominator-stable pointer entry primed
    /// by `var_decl` and force a `load ptr, ptr %arr` at every later
    /// index site in the function.
    pub(in crate::hir_codegen) fn invalidate_loads_through_buffer(&mut self) {
        self.state.caches.local_load_cache.clear();
        self.state.caches.gep_value_cache.clear();
        self.state.caches.field_load_cache.clear();
        self.state.caches.arith_cache.clear();
        self.state.caches.pending_local_stores.clear();
    }

    /// Look up an integer-arith result previously emitted in the
    /// current basic block with the same `(op, lhs, rhs)` SSA
    /// operands. Returns `Some(V)` on hit, `None` after a block
    /// change or on first sight.
    pub(in crate::hir_codegen) fn cached_arith(
        &mut self,
        key: cache_keys::ArithCacheKey,
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        self.cached_in(&key, |c| &c.arith_cache)
    }

    /// Record a freshly emitted integer-arith result so the next
    /// occurrence of the same `(op, lhs, rhs)` in the same block
    /// reuses it.
    pub(in crate::hir_codegen) fn record_arith(
        &mut self,
        key: cache_keys::ArithCacheKey,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.caches.arith_cache.insert(key, value);
    }

    /// Look up a previously-cached cast (`sext` / `zext` / `trunc`)
    /// in the current basic block. Returns `Some(V)` when the same
    /// `(opcode, src_ssa_id, dst_width)` triple was emitted earlier;
    /// `None` after a block change or on first sight.
    pub(in crate::hir_codegen) fn cached_cast(
        &mut self,
        key: cache_keys::CastCacheKey,
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        self.cached_in(&key, |c| &c.cast_cache)
    }

    /// Record a freshly-emitted cast so a subsequent identical cast
    /// in the same block reuses the SSA result.
    pub(in crate::hir_codegen) fn record_cast(
        &mut self,
        key: cache_keys::CastCacheKey,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        self.record_in(key, value, |c| &mut c.cast_cache);
    }

    /// Set the pending-store entry for `id` to `new` and erase the
    /// previous one if present. A surviving entry implies no
    /// observable consumer ran between the prior store and `new`
    /// (every such consumer would have called
    /// [`Self::clear_local_load_cache`] /
    /// [`Self::invalidate_loads_through_buffer`] /
    /// [`Self::drop_pending_local_store`] / the rotate-for-new-block
    /// hook first), so the prior store is dead and safe to erase.
    pub(in crate::hir_codegen) fn record_pending_local_store(
        &mut self,
        id: u32,
        new: inkwell::values::InstructionValue<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        if let Some(prior) = self.state.caches.pending_local_stores.insert(id, new) {
            // Rotate (above) clears pending on a block change, so a
            // surviving prior belongs to the current block; one living
            // elsewhere means a missed rotation — erasing it would drop a
            // still-live store. Debug-caught, no release behaviour.
            debug_assert_eq!(
                prior.get_parent(),
                self.ir().insert_block(),
                "pending store to slot {id} erased from a stale block — missed rotation"
            );
            prior.erase_from_basic_block();
        }
    }

    /// Drop the pending entry for `id` without erasing the
    /// instruction — called by the real-load path on cache miss so
    /// the just-emitted load keeps the prior store live.
    pub(in crate::hir_codegen) fn drop_pending_local_store(&mut self, id: u32) {
        self.state.caches.pending_local_stores.remove(&id);
    }
}
