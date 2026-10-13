//! Per-function ephemeral codegen state and the side-table types
//! it carries.
//!
//! Held on a dedicated struct rather than spread over
//! [`super::program_codegen::ProgramCodegen`] so that `emit_function` resets
//! the whole of it through one `Default::default()` swap — a field left
//! behind on a scattered reset is a value from the previous function read as
//! this one's. Split into three thematic sub-structs (`bindings`, `scopes`,
//! `caches`).

use axle_codegen_kernel::caches::DenseMap;
use axle_codegen_kernel::ir::{Addr, Block, Int, Pointer};

use super::block_cache_state::BlockCaches;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::arena_inline::ChunkSlots;
use crate::hir_codegen::optimization::lifetime::LifetimeSlot;
use crate::hir_codegen::slot;

/// Sentinel stored in [`BindingState::local_index`] for a `LocalId.0`
/// that has no matching `HirLocal` in the current function's table —
/// `current_local` returns `None` for it. `u32::MAX` is unreachable as
/// a real `f.locals` position (a function with 2³²−1 locals is barred
/// far earlier by `MAX_FUNCTION_PARAMS` / size limits).
pub(crate) const LOCAL_INDEX_NONE: u32 = u32::MAX;

/// Break/continue targets for the currently-enclosing loop.
///
/// The depth fields record how deep a stack stood as the loop was
/// pushed — `cleanup_stack`, `owned_ffi_strings`, `finally_stack` and
/// `caught_exception_owners` in that order — for one shared reason: `break`
/// and `continue` leave the body, so every frame the body registered above its
/// floor runs before the branch out, while the enclosing scope keeps its own.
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
    /// `Some(mark)` when the loop's body was stamped
    /// `HirLoopMeta::arena_per_iteration = true` by sema's
    /// `hir_analyses::loop_arena_scope`. The runtime `mark` value is
    /// emitted at body entry ; every exit edge (break / continue /
    /// fall-through) calls `axle_arena_reset_to_mark(mark, …)` to
    /// rewind the bump allocator to its pre-iteration state.
    pub(crate) arena_mark: Option<Int<'ctx>>,
    /// The finalizer-registration count captured beside [`Self::arena_mark`],
    /// when the body was also stamped
    /// `HirLoopMeta::arena_finalizers_per_iteration`.
    ///
    /// Every edge that rewinds this scope runs the teardowns above it first:
    /// the objects live in the chunks the rewind is about to hand back, so a
    /// registration that outlived one iteration would be walked at the
    /// function's own rewind against storage already reused.
    pub(crate) arena_finalizer_mark: Option<Int<'ctx>>,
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
    MutexUnlock(Pointer<'ctx>),
}

/// Identifies the alloca slot a heap-pointer load reads from. Mirrors
/// the `Local` / `Param` dispatch in `mem::receiver_base_ptr` so the
/// cache key tracks the slot kind alongside its id.
#[derive(Hash, Eq, PartialEq, Clone, Copy, Debug)]
pub(crate) enum HeapPtrSlot {
    Local(u32),
    Param(u32),
}

/// A caught-exception binding a live `catch` handler owns, plus the storage its
/// pointer is read back from when the object is released.
///
/// Pushed for the duration of a handler sema proved does not let the binding
/// escape (`HirCatchClause::binding_owned`). Every exit that abandons the
/// object without passing it on — normal completion, `return`, `break`,
/// `continue`, and a `throw` / raising call that leaves the handler — frees it
/// through this entry. A rethrow never does: `throw e` makes the binding escape,
/// so no owner is pushed, and the rethrow re-stashes the pointer. A throw routed
/// to a `try` *inside* the handler is the same: its [`TryScope`] floor sits
/// above this entry, so the object is left for the handler's own exit.
#[derive(Clone, Copy)]
pub(crate) struct CaughtExceptionOwner<'ctx> {
    /// `HirCatchClause::frame_field` — `Some(idx)` for an async handler whose
    /// binding `async_lowering` promoted to a coroutine-frame field, `None` for
    /// a sync handler whose binding lives in the try layout's `value_slot`.
    /// The width is the field's, not a choice: the frame GEP takes a `u32`.
    pub(crate) frame_field: Option<u32>,
    /// The site's `value_slot`, where `bind_caught_exception` wrote a sync
    /// handler's binding.
    pub(crate) value_slot: Addr<'ctx>,
}

