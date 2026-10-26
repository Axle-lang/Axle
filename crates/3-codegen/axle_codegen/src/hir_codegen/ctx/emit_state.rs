//! Per-function ephemeral codegen state and the side-table types
//! it carries.
//!
//! Held on one struct so `ProgramCodegen::reset_per_function_state` replaces
//! all of it through a single `Default::default()` swap: a field left behind by
//! a scattered reset is the previous function's value read as this one's.

use axle_codegen_kernel::caches::DenseMap;
use axle_codegen_kernel::ir::{Addr, Block, Int, Pointer};

use super::block_cache_state::BlockCaches;
use super::scope_stacks::ScopeStacks;
use crate::hir_codegen::alloc::arena_inline::ChunkSlots;
use crate::hir_codegen::slot;

/// Stored in [`BindingState::local_index`] for a `LocalId.0` with no
/// `HirLocal`; `u32::MAX` cannot be a real `f.locals` position.
pub(crate) const LOCAL_INDEX_NONE: u32 = u32::MAX;

/// Break/continue targets for the currently-enclosing loop.
///
/// The depth fields record how deep each stack stood as the loop was pushed
/// (`cleanup_stack`, `owned_ffi_strings`, `finally_stack`,
/// `caught_exception_owners`): `break` and `continue` run every frame the body
/// registered above its floor, and leave the enclosing scope's own.
#[derive(Clone, Copy)]
pub(crate) struct LoopContext<'ctx> {
    pub(crate) continue_block: Block<'ctx>,
    pub(crate) break_block: Block<'ctx>,
    /// Floor for `emit_cleanups_above_depth`.
    pub(crate) cleanup_depth: usize,
    pub(crate) ffi_string_depth: usize,
    /// Floor for `emit_finallies_above_depth`.
    pub(crate) finally_depth: usize,
    /// Floor for `emit_caught_exception_frees_above_depth`: a `break` /
    /// `continue` whose target lies *inside* a catch handler stays inside that
    /// handler, so its caught object is not released.
    pub(crate) caught_exception_depth: usize,
    /// `Some(mark)` when sema stamped `HirLoopMeta::arena_per_iteration`: taken
    /// at body entry, and every exit edge rewinds the arena to it.
    pub(crate) arena_mark: Option<Int<'ctx>>,
    /// The finalizer-registration count captured beside [`Self::arena_mark`]
    /// (`HirLoopMeta::arena_finalizers_per_iteration`). Every edge that rewinds
    /// runs the teardowns above it first: a registration outliving the
    /// iteration would be walked later against storage already reused.
    pub(crate) arena_finalizer_mark: Option<Int<'ctx>>,
}

/// A release that must run on every exit path: return, `break` / `continue`
/// out of a loop, and the unwind chain. Owned-`AxleString` frees live on
/// `ScopeStacks::owned_ffi_strings` instead, which is function-scoped.
#[derive(Clone, Copy)]
pub(crate) enum Cleanup<'ctx> {
    MutexUnlock(Pointer<'ctx>),
}

/// The alloca slot a heap-pointer load reads from, so the cache key tracks the
/// slot kind alongside its id.
#[derive(Hash, Eq, PartialEq, Clone, Copy, Debug)]
pub(crate) enum HeapPtrSlot {
    Local(u32),
    Param(u32),
}

/// A caught-exception binding a live `catch` handler owns, plus the storage its
/// pointer is read back from when the object is released.
///
/// Pushed while a handler sema proved does not let the binding escape
/// (`HirCatchClause::binding_owned`) is open. Every exit that abandons the
/// object without passing it on frees it through this entry. A rethrow never
/// does (`throw e` makes the binding escape, so no owner is pushed), nor does a
/// throw routed to a `try` inside the handler: that `TryScope`'s floor sits
/// above this entry.
#[derive(Clone, Copy)]
pub(crate) struct CaughtExceptionOwner<'ctx> {
    /// `HirCatchClause::frame_field`: `Some` for an async handler whose binding
    /// became a coroutine-frame field, `None` for a sync one living in
    /// `value_slot`.
    pub(crate) frame_field: Option<u32>,
    /// Where `bind_caught_exception` wrote a sync handler's binding.
    pub(crate) value_slot: Addr<'ctx>,
}

