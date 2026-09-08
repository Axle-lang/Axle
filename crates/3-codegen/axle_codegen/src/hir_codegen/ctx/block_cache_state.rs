//! `BlockCaches` — the cache *shape*, beside the registry that rotates it.
//!
//! # Why it lives here and not on `EmitState`
//!
//! [`super::block_caches`] owns the two enumerations that decide when each of
//! these fields is emptied: `rotate_for_new_block` for the per-block ones,
//! `clear_all_fn_scope_caches` for the function-scoped ones. Those lists are
//! exhaustive by hand — a field added to the struct and forgotten in the
//! enumeration is a stale entry served into a dominator-disjoint block, which
//! is a miscompile with no diagnostic.
//!
//! The struct sits beside those lists so a field and the line that clears it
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

use inkwell::basic_block::BasicBlock;
use inkwell::values::{BasicValueEnum, PointerValue};

use axle_codegen_kernel::{BlockScoped, FnScoped, ScopedCacheSet};

use super::cache_keys::{ArithCacheKey, CastCacheKey, GepCacheKey};
use super::emit_state::HeapPtrSlot;
use inkwell::values::InstructionValue;
use inkwell::values::IntValue;

/// Per-block + per-function caches that speed up -O0 IR by mirroring
/// what mem2reg / GVN do at -O1+. Reset between functions via
/// [`Self::reset`]; the per-block sub-caches additionally rotate
/// when the builder moves to a fresh basic block.
pub(crate) struct BlockCaches<'ctx> {
    /// Per-basic-block load cache for `Local` reads.
    pub(crate) local_load_cache: BlockScoped<HashMap<u32, BasicValueEnum<'ctx>>>,
    /// Per-basic-block heap-pointer cache for indexed reads of
    /// `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` / `ArenaRef<T>`.
    pub(crate) heap_ptr_cache: BlockScoped<HashMap<HeapPtrSlot, PointerValue<'ctx>>>,
    /// `BasicBlock` the block-scoped caches are valid for; a builder move to
    /// another block invalidates them.
    pub(crate) load_cache_block: Option<BasicBlock<'ctx>>,
    /// Function-scoped heap-pointer cache for entries defined in
    /// the function's entry BB (so they dominate every use site).
    pub(crate) heap_ptr_cache_fn: FnScoped<HashMap<HeapPtrSlot, PointerValue<'ctx>>>,
    /// Host cache size, emitted once in the entry block — `mem::prefetch`.
    pub(crate) llc_bytes: FnScoped<Option<IntValue<'ctx>>>,
    /// Per-basic-block GEP CSE cache.
    pub(crate) gep_cache: BlockScoped<HashMap<GepCacheKey, PointerValue<'ctx>>>,
    /// Per-basic-block GEP store-forwarding cache.
    ///
    /// The key is the SSA identity of the GEP pointer
    /// (`gep.as_value_ref() as u64`). This is sound because no cached
    /// instruction is erased before the cache is invalidated: the only
    /// `erase_from_basic_block` on this path concerns pending `store`s
    /// (`record_pending_local_store`), never the GEP pointers keyed
    /// here, so a key's backing address is never freed-then-recycled
    /// while its entry is live. The cache is block-scoped and broadly
    /// invalidated (block rotation, aliasing calls,
    /// `invalidate_all_gep_values`), so a stale identity cannot survive
    /// into a later block.
    pub(crate) gep_value_cache: BlockScoped<HashMap<u64, BasicValueEnum<'ctx>>>,
    /// Per-basic-block **field**-load CSE (`obj.field` read forwarding),
    /// keyed by the field GEP's SSA identity. Distinct from
    /// `gep_value_cache` on purpose: it holds the value at its **HIR
    /// type** (the field path loads at `map(result_ty)` with no
    /// storage/narrow round-trip), so sharing that storage-typed cache
    /// would read a field back at the wrong width. Read-only (seeded from
    /// a load, never a store); invalidation regime documented on the
    /// `cached_field_load` / `seed_field_load` / `invalidate_all_gep_values`
    /// methods (block rotation, aliasing call, `Field`/`Deref` store).
    pub(crate) field_load_cache: BlockScoped<HashMap<u64, BasicValueEnum<'ctx>>>,
    /// Per-basic-block arithmetic CSE.
    pub(crate) arith_cache: BlockScoped<HashMap<ArithCacheKey, BasicValueEnum<'ctx>>>,
    /// Per-basic-block CSE for *single-operand* casts
    /// (`sext` / `zext` / `trunc`). A pure cast of the same SSA
    /// source to the same destination width always produces the
    /// same SSA result; without this cache the GEP-index widening
    /// emits two `sext i32 %i to i64` for `arr[i] + brr[i]` because
    /// the two GEPs lower independently.
    pub(crate) cast_cache: BlockScoped<HashMap<CastCacheKey, BasicValueEnum<'ctx>>>,
    /// `LocalId.0` → its most recent `store` instruction. A new
    /// store to the same slot erases this one when no intercalated
    /// real load / alias-leaking call / block transition has
    /// invalidated the entry — the prior store was consumed only by
    /// the `local_load_cache` store-forward, not by any LLVM load.
    pub(crate) pending_local_stores: BlockScoped<HashMap<u32, InstructionValue<'ctx>>>,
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
    pub(crate) array_arg_spill_cache: BlockScoped<HashMap<axle_hir::HirNodeId, PointerValue<'ctx>>>,
}

impl<'ctx> Default for BlockCaches<'ctx> {
    /// Pre-size every cache to a small power-of-two so the first
    /// dozen inserts in each fresh function avoid the `HashMap`
    /// grow + rehash. Empty `HashMap::new()` allocates lazily on the
    /// first insert and then rehashes twice before settling — paying
    /// 64 buckets up front is a few hundred bytes per function and
    /// trades one alloc for none in the hot codegen path.
    fn default() -> Self {
        /// Buckets pre-allocated per per-function cache: a small
        /// power-of-two chosen so the first dozen inserts avoid the
        /// `HashMap` grow + rehash (see the doc above).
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
        }
    }
}

impl<'ctx> BlockCaches<'ctx> {
    /// Every cache, registered with the scope its field declares.
    ///
    /// This is the one list left, and it is next to the declarations rather
    /// than at the invalidation points: a field wrapped `BlockScoped` says
    /// where its entries die, and this hands the set the wrapper rather than
    /// re-deciding. Two enumerations became one, and the one that remains is
    /// **testable** — `ScopedCacheSet::live_entries` counts what is held, so a
    /// cache missing below is a cache still full after an invalidation, which
    /// is a number rather than a name somebody has to notice is absent.
    ///
    /// `load_cache_block` is not here on purpose: it is not a cache but the
    /// block the block-scoped ones are valid *for*, and rotation sets it
    /// rather than clearing it.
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