/// Per-`try {…}` scope state kept on `EmitState` while
/// the try body is being lowered. The `throw` lowerer reads the
/// stack to decide whether to short-circuit into a dispatch BB or
/// fall back to the abort-via-runtime path. Cleared when the
/// `lower_try_catch` lowering pops its scope. The dispatch mechanism
/// itself is documented in `exceptions/`.
///
/// [`Self::cleanup_depth`], [`Self::finally_depth`] and
/// [`Self::caught_exception_depth`] are floors of the same kind, taken as the
/// scope is pushed: a throw routed *to* this scope runs the frames registered
/// strictly above them, so the constructs it is entering keep their own frames
/// for their own exit.
#[derive(Clone, Copy)]
pub(crate) struct TryScope<'ctx> {
    /// `i8*` slot holding the thrown exception's pointer payload —
    /// loaded by the catch handler to bind the catch variable.
    pub(crate) value_slot: Addr<'ctx>,
    /// `i32` slot holding the thrown exception's static
    /// `TypeId.0` — read by the dispatch chain to pick a handler.
    pub(crate) class_slot: Addr<'ctx>,
    /// First BB of the dispatch chain. `throw` statements inside
    /// the try body branch here after writing to the slots.
    pub(crate) dispatch_bb: Block<'ctx>,
    /// Floor for `emit_cleanups_above_depth`: a `synchronized` block englobing
    /// the try fires its unlock at its own exit, not at every routed throw.
    pub(crate) cleanup_depth: usize,
    /// Floor for `emit_finallies_above_depth`, taken *after* this construct's
    /// own `finally` frame, if any: a throw escaping a catch body runs the
    /// `finally` bodies of the constructs being abandoned, not this one's.
    pub(crate) finally_depth: usize,
    /// Floor for `emit_caught_exception_frees_above_depth`: a throw routed to
    /// this scope abandons the catch handlers pushed *inside* its try body, so
    /// it releases their caught objects; an enclosing handler's object sits at
    /// or below this depth and keeps its owner for its own later exit.
    pub(crate) caught_exception_depth: usize,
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
        value: Pointer<'ctx>,
        class_id: Int<'ctx>,
    ) -> Result<(), CodegenError> {
        cg.ir().store_at(self.value_slot, value)?;
        cg.ir().store_at(self.class_slot, class_id)?;
        cg.ir().br(self.dispatch_bb)?;
        Ok(())
    }
}

