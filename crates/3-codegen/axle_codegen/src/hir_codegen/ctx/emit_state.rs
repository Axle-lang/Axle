//! Per-function ephemeral codegen state and the side-table types
//! it carries.
//!
//! These fields are kept on a dedicated struct (rather than directly on
//! [`super::program_codegen::ProgramCodegen`]) so:
//!
//! 1. `emit_function` resets them through a single `Default::default()`
//!    swap rather than reaching into half a dozen scattered fields.
//! 2. The state shape is named, documented, and constructible in
//!    isolation — useful for unit-testing helpers that depend on it.
//!
//! `EmitState` is held as a sub-field of `ProgramCodegen` (`cg.state`)
//! and split into three thematic sub-structs: downstream call sites
//! read `cg.state.bindings.locals`, `cg.state.scopes.loop_stack`,
//! `cg.state.caches.local_load_cache`, etc.

use super::cache_keys::{ArithCacheKey, CastCacheKey, GepCacheKey};
use super::ProgramCodegen;
use crate::hir_codegen::alloc::arena_inline::ChunkSlots;
use crate::hir_codegen::optimization::lifetime::LifetimeSlot;
use crate::hir_codegen::slot;
use axle_codegen_kernel::DenseMap;
use inkwell::basic_block::BasicBlock;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use std::collections::HashMap;

/// Sentinel stored in [`BindingState::local_index`] for a `LocalId.0`
/// that has no matching `HirLocal` in the current function's table —
/// `current_local` returns `None` for it. `u32::MAX` is unreachable as
/// a real `f.locals` position (a function with 2³²−1 locals is barred
/// far earlier by `MAX_FUNCTION_PARAMS` / size limits).
pub(crate) const LOCAL_INDEX_NONE: u32 = u32::MAX;

/// Break/continue targets for the currently-enclosing loop.
///
/// `cleanup_depth` snapshots `current_cleanup_depth()` at the moment
/// the loop is pushed. `lower_break` / `lower_continue` use it as the
/// floor for `emit_cleanups_above_depth`, so any cleanup pushed inside
/// the loop body (e.g. a `synchronized` mutex unlock) is emitted
/// before the unconditional branch out of the loop.
#[derive(Clone, Copy)]
pub(crate) struct LoopContext<'ctx> {
    pub(crate) continue_block: BasicBlock<'ctx>,
    pub(crate) break_block: BasicBlock<'ctx>,
    pub(crate) cleanup_depth: usize,
    /// Snapshot of `defer_stack` total length (sum of frame
    /// lengths) at loop entry. `lower_break` / `lower_continue`
    /// flush every deferred statement registered above this floor
    /// so the deferred bodies fire on the way out of the loop,
    /// matching the runtime contract of `defer`.
    pub(crate) defer_depth: usize,
    /// Snapshot of `owned_ffi_strings` length at loop entry. Break
    /// and continue free every owned `AxleString` registered inside
    /// the body before branching out.
    pub(crate) ffi_string_depth: usize,
    /// Snapshot of `finally_stack` length at loop entry. `break` /
    /// `continue` run the `finally` body of every try-construct
    /// registered inside the loop body (above this floor) before
    /// branching out, so a `finally` nested in the loop fires on exit.
    pub(crate) finally_depth: usize,
    /// `Some(mark)` when the loop's body was stamped
    /// `HirLoopMeta::arena_per_iteration = true` by sema's
    /// `analysis::loop_arena_scope`. The runtime `mark` value is
    /// emitted at body entry ; every exit edge (break / continue /
    /// fall-through) calls `axle_arena_reset_to_mark(mark, …)` to
    /// rewind the bump allocator to its pre-iteration state.
    pub(crate) arena_mark: Option<inkwell::values::IntValue<'ctx>>,
}

