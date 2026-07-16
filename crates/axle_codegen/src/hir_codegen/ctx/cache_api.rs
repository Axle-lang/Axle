//! Block-scoped value caches kept on `ProgramCodegen.state` —
//! short-circuit redundant local loads, heap-pointer reads, GEP
//! addresses, GEP-stored values, and integer-arith results within a
//! single basic block. Sibling API: [`super::cache_api_array_spill`].
//!
//! Each cache is keyed on SSA-value identity (where applicable) and
//! invalidated by:
//! - **block change** (auto, via `rotate_caches_for_current_block`),
//! - **alias-leaking call** (`clear_local_load_cache`),
//! - **store** (per-cache invalidation rules).
//!
//! Methods on `impl ProgramCodegen` so call sites read
//! `cg.cached_local_load(id)` rather than poking at `cg.state.*`.

use super::emit_state::HeapPtrSlot;
use super::ProgramCodegen;
use super::{block_caches, cache_keys};
use inkwell::values::PointerValue;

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
    pub(in crate::hir_codegen) fn cached_local_load(
        &mut self,
        id: u32,
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.caches.local_load_cache.get(&id).copied()
    }

    /// Record a freshly-emitted `Local(id)` load so the next read
    /// in the same block can short-circuit. Mirrors
    /// [`Self::cached_local_load`]'s block-change reset.
    pub(in crate::hir_codegen) fn record_local_load(
        &mut self,
        id: u32,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.caches.local_load_cache.insert(id, value);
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
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.caches.arith_cache.get(&key).copied()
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
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.caches.cast_cache.get(&key).copied()
    }

    /// Record a freshly-emitted cast so a subsequent identical cast
    /// in the same block reuses the SSA result.
    pub(in crate::hir_codegen) fn record_cast(
        &mut self,
        key: cache_keys::CastCacheKey,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.caches.cast_cache.insert(key, value);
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

    /// Look up a previously-stored value at the same SSA GEP
    /// pointer for the current basic block. Returns `Some(V)` when
    /// the most recent store to `gep` carried `V` and no aliasing
    /// event has happened since (block change, call, store to a
    /// different SSA GEP). The returned value is the **storage-typed**
    /// payload — callers that work in HIR-typed values must run it
    /// through [`crate::hir_codegen::array_storage::narrow_to_hir`].
    pub(in crate::hir_codegen) fn cached_gep_value(
        &mut self,
        gep: inkwell::values::PointerValue<'ctx>,
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        use inkwell::values::AsValueRef;
        if self.rotate_caches_for_current_block() {
            return None;
        }
        let key = gep.as_value_ref() as u64;
        self.state.caches.gep_value_cache.get(&key).copied()
    }

    /// Record the storage-typed value `value` as the most recent
    /// content of `gep` after a **store** in the current basic
    /// block, and conservatively invalidate every other GEP-value
    /// entry. Same-SSA-pointer reads after this call hit the cache;
    /// reads through any other SSA GEP must reload — they could
    /// numerically alias `gep` and pre-store stale values would now
    /// be wrong.
    pub(in crate::hir_codegen) fn record_gep_value(
        &mut self,
        gep: inkwell::values::PointerValue<'ctx>,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        use inkwell::values::AsValueRef;
        self.rotate_caches_for_current_block();
        let key = gep.as_value_ref() as u64;
        // Invalidate every entry that isn't `gep` — see the field's
        // doc on `gep_value_cache` for why a store to a different
        // SSA GEP must clear unrelated entries.
        self.state
            .caches
            .gep_value_cache
            .retain(|&existing, _| existing == key);
        self.state.caches.gep_value_cache.insert(key, value);
    }

    /// Seed the GEP store-forwarding cache from a freshly emitted
    /// **load**, without invalidating the entries for other SSA
    /// GEPs. Two reads of distinct SSA pointers don't conflict —
    /// the load doesn't change memory, so existing cached values
    /// for other GEPs remain valid.
    pub(in crate::hir_codegen) fn seed_gep_value_from_load(
        &mut self,
        gep: inkwell::values::PointerValue<'ctx>,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        use inkwell::values::AsValueRef;
        self.rotate_caches_for_current_block();
        let key = gep.as_value_ref() as u64;
        self.state.caches.gep_value_cache.insert(key, value);
    }

    /// Drop every entry in the GEP store-forwarding cache. Called
    /// after a write whose target's address could alias a previously
    /// cached `arr[i]` address — `Field` / `Deref` writes, where we
    /// don't have the alias analysis to prove disjointness. Other
    /// caches (local-load, heap-ptr, GEP CSE, arith) stay live —
    /// only memory contents may have changed, not the SSA value-
    /// identities those caches track.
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
        gep: inkwell::values::PointerValue<'ctx>,
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        use inkwell::values::AsValueRef;
        if self.rotate_caches_for_current_block() {
            return None;
        }
        let key = gep.as_value_ref() as u64;
        self.state.caches.field_load_cache.get(&key).copied()
    }

    /// Seed the field-load cache from a freshly emitted field **load**.
    /// `value` is HIR-typed (the field path loads at `map(result_ty)`),
    /// so a cache hit returns it directly with no narrow. Read-only
    /// forwarding — never called on a store — so it cannot cache a value
    /// the store path would have to widen.
    pub(in crate::hir_codegen) fn seed_field_load(
        &mut self,
        gep: inkwell::values::PointerValue<'ctx>,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        use inkwell::values::AsValueRef;
        self.rotate_caches_for_current_block();
        let key = gep.as_value_ref() as u64;
        self.state.caches.field_load_cache.insert(key, value);
    }

    /// Cache lookup for the heap-buffer pointer behind `slot`.
    ///
    /// First consults the function-scoped cache: entries there were
    /// established at entry-block defs and dominate every BB in the
    /// function, so they're valid regardless of the current block.
    /// Falls back to the per-block cache for non-entry defs.
    pub(in crate::hir_codegen) fn cached_heap_ptr(
        &mut self,
        slot: HeapPtrSlot,
    ) -> Option<PointerValue<'ctx>> {
        if let Some(p) = self.state.caches.heap_ptr_cache_fn.get(&slot).copied() {
            return Some(p);
        }
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.caches.heap_ptr_cache.get(&slot).copied()
    }

    /// Per-block cache update only — used after a lazy
    /// `load ptr, ptr %slot` that picked up the heap pointer at an
    /// arbitrary access site. The def BB may be any control-flow
    /// branch (if.then, loop body, etc.) that does not dominate
    /// later uses, so the value is cached only for the current BB.
    pub(in crate::hir_codegen) fn record_heap_ptr(
        &mut self,
        slot: HeapPtrSlot,
        value: PointerValue<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.caches.heap_ptr_cache.insert(slot, value);
    }

    /// Cache update for **dominator-stable** heap pointers — the
    /// value's def site is guaranteed to dominate every subsequent
    /// use of `slot` in the function. The caller must hold this
    /// invariant; `lower_variable_decl` is the canonical site (a
    /// `let arr = malloc()` at any lexical scope dominates every
    /// later use of `arr` in well-formed Axle, since sema's scoping
    /// rejects use-before-decl outside the introducing scope).
    ///
    /// The value lands in BOTH the per-block cache and the
    /// function-scoped cache, so subsequent accesses across BBs hit
    /// the fn-scope entry directly without re-loading the alloca.
    /// Re-assignments through `Assign(Local(_), _)` invalidate via
    /// `invalidate_heap_ptr`; alias-leaking calls clear via
    /// `clear_local_load_cache`. Both correctly tear down the
    /// fn-scope cache when the dominance assumption no longer holds.
    pub(in crate::hir_codegen) fn record_heap_ptr_dominator_stable(
        &mut self,
        slot: HeapPtrSlot,
        value: PointerValue<'ctx>,
    ) {
        // The fn-scoped entry is returned in *every* later basic block
        // (`cached_heap_ptr` consults it before any rotation), so the
        // caller's dominance promise is load-bearing: a value whose def
        // does not dominate a later use would be forwarded into a
        // dominator-disjoint block → use-before-def / miscompile. A full
        // dominator-tree check needs the use sites, which are not known at
        // record time; structured control flow + sema's use-before-decl
        // rejection supply the rest. The one condition cheaply checkable
        // here — and the only way the promise breaks by a codegen bug
        // rather than by valid nested scoping — is that the value belongs
        // to the function currently being emitted: a def from another (or
        // a detached) function can never dominate a use here. Turn that
        // documented footgun into a debug-caught contract.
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

    /// Drop the cached heap-buffer pointer for `slot` after a write
    /// through the same alloca. A `local = otherArr` style assignment
    /// invalidates any prior buffer pointer for that local; the next
    /// `arr[i]` access must reload to observe the new buffer.
    pub(in crate::hir_codegen) fn invalidate_heap_ptr(&mut self, slot: HeapPtrSlot) {
        self.state.caches.heap_ptr_cache.remove(&slot);
        self.state.caches.heap_ptr_cache_fn.remove(&slot);
    }

    /// Look up a previously-emitted GEP whose `(base, index,
    /// elem_ty, shape)` operands match. Returns the cached pointer
    /// when the cache is fresh for the current block; `None` after
    /// a block change.
    pub(in crate::hir_codegen) fn cached_gep(
        &mut self,
        key: cache_keys::GepCacheKey,
    ) -> Option<PointerValue<'ctx>> {
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.caches.gep_cache.get(&key).copied()
    }

    /// Record a freshly-emitted GEP so the next access with the
    /// same operands in the same block reuses the SSA pointer.
    pub(in crate::hir_codegen) fn record_gep(
        &mut self,
        key: cache_keys::GepCacheKey,
        value: PointerValue<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.caches.gep_cache.insert(key, value);
    }
}

/// Witness for [`ProgramCodegen::record_heap_ptr_dominator_stable`]: a
/// dominator-stable heap pointer must be a value of the function
/// currently being emitted (the one owning `entry_block`). Returns
/// `true` (assumed valid) when the value carries no defining instruction
/// — a parameter / global / constant, which trivially dominates every
/// block — or when either block is detached and cannot be compared; the
/// check only *rejects* a def that provably belongs to a different
/// function. Referenced from a `debug_assert!`, so it is compiled in all
/// profiles but only evaluated in debug builds.
fn dominator_stable_def_in_current_fn<'a>(
    value: PointerValue<'a>,
    entry_block: Option<inkwell::basic_block::BasicBlock<'a>>,
) -> bool {
    let (Some(inst), Some(entry)) = (value.as_instruction(), entry_block) else {
        return true;
    };
    match (
        inst.get_parent().and_then(|bb| bb.get_parent()),
        entry.get_parent(),
    ) {
        (Some(def_fn), Some(entry_fn)) => def_fn == entry_fn,
        _ => true,
    }
}