/// Per-function bindings + class/method context. Reset by
/// `BindingState::reset()` between functions.
#[derive(Default)]
pub(crate) struct BindingState<'ctx> {
    /// `ParamId.0` of the implicit `self`, `None` outside methods.
    /// Consumed by `aggregates::self_expr` — keeps lowering free of
    /// the hardcoded `ParamId(0)` assumption.
    pub(crate) current_self: Option<u32>,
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
    /// The `axle_arena_mark` snapshot taken in this function's entry
    /// block when [`axle_hir::HirFunction::uses_arena`] is set, `None`
    /// otherwise. Every exit rewinds to it rather than freeing the
    /// whole chunk pool, so a callee cannot reclaim the arena objects
    /// its caller is still holding.
    ///
    /// An SSA value, not a CONV-004 fact mirror: it names an LLVM
    /// instruction produced during this emission, and no HIR field
    /// carries it. Emitting it in the entry block is what makes it
    /// dominate every exit, so no stack slot is needed.
    pub(crate) current_fn_arena_mark: Option<Int<'ctx>>,

    /// The finalizer-registration count this frame inherited — the same nesting
    /// contract [`Self::current_fn_arena_mark`] carries for the bump position,
    /// applied to the teardown list: the frame runs what it registered and none
    /// of its caller's. `None` (the common case) emits neither the capture nor
    /// the run.
    pub(crate) current_fn_arena_finalizer_mark: Option<Int<'ctx>>,
    /// Entry-block `alloca` holding the arena bump **cursor** for this
    /// function's arena scope. The fast path bumps this slot instead of the
    /// `@axle_arena_cursor` thread-local, and the slow path
    /// (`axle_arena_alloc_slow`) writes it too, so `mem2reg` promotes the
    /// cursor to a register / φ across the whole loop and no thread-local
    /// store/reload lands on the hot path. The global is refreshed from the
    /// slot only where another frame observes it — before a call
    /// (`arena_inline::sync_arena_cursor`) and at the scope-exit rewind. A
    /// park moves the globals onto the context being left, so it observes them
    /// too, and the verb that parks flushes the slot first. `None` until the
    /// mark creates it.
    pub(crate) arena_cursor_slot: Option<Addr<'ctx>>,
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
    /// The function's entry basic block — dominance reference for
    /// the function-wide heap-pointer cache.
    pub(crate) entry_block: Option<Block<'ctx>>,
    /// The entry-block slot holding the shadow-stack depth the profiler's
    /// exit hook unwinds to. `None` in every build but a profiling one, and
    /// `None` for a function whose entry hook was not emitted.
    ///
    /// One slot per function rather than a value threaded to each exit: a
    /// function has one entry and many exits, and the exits are emitted from
    /// several places that do not share a path.
    pub(crate) prof_depth_slot: Option<Addr<'ctx>>,
    /// The failure record this frame owns, for a frame that was given none to
    /// forward: it receives the failure of every fallible callee the frame calls.
    /// `None` until a site needs one, so a frame that calls none pays no
    /// `alloca`.
    pub(crate) failure_record_slot: Option<Addr<'ctx>>,
}

/// Per-function scope stacks. Reset between functions via
/// [`Self::reset`]. The `assert_clean` invariant catches stack
/// leaks across function boundaries — every push must have a
/// matching pop, and `emit_body` exits with every stack empty.
///
/// The opposite imbalance — a pop with no matching push, a scope removed one
/// time too many — has no `assert_clean` to catch it: it surfaces on the pop
/// itself. Every pop therefore goes through a typed door (`pop_loop`,
/// `pop_try_catch`, `pop_finally`, `pop_cleanup`, `pop_caught_exception_owner`)
/// that names the stack in an `Internal` error rather than returning the bare
/// `Vec::pop`'s silent `None` — a missing frame otherwise reads downstream as a
/// fact that was never established, never as a fault.
#[derive(Default)]
pub(crate) struct ScopeStacks<'ctx> {
    /// Stack of loop contexts for `break` / `continue` resolution.
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    /// Stack of `try { ... } catch { ... }` scopes the builder is
    /// currently lowering inside.
    pub(crate) try_catch_stack: Vec<TryScope<'ctx>>,
    /// Stack of `finally { ... }` bodies for the try-constructs the
    /// builder is currently lowering inside. Cloned from the HIR —
    /// `EmitState` is `'ctx`-only, so it cannot hold an `&'hir HirBlock`.
    /// Consulted by every abrupt exit (`return` / `break` / `continue`
    /// / `throw` out of a catch body) via `emit_finallies_above_depth`
    /// so the `finally` runs on that path. The frame is pushed and popped by
    /// `exceptions::finally::ActiveFinally`, which pops it before the
    /// normal-completion and rethrow paths lower the body — those two own a
    /// continuation of their own and never read this stack.
    pub(crate) finally_stack: Vec<axle_hir::HirBlock>,
    /// LLVM-side cleanup stack ran on `return` / `throw`.
    pub(crate) cleanup_stack: Vec<Vec<Cleanup<'ctx>>>,
    /// Caught-exception objects owned by the `catch` handlers the builder is
    /// currently lowering inside, innermost last. Swept on the exits that
    /// abandon a handler without passing its object on — the clean exits
    /// (`return`, tail expression, `break`, `continue`), and the throw edges,
    /// each against a floor so a `try` nested inside a handler does not release
    /// the enclosing handler's object. See [`CaughtExceptionOwner`] and
    /// [`TryScope::caught_exception_depth`]. Pushed and popped by
    /// `exceptions::dispatch::emit_catch_handlers`.
    pub(crate) caught_exception_owners: Vec<CaughtExceptionOwner<'ctx>>,
    /// Allocas of locals sema flagged `owns_ffi_string`. Codegen
    /// emits `axle_string_free` against each at every function-exit
    /// path so the libc buffer behind the `AxleString` is released.
    /// Kept outside `cleanup_stack` so the scope-nesting depth math
    /// used by try-scope dispatch (`emit_cleanups_above_depth`) isn't
    /// perturbed — these are function-scoped, not block-scoped.
    pub(crate) owned_ffi_strings: Vec<Addr<'ctx>>,
    /// Stack-alloca slots registered for `@llvm.lifetime.{start,end}`
    /// emission. Pushed by every entry alloca; drained on clean
    /// function exit. Lives here (rather than alongside `locals` in
    /// [`BindingState`]) so [`Self::assert_clean`] catches the leak
    /// of an undrained slot the same way it catches a leaked
    /// `cleanup_stack` frame.
    pub(crate) lifetime_slots: Vec<LifetimeSlot<'ctx>>,
}