/// LLVM-side cleanup action emitted before any function-exit
/// terminator — a release operation that must run on every exit path
/// (normal return, `break` / `continue` out of a loop, and the unwind
/// chain on `throw`). The dispatcher in `ctx::cleanup::dispatch` is
/// exhaustive (CONV-003), so a new variant is a compile error until it
/// is handled. Owned-`AxleString` frees live on
/// `ScopeStacks::owned_ffi_strings` (function-scoped, not
/// block-scoped — see that field's doc).
#[derive(Clone, Copy)]
pub(crate) enum Cleanup<'ctx> {
    MutexUnlock(PointerValue<'ctx>),
}

/// Identifies the alloca slot a heap-pointer load reads from. Mirrors
/// the `Local` / `Param` dispatch in `mem::receiver_base_ptr` so the
/// cache key tracks the slot kind alongside its id.
#[derive(Hash, Eq, PartialEq, Clone, Copy, Debug)]
pub(crate) enum HeapPtrSlot {
    Local(u32),
    Param(u32),
}

/// Per-`try {…}` scope state kept on `EmitState` while
/// the try body is being lowered. The `throw` lowerer reads the
/// stack to decide whether to short-circuit into a dispatch BB or
/// fall back to the abort-via-runtime path. Cleared when the
/// `lower_try_catch` lowering pops its scope.
///
/// Implementation note: dispatch is a chained `i32` class-id compare
/// with no RTTI / runtime type-info globals. The id-set a catch
/// matches against is the expected class id plus its transitive
/// subclass closure (stamped by sema), so `catch e : Exception`
/// catches every subclass. Throws that escape via a function call
/// are caught too — the polling model checks `axle_has_exception`
/// after each user call and routes a pending throw to the enclosing
/// dispatch. LLVM-native `invoke` / `landingpad` remains unused.
#[derive(Clone, Copy)]
pub(crate) struct TryScope<'ctx> {
    /// `i8*` slot holding the thrown exception's pointer payload —
    /// loaded by the catch handler to bind the catch variable.
    pub(crate) value_slot: PointerValue<'ctx>,
    /// `i32` slot holding the thrown exception's static
    /// `TypeId.0` — read by the dispatch chain to pick a handler.
    pub(crate) class_slot: PointerValue<'ctx>,
    /// First BB of the dispatch chain. `throw` statements inside
    /// the try body branch here after writing to the slots.
    pub(crate) dispatch_bb: BasicBlock<'ctx>,
    /// Snapshot of `EmitState::cleanup_stack` total depth (sum of
    /// all frame lengths) at the moment this try-scope was pushed.
    /// Unwind paths targeting this scope must emit cleanups
    /// strictly *above* this depth — i.e. the ones registered
    /// inside the try body — so that `synchronized` blocks
    /// englobing the try fire their unlock at function exit (or
    /// at their own normal-fall-through), not at every routed
    /// throw. See `emit_cleanups_above_depth`.
    pub(crate) cleanup_depth: usize,
    /// Snapshot of `finally_stack` length at the moment this try-scope
    /// was pushed (after this construct's own `finally` frame, if any).
    /// A `throw` routed to this scope emits the `finally` bodies
    /// registered strictly above this depth — those of inner
    /// constructs being abandoned (e.g. a throw escaping a catch body
    /// whose own try-scope was already popped). See
    /// `emit_finallies_above_depth`.
    pub(crate) finally_depth: usize,
}

impl<'ctx> TryScope<'ctx> {
    /// Persist `(value, class_id)` into this scope's allocas and
    /// branch to its dispatch BB. The canonical "route this throw
    /// into the matching catch" sequence — used by direct in-scope
    /// `throw`, by the post-call polling unwind path, and by the
    /// rethrow tail when an outer try-scope is on the stack.
    pub(in crate::hir_codegen) fn store_and_branch<'hir>(
        &self,
        cg: &ProgramCodegen<'ctx, 'hir>,
        value: PointerValue<'ctx>,
        class_id: inkwell::values::IntValue<'ctx>,
    ) -> Result<(), crate::error::CodegenError> {
        cg.ir().store(self.value_slot, value)?;
        cg.ir().store(self.class_slot, class_id)?;
        cg.ir().br(self.dispatch_bb)?;
        Ok(())
    }
}

