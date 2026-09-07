//! The **address** half of the block-scoped caches: a GEP's SSA identity, the
//! value most recently stored through it, a field load forwarded from one, and
//! the heap-buffer pointer behind a slot.
//!
//! Split from [`super::cache_api`], which holds the mechanism and the **value**
//! caches (a local load, an arith result, a cast). The line is the one
//! `invalidate_loads_through_buffer` already draws: a write through a known
//! buffer changes what the memory holds, so the value caches go and the
//! pointer ones stay — the buffer's SSA identity did not move.
//!
//! Every read here goes through [`super::cache_api`]'s `cached_in` /
//! `record_in`, so the block rotation happens before the lookup exactly as it
//! does on the value side. The three that do not are the three with a body of
//! their own, each stating why.

use super::cache_keys;
use super::emit_state::HeapPtrSlot;
use super::ProgramCodegen;
use inkwell::values::PointerValue;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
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
        self.cached_in(&Self::ssa_key(gep), |c| &c.gep_value_cache)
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
        self.cached_in(&Self::ssa_key(gep), |c| &c.field_load_cache)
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
        self.record_in(Self::ssa_key(gep), value, |c| &mut c.field_load_cache);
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
        // A fn-scoped entry is returned in every later block, before any
        // rotation, so the caller's dominance promise is what stops a value
        // being forwarded into a block its def does not reach. The full check
        // needs the use sites, which record time does not have; what it does
        // have is the one condition a codegen bug breaks and valid nesting
        // never does — the value belongs to the function being emitted.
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
