//! `BlockCaches` — the cache *shape*, beside the registry that rotates it.
//!
//! # Why it lives here and not on `EmitState`
//!
//! [`super::block_caches`] owns the two entries that decide when each of these
//! fields is emptied: `rotate_for_new_block` for the per-block ones,
//! `clear_for_alias_leaking_call` for the function-scoped ones. Neither list is
//! kept by hand — the scope is the wrapper each field is declared with, and
//! `BlockCaches::scoped` registers the lot once — so a cache cannot be omitted
//! from a flush by a field added to the struct and forgotten beside one: the
//! registration is what the registry asks, and it is counted.
//!
//! The struct sits beside the registry so a field and the line that clears it
//! are one `Read` apart, rather than a pairing kept from memory.
//!
//! # Entry / exit invariants
//!
//! Entry: a fresh [`BlockCaches`] is empty and its `load_cache_block` sentinel
//! is `None`, so the first lookup rotates before it can serve anything. Exit:
//! every cached value names an instruction of the function being emitted, in a
//! block that dominates its use — the promise `record_heap_ptr_dominator_stable`
//! documents and the registry enforces.

use std::collections::HashMap;

use axle_hir::{CleanupSetId, HirNodeId};

use axle_codegen_kernel::caches::{BlockScoped, FnScoped, ScopedCacheSet, SsaId};
use axle_codegen_kernel::ir::{Block, Instruction, Int, Pointer, Value};

use super::cache_keys::{ArithCacheKey, CastCacheKey, GepCacheKey};
use crate::hir_codegen::ctx::emit_state::HeapPtrSlot;

/// Where a failing site finds what failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureSource {
    /// The runtime's per-thread slot: the callee raised through `__axle_throw`
    /// and returned normally.
    RuntimeSlot,
    /// The frame's failure record: the callee returned the failure tag and wrote
    /// its payload there, leaving the runtime slot untouched.
    Record,
}

/// An unwind arm already emitted for a cleanup set, and what a later site checks
/// before branching to it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SharedArm<'ctx> {
    /// The cold block that replays the set.
    pub(crate) block: Block<'ctx>,
    /// How many cleanup statements the arm replays.
    pub(crate) cleanup_len: usize,
    /// Where the arm takes the failure from. Two sites of one set that ask
    /// different questions (the runtime slot, a failure record) cannot share
    /// the block that reads the answer.
    pub(crate) source: FailureSource,
}

/// Per-block + per-function caches that speed up -O0 IR by mirroring
/// what mem2reg / GVN do at -O2+. Reset between functions via
/// [`Self::reset`]; the per-block sub-caches additionally rotate
/// when the builder moves to a fresh basic block.
pub(crate) struct BlockCaches<'ctx> {
    /// Per-basic-block load cache for `Local` reads.
    pub(crate) local_load_cache: BlockScoped<HashMap<u32, Value<'ctx>>>,
    /// Per-basic-block heap-pointer cache for indexed reads of
    /// `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` / `ArenaRef<T>`.
    pub(crate) heap_ptr_cache: BlockScoped<HashMap<HeapPtrSlot, Pointer<'ctx>>>,
    /// The block the block-scoped caches are valid for; a builder move to
    /// another block invalidates them.
    pub(crate) load_cache_block: Option<Block<'ctx>>,
    /// Function-scoped heap-pointer cache for entries defined in
    /// the function's entry BB (so they dominate every use site).
    pub(crate) heap_ptr_cache_fn: FnScoped<HashMap<HeapPtrSlot, Pointer<'ctx>>>,
    /// Host cache size, emitted once in the entry block — `mem::prefetch`.
    pub(crate) llc_bytes: FnScoped<Option<Int<'ctx>>>,
    /// Per-basic-block GEP CSE cache.
    pub(crate) gep_cache: BlockScoped<HashMap<GepCacheKey, Pointer<'ctx>>>,
    /// Per-basic-block GEP store-forwarding cache.
    ///
    /// The key is the SSA identity of the GEP pointer (`gep.ssa_id()`).
    /// This is sound because no cached instruction is erased before the
    /// cache is invalidated: the only
    /// `erase_from_basic_block` on this path concerns pending `store`s
    /// (`record_pending_local_store`), never the GEP pointers keyed
    /// here, so a key's backing address is never freed-then-recycled
    /// while its entry is live. The cache is block-scoped and broadly
    /// invalidated (block rotation, aliasing calls,
    /// `invalidate_all_gep_values`), so a stale identity cannot survive
    /// into a later block.
    pub(crate) gep_value_cache: BlockScoped<HashMap<SsaId, Value<'ctx>>>,
    /// Per-basic-block **field**-load CSE (`obj.field` read forwarding),
    /// keyed by the field GEP's SSA identity. Distinct from
    /// `gep_value_cache` on purpose: it holds the value at its **HIR
    /// type** (the field path loads at `map(result_ty)` with no
    /// storage/narrow round-trip), so sharing that storage-typed cache
    /// would read a field back at the wrong width. Read-only (seeded from
    /// a load, never a store); invalidation regime documented on the
    /// `cached_field_load` / `seed_field_load` / `invalidate_all_gep_values`
    /// methods (block rotation, aliasing call, `Field`/`Deref` store).
    pub(crate) field_load_cache: BlockScoped<HashMap<SsaId, Value<'ctx>>>,
    /// Per-basic-block arithmetic CSE.
    pub(crate) arith_cache: BlockScoped<HashMap<ArithCacheKey, Value<'ctx>>>,
    /// Per-basic-block CSE for *single-operand* casts
    /// (`sext` / `zext` / `trunc`). A pure cast of the same SSA
    /// source to the same destination width always produces the
    /// same SSA result; without this cache the GEP-index widening
    /// emits two `sext i32 %i to i64` for `arr[i] + brr[i]` because
    /// the two GEPs lower independently.
    pub(crate) cast_cache: BlockScoped<HashMap<CastCacheKey, Value<'ctx>>>,
    /// `LocalId.0` → its most recent `store` instruction. A new
    /// store to the same slot erases this one when no intercalated
    /// real load / alias-leaking call / block transition has
    /// invalidated the entry — the prior store was consumed only by
    /// the `local_load_cache` store-forward, not by any LLVM load.
    pub(crate) pending_local_stores: BlockScoped<HashMap<u32, Instruction<'ctx>>>,
    /// Per-basic-block cache for `expr::args::array_arg_pointer`'s
    /// non-lvalue spill: the entry alloca backing a computed (not
    /// `Local` / `Param`) static-array argument, keyed by the
    /// argument's `HirNodeId`. If the exact same expression node is
    /// ever lowered a second time in the same block — a transform pass
    /// can clone a subtree without minting fresh `HirNodeId`s
    /// (`auto_vectorize`'s documented duplication contract is the one
    /// place this already happens elsewhere in the pipeline) — this
    /// reuses the first spill instead of allocating + storing again.
    /// Sound regardless of why the repeat happened: the alloca lives
    /// in the entry block (it dominates every block) and nothing else
    /// ever writes through it, so the cached pointer stays valid for
    /// as long as the cache entry itself does; block rotation and an
    /// alias-leaking call still flush it defensively, same as
    /// `gep_value_cache`.
    pub(crate) array_arg_spill_cache: BlockScoped<HashMap<HirNodeId, Pointer<'ctx>>>,
    /// Per-function memo of the unwind arm emitted for a cleanup set —
    /// [`CleanupSetId`] → the cold block that replays it.
    ///
    /// **Not a value cache, and not in [`Self::scoped`]**: a block is not a
    /// value and no call can invalidate which block an arm lives in, so neither
    /// a block rotation nor an alias-leaking call has anything to say about it.
    /// Its scope is the function, which `reset_per_function_state` already gives
    /// it by replacing the whole [`BlockCaches`].
    ///
    /// Entry: empty. Exit: an entry names a block of the function being emitted,
    /// reached only from sites `drop_insertion` proved replay the same list.
    unwind_arms: HashMap<CleanupSetId, SharedArm<'ctx>>,
}