/// Per-function bindings and class/method context.
#[derive(Default)]
pub(crate) struct BindingState<'ctx> {
    /// `ParamId.0` of the implicit `self`, `None` outside methods.
    pub(crate) current_self: Option<u32>,
    /// `LocalId.0` → its storage slot; dense because sema mints the ids
    /// monotonically.
    pub(crate) locals: DenseMap<slot::LocalSlot<'ctx>>,
    /// `ParamId.0` → its storage slot.
    pub(crate) params: DenseMap<slot::ParamSlot<'ctx>>,
    /// The body being emitted, so helpers read its `HirLocal` stamps directly
    /// rather than mirroring them.
    pub(crate) current_fn_id: Option<axle_hir::FunctionId>,
    /// `LocalId.0 → position in f.locals`, rebuilt per function so
    /// `current_local` is an index, not a scan. It holds an offset into the
    /// HIR's table, not a copy of a stamped field.
    /// [`LOCAL_INDEX_NONE`] marks an id with no `HirLocal` (a match binder the
    /// table never registered).
    pub(crate) local_index: Vec<u32>,
    /// The `axle_arena_mark` snapshot taken in the entry block when
    /// [`axle_hir::HirFunction::uses_arena`] is set. Every exit rewinds to it
    /// instead of freeing the chunk pool, so a callee cannot reclaim objects its
    /// caller still holds. The entry block dominates every exit, so no slot is
    /// needed.
    pub(crate) current_fn_arena_mark: Option<Int<'ctx>>,

    /// The finalizer-registration count this frame inherited: the nesting
    /// contract of [`Self::current_fn_arena_mark`], applied to the teardown
    /// list, so the frame runs what it registered and none of its caller's.
    pub(crate) current_fn_arena_finalizer_mark: Option<Int<'ctx>>,
    /// Entry-block `alloca` holding the arena bump **cursor**. The fast path
    /// bumps this slot instead of the `@axle_arena_cursor` thread-local, so
    /// `mem2reg` keeps the cursor in a register across a loop. The global is
    /// refreshed from the slot only where another frame observes it: before a
    /// call (`arena_inline::sync_arena_cursor`), at the scope-exit rewind, and
    /// before a park, which moves the globals onto the context being left.
    /// `None` until the mark creates it.
    pub(crate) arena_cursor_slot: Option<Addr<'ctx>>,
    /// Entry-block `alloca`s holding the active chunk's **base pointer** and
    /// **offset cap**. The direction of [`Self::arena_cursor_slot`] reversed:
    /// the runtime is the sole writer, so they are refilled after a runtime
    /// write (`arena_inline::refill_chunk_slots` owns those points) rather than
    /// flushed before one. `None` until the mark creates them.
    pub(crate) arena_chunk_slots: Option<ChunkSlots<'ctx>>,
    /// Dominance reference for the function-wide heap-pointer cache.
    pub(crate) entry_block: Option<Block<'ctx>>,
    /// The shadow-stack depth the profiler's exit hook unwinds to; `None`
    /// outside a profiling build. A slot rather than a threaded value because
    /// the exits are emitted from several places that share no path.
    pub(crate) prof_depth_slot: Option<Addr<'ctx>>,
    /// The failure record a frame given none to forward owns, receiving every
    /// fallible callee's failure. `None` until a site needs one.
    pub(crate) failure_record_slot: Option<Addr<'ctx>>,
}

/// Per-function ephemeral codegen state: [`bindings`](BindingState),
/// [`scopes`](ScopeStacks) (empty on entry and exit of every function) and
/// [`caches`](BlockCaches) (per-block sub-caches rotate on a block change).
#[derive(Default)]
pub(crate) struct EmitState<'ctx> {
    pub(crate) bindings: BindingState<'ctx>,
    pub(crate) scopes: ScopeStacks<'ctx>,
    pub(crate) caches: BlockCaches<'ctx>,
}

#[cfg(test)]
mod tests {
    use super::LOCAL_INDEX_NONE;

    #[test]
    fn test_local_index_none_is_unreachable_position() {
        // Pins the value only; inserting at it would allocate gigabytes.
        assert_eq!(LOCAL_INDEX_NONE, u32::MAX);
    }
}
