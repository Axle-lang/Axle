//! `BlockCaches` — the cache *shape*, beside the registry that rotates it.
//!
//! # Why it lives here and not on `EmitState`
//!
//! [`super::block_caches`] owns the two entries that empty these fields:
//! `rotate_for_new_block` for the per-block ones, `clear_for_alias_leaking_call`
//! for the function-scoped ones. Neither list is kept by hand: the scope is the
//! wrapper each field is declared with and `BlockCaches::scoped` registers the
//! lot once, so a new field cannot be forgotten by a flush.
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

/// Per-block and per-function caches that stand in for what mem2reg / GVN do
/// at -O2+. The per-block ones rotate when the builder moves to a fresh block.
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
    /// Per-basic-block GEP store-forwarding cache, keyed by the GEP pointer's
    /// SSA identity. Sound because no keyed instruction is erased while its
    /// entry lives: the only `erase_from_basic_block` on this path concerns
    /// pending `store`s, never the GEPs, so an identity is never recycled.
    pub(crate) gep_value_cache: BlockScoped<HashMap<SsaId, Value<'ctx>>>,
    /// Per-basic-block `obj.field` read forwarding, keyed by the field GEP's
    /// SSA identity. Apart from `gep_value_cache` because it holds the value at
    /// its **HIR type**; sharing the storage-typed cache would read a field back
    /// at the wrong width. Seeded from loads only; invalidation is documented on
    /// `invalidate_all_gep_values`.
    pub(crate) field_load_cache: BlockScoped<HashMap<SsaId, Value<'ctx>>>,
    /// Per-basic-block arithmetic CSE.
    pub(crate) arith_cache: BlockScoped<HashMap<ArithCacheKey, Value<'ctx>>>,
    /// Per-basic-block CSE for single-operand casts (`sext` / `zext` /
    /// `trunc`); without it `arr[i] + brr[i]` widens `i` twice, the two GEPs
    /// lowering independently.
    pub(crate) cast_cache: BlockScoped<HashMap<CastCacheKey, Value<'ctx>>>,
    /// `LocalId.0` → its most recent `store`. A new store to the slot erases it
    /// unless a real load, an alias-leaking call or a block change intervened:
    /// only the `local_load_cache` forward consumed it, not an LLVM load.
    pub(crate) pending_local_stores: BlockScoped<HashMap<u32, Instruction<'ctx>>>,
    /// Per-basic-block cache of `expr::args::array_arg_pointer`'s spill: the
    /// entry alloca backing a computed static-array argument, keyed by the
    /// argument's `HirNodeId`. A node lowered twice in one block (a transform
    /// can clone a subtree without minting fresh ids) reuses the first spill.
    /// Sound because the alloca dominates every block and nothing else writes
    /// through it; rotation and alias-leaking calls still flush it.
    pub(crate) array_arg_spill_cache: BlockScoped<HashMap<HirNodeId, Pointer<'ctx>>>,
    /// Per-function memo of the unwind arm emitted for a [`CleanupSetId`].
    ///
    /// **Not a value cache, and not in [`Self::scoped`]**: no call can
    /// invalidate which block an arm lives in. Its scope is the function, which
    /// replacing the whole [`BlockCaches`] already gives it. Entries name blocks
    /// of the function being emitted, reached only from sites `drop_insertion`
    /// proved replay the same list.
    unwind_arms: HashMap<CleanupSetId, SharedArm<'ctx>>,
}

impl<'ctx> Default for BlockCaches<'ctx> {
    fn default() -> Self {
        /// Buckets pre-allocated per cache, trading one allocation up front for
        /// the rehashing a lazily grown map pays on the codegen hot path.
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

    /// Every cache, registered with the scope its field declares: the one list,
    /// beside the declarations. `ScopedCacheSet::live_entries` makes a missing
    /// cache visible as one still full after an invalidation.
    ///
    /// `load_cache_block` is absent because it is the block the block-scoped
    /// caches are valid *for*, which rotation sets rather than clears;
    /// `unwind_arms` because its scope is the function.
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