/// Per-function bindings + class/method context. Reset by
/// `BindingState::reset()` between functions.
#[derive(Default)]
pub(crate) struct BindingState<'ctx> {
    /// `TypeId.0` of the class whose method/ctor/dtor body is being
    /// lowered, or `None` for a free function. Set from
    /// `f.kind.class()` at the start of `emit_body`.
    pub(crate) current_class: Option<u32>,
    /// `ParamId.0` of the implicit `self`, `None` outside methods.
    /// Consumed by `aggregates::self_expr` — keeps lowering free of
    /// the hardcoded `ParamId(0)` assumption.
    pub(crate) current_self: Option<u32>,
    /// Floating-point precision contract of the function currently
    /// being emitted. Set from `f.fp_mode` at the start of
    /// `emit_body`; consulted by `optimization::fast_math::apply_to_*`
    /// at every `build_float_*` site to stamp the matching LLVM
    /// fast-math flag bundle. Default `Contract` matches `FpMode::default()`.
    pub(crate) current_fp_mode: axle_hir::FpMode,
    /// `LocalId.0` → its storage slot. Dense vec-backed map —
    /// `LocalId` / `ParamId` are monotone u32s produced by sema's
    /// `IdTable::next_local_id` / `next_param_id`, so a HashMap was
    /// paying probe-and-hash for what amounts to direct indexing.
    pub(crate) locals: DenseMap<slot::LocalSlot<'ctx>>,
    /// `ParamId.0` → its storage slot. Same dense-monotone story
    /// as [`Self::locals`].
    pub(crate) params: DenseMap<slot::ParamSlot<'ctx>>,
    /// `FunctionId` of the body currently being emitted, or `None`
    /// outside an active `emit_body` frame. Set at the start of
    /// `emit_body`; lets the lowering helpers look up the current
    /// function's `HirLocal[i]` directly via
    /// `cg.hir.functions[id.0 as usize].locals[..]` instead of
    /// duplicating the sema stamps (`slot_class`, `owns_ffi_string`,
    /// `static_buf_count`, …) onto per-function HashMap mirrors.
    pub(crate) current_fn_id: Option<axle_hir::FunctionId>,
    /// Dense positional index `LocalId.0 → position in f.locals`,
    /// rebuilt once per function at `emit_body` entry. This is **not**
    /// a CONV-004 fact mirror: it stores no stamped `HirLocal` field,
    /// only the *offset* into the HIR's own locals table, so
    /// `current_local(id)` is an O(1) `Vec` index rather than an O(L)
    /// linear scan on the per-expression hot path. `LOCAL_INDEX_NONE`
    /// marks a `LocalId.0` with no matching `HirLocal` (e.g. a
    /// match-pattern binder the HIR table never registered).
    pub(crate) local_index: Vec<u32>,
    /// Per-function arena-usage flag, mirrored from
    /// [`axle_hir::HirFunction::uses_arena`] at `emit_body` entry.
    pub(crate) current_fn_uses_arena: bool,
    /// The `axle_arena_mark` snapshot taken in this function's entry
    /// block when [`Self::current_fn_uses_arena`] is set, `None`
    /// otherwise. Every exit rewinds to it rather than freeing the
    /// whole chunk pool, so a callee cannot reclaim the arena objects
    /// its caller is still holding.
    ///
    /// An SSA value, not a CONV-004 fact mirror: it names an LLVM
    /// instruction produced during this emission, and no HIR field
    /// carries it. Emitting it in the entry block is what makes it
    /// dominate every exit, so no stack slot is needed.
    pub(crate) current_fn_arena_mark: Option<IntValue<'ctx>>,
    /// Entry-block `alloca` holding the arena bump **cursor** for this
    /// function's arena scope. The fast path bumps this slot instead of the
    /// `@axle_arena_cursor` thread-local, and the slow path
    /// (`axle_arena_alloc_slow`) writes it too, so `mem2reg` promotes the
    /// cursor to a register / φ across the whole loop and no thread-local
    /// store/reload lands on the hot path. The global is refreshed from the
    /// slot only where another frame observes it — before a call
    /// (`ProgramCodegen::sync_arena_cursor`) and at the scope-exit rewind.
    /// `None` until the mark creates it.
    pub(crate) arena_cursor_slot: Option<PointerValue<'ctx>>,
    /// Entry-block `alloca`s holding the active chunk's **base pointer** and
    /// **offset cap**, as `(base, end)`.
    ///
    /// The same discipline as [`Self::arena_cursor_slot`], with the direction of
    /// ownership reversed: the fast path only *reads* these two and the runtime
    /// is their sole writer, so they are refilled after a runtime write rather
    /// than flushed before one. `arena_inline::refill_chunk_slots` owns the
    /// enumeration of those points and the argument for it. `None` until the
    /// mark creates them.
    pub(crate) arena_chunk_slots: Option<ChunkSlots<'ctx>>,
    /// `true` while the program-entry function is being lowered.
    /// Sourced from the HIR (`HirFunction::is_program_entry`) at `emit_body`
    /// entry so the unwind terminator doesn't depend on LLVM-side
    /// mangling staying in sync with `fn_name::MAIN`.
    pub(crate) current_fn_is_program_entry: bool,
    /// The function's entry basic block — dominance reference for
    /// the function-wide heap-pointer cache.
    pub(crate) entry_block: Option<BasicBlock<'ctx>>,
}

