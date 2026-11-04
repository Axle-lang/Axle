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
//! A cache is invalidated by a **block change** (`rotate_caches_for_current_block`),
//! an **alias-leaking call** (`clear_local_load_cache`) or a **store** (its own
//! rules).

use std::collections::HashMap;
use std::hash::Hash;

use axle_codegen_kernel::ir::{Instruction, Value};

use super::block_cache_state::BlockCaches;
use super::{block_caches, cache_keys};
use crate::hir_codegen::ctx::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Flushes every per-block cache in lockstep when the builder has moved to
    /// a new block. They share one `load_cache_block` sentinel, so clearing only
    /// some would leave stale entries reachable from the next query (a
    /// `heap.ptr.load` from `for.body` surviving into a dominator-disjoint
    /// `while.body`). Returns whether a flush happened, the gate for the
    /// "miss ⇒ `None`" lookups below.
    pub(in crate::hir_codegen) fn rotate_caches_for_current_block(&mut self) -> bool {
        let current = self.ir().insert_block();
        if self.state.caches.load_cache_block != current {
            block_caches::BlockCacheRegistry::new(&mut self.state).rotate_for_new_block();
            self.state.caches.load_cache_block = current;
            true
        } else {
            false
        }
    }

    /// A read through a block-scoped cache. **Every** one goes through here so
    /// the rotation precedes the lookup once; skipping it is neither a compile
    /// error nor a failing test, only a hit from a block that does not dominate
    /// this one.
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

    /// The `Local(id)` load cached for the current block, if any.
    pub(in crate::hir_codegen) fn cached_local_load(&mut self, id: u32) -> Option<Value<'ctx>> {
        self.cached_in(&id, |c| &c.local_load_cache)
    }

    pub(in crate::hir_codegen) fn record_local_load(&mut self, id: u32, value: Value<'ctx>) {
        self.record_in(id, value, |c| &mut c.local_load_cache);
    }

    /// Drop the whole-slot load cached for `id`, after a write reached bytes
    /// inside its slot without redefining the slot as a whole — an element or
    /// nested-field store. The binding no longer holds the one value that entry
    /// named.
    pub(in crate::hir_codegen) fn invalidate_local_load(&mut self, id: u32) {
        self.rotate_caches_for_current_block();
        self.state.caches.local_load_cache.remove(&id);
    }

    /// Drop every cached load, after a call (the callee may write through an
    /// alias) and on `&local`. Heap-pointer entries go too, the function-scoped
    /// ones included: a callee that saw `&arr` could `realloc` the buffer.
    pub(in crate::hir_codegen) fn clear_local_load_cache(&mut self) {
        block_caches::BlockCacheRegistry::new(&mut self.state).clear_for_alias_leaking_call();
    }

    /// Narrower [`Self::clear_local_load_cache`] for a write through a known
    /// buffer (memset / memcpy idioms): the buffer pointer's identity is
    /// unchanged, only its contents, so the value caches go and the pointer
    /// caches (`heap_ptr_cache`, `heap_ptr_cache_fn`) stay. Otherwise a
    /// zero-fill loop would wipe the pointer entry `var_decl` primed and force
    /// a reload of the slot at every later index site. The array-argument spill
    /// is a value cache — its alloca holds a value read out of the buffer — so
    /// it goes with them.
    pub(in crate::hir_codegen) fn invalidate_loads_through_buffer(&mut self) {
        self.state.caches.local_load_cache.clear();
        self.state.caches.gep_value_cache.clear();
        self.state.caches.field_load_cache.clear();
        self.state.caches.arith_cache.clear();
        self.state.caches.cast_cache.clear();
        self.state.caches.array_arg_spill_cache.clear();
        self.state.caches.pending_local_stores.clear();
    }

    /// The integer-arith result already emitted in this block for the same
    /// `(op, lhs, rhs)`.
    pub(in crate::hir_codegen) fn cached_arith(
        &mut self,
        key: cache_keys::ArithCacheKey,
    ) -> Option<Value<'ctx>> {
        self.cached_in(&key, |c| &c.arith_cache)
    }

    pub(in crate::hir_codegen) fn record_arith(
        &mut self,
        key: cache_keys::ArithCacheKey,
        value: Value<'ctx>,
    ) {
        self.record_in(key, value, |c| &mut c.arith_cache);
    }

    /// The cast already emitted in this block for the same
    /// `(opcode, src, dst_width)`.
    pub(in crate::hir_codegen) fn cached_cast(
        &mut self,
        key: cache_keys::CastCacheKey,
    ) -> Option<Value<'ctx>> {
        self.cached_in(&key, |c| &c.cast_cache)
    }

    pub(in crate::hir_codegen) fn record_cast(
        &mut self,
        key: cache_keys::CastCacheKey,
        value: Value<'ctx>,
    ) {
        self.record_in(key, value, |c| &mut c.cast_cache);
    }

    /// Set the pending store of `id` to `new`, erasing the previous one. A
    /// surviving entry means no consumer ran between the two stores (each would
    /// have cleared or dropped it first), so the prior store is dead.
    pub(in crate::hir_codegen) fn record_pending_local_store(
        &mut self,
        id: u32,
        new: Instruction<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        if let Some(prior) = self.state.caches.pending_local_stores.insert(id, new) {
            // Rotation clears pending entries on a block change, so a prior
            // from another block is a missed rotation and its store still live.
            debug_assert_eq!(
                prior.block(),
                self.ir().insert_block(),
                "pending store to slot {id} erased from a stale block — missed rotation"
            );
            prior.erase_if_unused();
        }
    }

    /// Drop the pending entry of `id` without erasing the store, so the
    /// real load a cache miss emits keeps it live.
    pub(in crate::hir_codegen) fn drop_pending_local_store(&mut self, id: u32) {
        self.state.caches.pending_local_stores.remove(&id);
    }
}