impl<'ctx> ScopeStacks<'ctx> {
    /// Assert that no stack still holds frames between function bodies.
    /// Called by `ProgramCodegen::assert_per_function_state_clean` so the
    /// "no leaked frames between fns" invariant lives next to the stacks
    /// themselves.
    ///
    /// Live in release (CONV-027's discipline for the id tables): a leaked
    /// frame is a wrong break target or a wrong unwind for the *next* body, a
    /// miscompile with no diagnostic, so the check may not be a debug
    /// convenience.
    pub(in crate::hir_codegen) fn assert_clean(&self) {
        // Destructured with no `..`: a stack added to `ScopeStacks` fails to
        // compile until given a verdict, the exhaustiveness the HIR dispatch
        // relies on. Binding a field to `_` *is* that verdict.
        let Self {
            loop_stack,
            try_catch_stack,
            finally_stack,
            cleanup_stack,
            caught_exception_owners,
            // Function-scoped, not block-scoped: a body with several `return`
            // sites populates it and leaves it populated through `emit_body`,
            // so the between-functions reset clears it, not this check.
            owned_ffi_strings: _,
            // Only `@llvm.lifetime.end` needs these, and a body ending in a
            // `throw` legitimately leaves them undrained — best-effort metadata.
            lifetime_slots: _,
        } = self;
        assert!(
            loop_stack.is_empty(),
            "loop_stack leaked across functions: {} frame(s) still pending",
            loop_stack.len(),
        );
        assert!(
            try_catch_stack.is_empty(),
            "try_catch_stack leaked across functions: {} scope(s) still pending",
            try_catch_stack.len(),
        );
        assert!(
            finally_stack.is_empty(),
            "finally_stack leaked across functions: {} frame(s) still pending",
            finally_stack.len(),
        );
        assert!(
            cleanup_stack.is_empty(),
            "cleanup_stack leaked across functions: {} frame(s) still pending",
            cleanup_stack.len(),
        );
        assert!(
            caught_exception_owners.is_empty(),
            "caught_exception_owners leaked across functions: {} owner(s) still \
             pending",
            caught_exception_owners.len(),
        );
    }