/// Per-function scope stacks. Reset between functions via
/// [`Self::reset`]. The `assert_clean` invariant catches stack
/// leaks across function boundaries — every push must have a
/// matching pop, and `emit_body` exits with all four stacks empty.
#[derive(Default)]
pub(crate) struct ScopeStacks<'ctx> {
    /// Stack of loop contexts for `break` / `continue` resolution.
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    /// LIFO stack of statements registered by `defer stmt;`. Each
    /// `emit_body` pushes a fresh frame; `flush_pending_defers` pops
    /// the top before each terminator.
    pub(crate) defer_stack: Vec<Vec<axle_hir::HirStmt>>,
    /// Stack of `try { ... } catch { ... }` scopes the builder is
    /// currently lowering inside.
    pub(crate) try_catch_stack: Vec<TryScope<'ctx>>,
    /// Stack of `finally { ... }` bodies for the try-constructs the
    /// builder is currently lowering inside. Cloned from the HIR —
    /// `EmitState` is `'ctx`-only, so it cannot hold an `&'hir HirBlock`.
    /// Consulted by every abrupt exit (`return` / `break` / `continue`
    /// / `throw` out of a catch body) via `emit_finallies_above_depth`
    /// so the `finally` runs on that path; the normal-completion and
    /// rethrow paths run it through the `TryCatchLayout` blocks instead.
    pub(crate) finally_stack: Vec<axle_hir::HirBlock>,
    /// LLVM-side cleanup stack ran on `return` / `throw`.
    pub(crate) cleanup_stack: Vec<Vec<Cleanup<'ctx>>>,
    /// Allocas of locals sema flagged `owns_ffi_string`. Codegen
    /// emits `axle_string_free` against each at every function-exit
    /// path so the libc buffer behind the `AxleString` is released.
    /// Kept outside `cleanup_stack` so the scope-nesting depth math
    /// used by try-scope dispatch (`emit_cleanups_above_depth`) isn't
    /// perturbed — these are function-scoped, not block-scoped.
    pub(crate) owned_ffi_strings: Vec<inkwell::values::PointerValue<'ctx>>,
    /// Stack-alloca slots registered for `@llvm.lifetime.{start,end}`
    /// emission. Pushed by every entry alloca; drained on clean
    /// function exit. Lives here (rather than alongside `locals` in
    /// [`BindingState`]) so [`Self::assert_clean`] catches the leak
    /// of an undrained slot the same way it catches a leaked
    /// `cleanup_stack` frame.
    pub(crate) lifetime_slots: Vec<LifetimeSlot<'ctx>>,
}