impl<'ctx> Default for BlockCaches<'ctx> {
    fn default() -> Self {
        /// Buckets pre-allocated per cache: `HashMap::new` allocates lazily and
        /// rehashes as it grows, so paying them up front trades one allocation
        /// for none on the codegen hot path.
        const CACHE_PRESIZE_BUCKETS: usize = 64;
        Self {
            local_load_cache: BlockScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            heap_ptr_cache: BlockScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            load_cache_block: None,
            heap_ptr_cache_fn: FnScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            llc_bytes: FnScoped(None),
            gep_cache: BlockScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            gep_value_cache: BlockScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            field_load_cache: BlockScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            arith_cache: BlockScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            cast_cache: BlockScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            pending_local_stores: BlockScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            array_arg_spill_cache: BlockScoped(HashMap::with_capacity(CACHE_PRESIZE_BUCKETS)),
            unwind_arms: HashMap::new(),
        }
    }
}

impl<'ctx> BlockCaches<'ctx> {
    /// The arm emitted for `set` earlier in this function, if any.
    pub(crate) fn unwind_arm(&self, set: CleanupSetId) -> Option<SharedArm<'ctx>> {
        self.unwind_arms.get(&set).copied()
    }

    /// Record the arm `set` was emitted into, for the sites that follow.
    pub(crate) fn remember_unwind_arm(&mut self, set: CleanupSetId, arm: SharedArm<'ctx>) {
        self.unwind_arms.insert(set, arm);
    }

    /// Every cache, registered with the scope its field declares.
    ///
    /// The one list of caches, next to the declarations rather than at the
    /// invalidation points: a field wrapped `BlockScoped` says where its
    /// entries die, and this hands the set the wrapper rather than re-deciding.
    /// It is **testable** — `ScopedCacheSet::live_entries` counts what is held,
    /// so a cache missing below is a cache still full after an invalidation.
    ///
    /// `load_cache_block` is not here on purpose: it is not a cache but the
    /// block the block-scoped ones are valid *for*, and rotation sets it
    /// rather than clearing it. `unwind_arms` is not here either — see its own
    /// doc: its scope is the function, and neither flush has an answer for it.
    pub(crate) fn scoped(&mut self) -> ScopedCacheSet<'_> {
        let mut set = ScopedCacheSet::new();
        set.add(&mut self.local_load_cache)
            .add(&mut self.heap_ptr_cache)
            .add(&mut self.gep_cache)
            .add(&mut self.gep_value_cache)
            .add(&mut self.field_load_cache)
            .add(&mut self.arith_cache)
            .add(&mut self.cast_cache)
            .add(&mut self.pending_local_stores)
            .add(&mut self.array_arg_spill_cache)
            .add(&mut self.heap_ptr_cache_fn)
            .add(&mut self.llc_bytes);
        set
    }
}