    /// Pop the innermost loop context. Pushed by
    /// `ProgramCodegen::push_loop_context`, closed by both loop engines after
    /// the body is lowered (`emit_body_and_latch`, `emit_range_body`).
    pub(in crate::hir_codegen) fn pop_loop(&mut self) -> Result<LoopContext<'ctx>, CodegenError> {
        pop_or_underflow(&mut self.loop_stack, "loop_stack", "loop body")
    }

    /// Pop the innermost try-scope. Pushed and closed by
    /// `emit_try_body_with_scope`, which owns both sides of the pair.
    pub(in crate::hir_codegen) fn pop_try_catch(&mut self) -> Result<TryScope<'ctx>, CodegenError> {
        pop_or_underflow(&mut self.try_catch_stack, "try_catch_stack", "try body")
    }

    /// Pop the innermost `finally` frame. Pushed by `ActiveFinally::push` and
    /// closed by `ActiveFinally::pop`, the two halves of one type-state pair.
    pub(in crate::hir_codegen) fn pop_finally(
        &mut self,
    ) -> Result<axle_hir::HirBlock, CodegenError> {
        pop_or_underflow(&mut self.finally_stack, "finally_stack", "finally block")
    }

    /// Pop the innermost cleanup frame. Pushed and closed by
    /// `lower_synchronized`, which owns both sides of the pair.
    pub(in crate::hir_codegen) fn pop_cleanup(
        &mut self,
    ) -> Result<Vec<Cleanup<'ctx>>, CodegenError> {
        pop_or_underflow(
            &mut self.cleanup_stack,
            "cleanup_stack",
            "synchronized block",
        )
    }

    /// Pop the innermost caught-exception owner. Pushed and closed by
    /// `emit_catch_handlers`, which owns both sides of the pair.
    pub(in crate::hir_codegen) fn pop_caught_exception_owner(
        &mut self,
    ) -> Result<CaughtExceptionOwner<'ctx>, CodegenError> {
        pop_or_underflow(
            &mut self.caught_exception_owners,
            "caught_exception_owners",
            "catch handler",
        )
    }
}

/// The single door every scope-stack pop goes through: a pop that finds no
/// frame is a scope removed one time too many — an internal fault the caller
/// must surface, not the silent `None` a bare `Vec::pop` returns. `stack` names
/// the `ScopeStacks` field and `context` the lowering that closed it, so the
/// diagnostic says both which stack and where.
fn pop_or_underflow<T>(frames: &mut Vec<T>, stack: &str, context: &str) -> Result<T, CodegenError> {
    frames
        .pop()
        .ok_or_else(|| internal_err(msg::scope_stack_underflow(stack, context)))
}

/// Per-function ephemeral codegen state, split into three thematic
/// sub-structs:
///
///   * [`bindings`](BindingState) — locals / params / class context /
///     storage classes / lifetime tracking.
///   * [`scopes`](ScopeStacks) — loop, try-catch, finally, cleanup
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
    use axle_diagnostics::Span;
    use axle_hir::HirBlock;

    use super::{ScopeStacks, LOCAL_INDEX_NONE};

    // `DenseMap` lives behind `axle_codegen_kernel::caches`, which owns its
    // round-trip / grow / out-of-range unit tests.

    /// The nominal path of a typed pop door: a frame that was pushed comes back.
    /// `finally_stack` carries a plain `HirBlock`, so the door is exercised
    /// without an LLVM context.
    #[test]
    fn test_pop_finally_returns_the_pushed_frame() {
        let mut stacks = ScopeStacks::default();
        stacks.finally_stack.push(HirBlock::empty(Span::dummy()));
        let popped = stacks
            .pop_finally()
            .expect("a pushed finally frame must pop");
        assert!(popped.stmts.is_empty());
    }

    /// The error path the entry exists for: a pop with no frame names the stack
    /// it underflowed. Every door is asked on an empty stack, and the message —
    /// not merely the failure — is what is asserted (CONV-033).
    #[test]
    fn test_pop_scope_stack_on_empty_reports_named_underflow() {
        let mut stacks = ScopeStacks::default();
        let empty = [
            ("loop_stack", stacks.pop_loop().err()),
            ("try_catch_stack", stacks.pop_try_catch().err()),
            ("finally_stack", stacks.pop_finally().err()),
            ("cleanup_stack", stacks.pop_cleanup().err()),
            (
                "caught_exception_owners",
                stacks.pop_caught_exception_owner().err(),
            ),
        ];
        for (stack, err) in empty {
            let err = err.unwrap_or_else(|| panic!("popping `{stack}` on an empty stack"));
            assert!(
                err.to_string().contains(stack),
                "the error must name the `{stack}` it underflowed; got: {err}"
            );
        }
    }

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