impl<'ctx> ScopeStacks<'ctx> {
    /// Trip a `debug_assert!` if any stack still holds frames between
    /// function bodies. Called by
    /// `ProgramCodegen::assert_per_function_state_clean` so the
    /// "no leaked frames between fns" invariant lives next to the
    /// stacks themselves.
    pub(in crate::hir_codegen) fn assert_clean(&self) {
        debug_assert!(
            self.loop_stack.is_empty(),
            "loop_stack leaked across functions: {} frame(s) still pending",
            self.loop_stack.len(),
        );
        debug_assert!(
            self.defer_stack.is_empty(),
            "defer_stack leaked across functions: {} frame(s) still pending",
            self.defer_stack.len(),
        );
        debug_assert!(
            self.try_catch_stack.is_empty(),
            "try_catch_stack leaked across functions: {} scope(s) still pending",
            self.try_catch_stack.len(),
        );
        debug_assert!(
            self.finally_stack.is_empty(),
            "finally_stack leaked across functions: {} frame(s) still pending",
            self.finally_stack.len(),
        );
        debug_assert!(
            self.cleanup_stack.is_empty(),
            "cleanup_stack leaked across functions: {} frame(s) still pending",
            self.cleanup_stack.len(),
        );
        // `owned_ffi_strings` is intentionally NOT asserted: a body
        // with multiple `return` sites emits each from a non-draining
        // `emit_owned_ffi_string_frees`, so the vec legitimately
        // stays populated through `emit_body`. Reset between fns
        // clears it (`EmitState::default()` swap).
        // `lifetime_slots` is intentionally NOT asserted here: a body
        // that terminates via `throw` (or any control-flow path that
        // bypasses `emit_function_exit`) legitimately leaves slots
        // undrained — the slot is only needed to emit
        // `@llvm.lifetime.end`, which is best-effort metadata. The
        // bulk reset between functions (`Self::reset` and the
        // higher-level `EmitState::default()` swap) clears it.
    }
}

/// Per-block + per-function caches that speed up -O0 IR by mirroring
/// what mem2reg / GVN do at -O1+. Reset between functions via
/// [`Self::reset`]; the per-block sub-caches additionally rotate
/// when the builder moves to a fresh basic block.
pub(crate) struct BlockCaches<'ctx> {
    /// Per-basic-block load cache for `Local` reads.
    pub(crate) local_load_cache: HashMap<u32, BasicValueEnum<'ctx>>,
    /// Per-basic-block heap-pointer cache for indexed reads of
    /// `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` / `ArenaRef<T>`.
    pub(crate) heap_ptr_cache: HashMap<HeapPtrSlot, PointerValue<'ctx>>,
    /// `BasicBlock` the block-scoped caches are valid for; a builder move to
    /// another block invalidates them.
    pub(crate) load_cache_block: Option<BasicBlock<'ctx>>,
    /// Function-scoped heap-pointer cache for entries defined in
    /// the function's entry BB (so they dominate every use site).
    pub(crate) heap_ptr_cache_fn: HashMap<HeapPtrSlot, PointerValue<'ctx>>,
    /// Host cache size, emitted once in the entry block — `mem::prefetch`.
    pub(crate) llc_bytes: Option<inkwell::values::IntValue<'ctx>>,
    /// Per-basic-block GEP CSE cache.
    pub(crate) gep_cache: HashMap<GepCacheKey, PointerValue<'ctx>>,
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
    pub(crate) gep_value_cache: HashMap<u64, BasicValueEnum<'ctx>>,
    /// Per-basic-block **field**-load CSE (`obj.field` read forwarding),
    /// keyed by the field GEP's SSA identity. Distinct from
    /// `gep_value_cache` on purpose: it holds the value at its **HIR
    /// type** (the field path loads at `map(result_ty)` with no
    /// storage/narrow round-trip), so sharing that storage-typed cache
    /// would read a field back at the wrong width. Read-only (seeded from
    /// a load, never a store); invalidation régime documented on the
    /// `cached_field_load` / `seed_field_load` / `invalidate_all_gep_values`
    /// methods (block rotation, aliasing call, `Field`/`Deref` store).
    pub(crate) field_load_cache: HashMap<u64, BasicValueEnum<'ctx>>,
    /// Per-basic-block arithmetic CSE.
    pub(crate) arith_cache: HashMap<ArithCacheKey, BasicValueEnum<'ctx>>,
    /// Per-basic-block CSE for *single-operand* casts
    /// (`sext` / `zext` / `trunc`). A pure cast of the same SSA
    /// source to the same destination width always produces the
    /// same SSA result; without this cache the GEP-index widening
    /// emits two `sext i32 %i to i64` for `arr[i] + brr[i]` because
    /// the two GEPs lower independently.
    pub(crate) cast_cache: HashMap<CastCacheKey, BasicValueEnum<'ctx>>,
    /// `LocalId.0` → its most recent `store` instruction. A new
    /// store to the same slot erases this one when no intercalated
    /// real load / alias-leaking call / block transition has
    /// invalidated the entry — the prior store was consumed only by
    /// the `local_load_cache` store-forward, not by any LLVM load.
    pub(crate) pending_local_stores: HashMap<u32, inkwell::values::InstructionValue<'ctx>>,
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
    pub(crate) array_arg_spill_cache: HashMap<axle_hir::HirNodeId, PointerValue<'ctx>>,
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
            local_load_cache: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
            heap_ptr_cache: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
            load_cache_block: None,
            heap_ptr_cache_fn: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
            llc_bytes: None,
            gep_cache: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
            gep_value_cache: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
            field_load_cache: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
            arith_cache: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
            cast_cache: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
            pending_local_stores: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
            array_arg_spill_cache: HashMap::with_capacity(CACHE_PRESIZE_BUCKETS),
        }
    }
}

/// Per-function ephemeral codegen state, split into three thematic
/// sub-structs:
///
///   * [`bindings`](BindingState) — locals / params / class context /
///     storage classes / lifetime tracking.
///   * [`scopes`](ScopeStacks) — loop, defer, try-catch, cleanup
///     stacks. Empty on entry and exit of every function.
///   * [`caches`](BlockCaches) — load / GEP / arith CSE caches.
///     Per-block sub-caches additionally rotate on BB change.
#[derive(Default)]
pub(crate) struct EmitState<'ctx> {
    pub(crate) bindings: BindingState<'ctx>,
    pub(crate) scopes: ScopeStacks<'ctx>,
    pub(crate) caches: BlockCaches<'ctx>,
}

#[cfg(test)]
mod tests {
    use super::LOCAL_INDEX_NONE;

    // `DenseMap` lives in `axle_codegen_kernel::dense_map`, which owns its
    // round-trip / grow / out-of-range unit tests.

    #[test]
    fn test_local_index_none_is_unreachable_position() {
        // The sentinel sits at the very top of the `u32` range, far above
        // any real `f.locals` position, so it can never collide with a
        // genuine index. (Inserting it is avoided in practice — see
        // `insert`'s `saturating_add` guard — so this only pins the
        // sentinel's value, not a multi-gigabyte allocation.)
        assert_eq!(LOCAL_INDEX_NONE, u32::MAX);
    }
}
