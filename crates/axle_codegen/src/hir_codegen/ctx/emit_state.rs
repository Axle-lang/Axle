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

use super::super::optimization::lifetime::LifetimeSlot;
use super::super::slot;
use inkwell::basic_block::BasicBlock;
use inkwell::values::{BasicValueEnum, PointerValue};
use std::collections::HashMap;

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
    /// `Some(mark)` when the loop's body was stamped
    /// `arena_per_iteration = true` by sema's
    /// `analysis::loop_arena_scope`. The runtime `mark` value is
    /// emitted at body entry ; every exit edge (break / continue /
    /// fall-through) calls `axle_arena_reset_to_mark(mark, …)` to
    /// rewind the bump allocator to its pre-iteration state.
    pub(crate) arena_mark: Option<inkwell::values::IntValue<'ctx>>,
}

/// LLVM-side cleanup action emitted before any function-exit
/// terminator. Currently only mutex release; future variants might
/// cover refcount drops or arena pin/unpin. Owned-`AxleString`
/// frees live on `ScopeStacks::owned_ffi_strings` (function-scoped,
/// not block-scoped — see that field's doc).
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
/// Implementation note: this is a compile-time matching scheme —
/// each catch's expected class id is known statically, and each
/// throw site knows the value's static class. Dispatch is a
/// chained `i32` compare with no RTTI / runtime type-info globals.
/// True LLVM `invoke` / `landingpad` dispatch would also catch
/// throws from nested function calls; this MVP only catches
/// **direct** throws inside the try body. Dynamic dispatch / class
/// hierarchy matching is queued.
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
}

impl<'ctx> TryScope<'ctx> {
    /// Persist `(value, class_id)` into this scope's allocas and
    /// branch to its dispatch BB. The canonical "route this throw
    /// into the matching catch" sequence — used by direct in-scope
    /// `throw`, by the post-call polling unwind path, and by the
    /// rethrow tail when an outer try-scope is on the stack.
    pub(in crate::hir_codegen) fn store_and_branch<'hir>(
        &self,
        cg: &super::ProgramCodegen<'ctx, 'hir>,
        value: PointerValue<'ctx>,
        class_id: inkwell::values::IntValue<'ctx>,
    ) -> Result<(), crate::error::CodegenError> {
        cg.mcg.builder.build_store(self.value_slot, value)?;
        cg.mcg.builder.build_store(self.class_slot, class_id)?;
        cg.mcg
            .builder
            .build_unconditional_branch(self.dispatch_bb)?;
        Ok(())
    }
}

/// Dense vec-backed map keyed by a monotone u32 (LocalId / ParamId).
/// API mirrors the relevant subset of `HashMap<u32, T>` so call
/// sites are drop-in : `.get(&id)` / `.insert(id, v)` / `.remove(&id)`.
/// Resizes on insert when the id is beyond the current length,
/// padding with `None`. The `T: Copy` bound lets `Vec::resize` clone
/// the `None` filler in O(N) without invoking a user `Drop` impl
/// (both `LocalSlot` and `ParamSlot` are `#[derive(Copy)]`).
pub(crate) struct DenseMap<T: Copy> {
    entries: Vec<Option<T>>,
}

impl<T: Copy> Default for DenseMap<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<T: Copy> DenseMap<T> {
    /// HashMap-style lookup by reference to the key — keeps existing
    /// `bindings.locals.get(&id.0)` call sites unchanged.
    pub(crate) fn get(&self, id: &u32) -> Option<&T> {
        self.entries.get(*id as usize).and_then(|opt| opt.as_ref())
    }

    /// HashMap-style insert : returns the previous occupant, if any.
    /// Grows the backing vec with `None` padding when `id` is past
    /// the current end — monotone ids keep that growth amortised.
    pub(crate) fn insert(&mut self, id: u32, value: T) -> Option<T> {
        let idx = id as usize;
        if idx >= self.entries.len() {
            self.entries.resize(idx + 1, None);
        }
        self.entries[idx].replace(value)
    }

    /// HashMap-style remove by reference — returns the prior value
    /// if it was set. No vec shrink ; the slot just becomes `None`.
    pub(crate) fn remove(&mut self, id: &u32) -> Option<T> {
        self.entries.get_mut(*id as usize).and_then(|o| o.take())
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
    /// Consumed by `aggregates::this_expr` — keeps lowering free of
    /// the hardcoded `ParamId(0)` assumption.
    pub(crate) current_this: Option<u32>,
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
    /// `LocalId.0` → static element count of the heap buffer the
    /// local addresses (when sema lowered the decl from a
    /// `T[N]` / `T[N](v)` form with a constant N).
    pub(crate) heap_buf_sizes: HashMap<u32, u64>,
    /// `ParamId.0` → its storage slot. Same dense-monotone story
    /// as [`Self::locals`].
    pub(crate) params: DenseMap<slot::ParamSlot<'ctx>>,
    /// Per-function arena-usage flag, mirrored from
    /// [`axle_hir::HirFunction::uses_arena`] at `emit_body` entry.
    pub(crate) current_fn_uses_arena: bool,
    /// `true` while the program-entry function is being lowered.
    /// Sourced from the HIR (`name == fn_name::MAIN`) at `emit_body`
    /// entry so the unwind terminator doesn't depend on LLVM-side
    /// mangling staying in sync with `fn_name::MAIN`.
    pub(crate) current_fn_is_program_entry: bool,
    /// The function's entry basic block — dominance reference for
    /// the function-wide heap-pointer cache.
    pub(crate) entry_block: Option<BasicBlock<'ctx>>,
    /// `LocalId.0` → its sema-decided storage class. Populated at
    /// function-body entry from `HirFunction.locals`.
    pub(crate) local_slot_classes: HashMap<u32, axle_hir::SlotClass>,
    /// `LocalId.0` of every binding sema flagged as owning an
    /// `AxleString` returned from a `#[axle_native]` shim. Populated
    /// at `emit_body` entry from
    /// [`axle_hir::HirLocal::owns_ffi_string`]; consumed by
    /// `lower_variable_decl` to push the alloca onto
    /// [`ScopeStacks::owned_ffi_strings`].
    pub(crate) owned_ffi_string_locals: std::collections::HashSet<u32>,
    /// `LocalId.0` of every binding currently known to hold a
    /// non-negative integer. Populated by `for_of_range` when the
    /// induction's `range.lo` is an `IntLiteral(v)` with `v >= 0`,
    /// scoped to the loop body. Read by `compute_index_gep` to swap
    /// `sext i32 → i64` for the cheaper `zext i32 → i64` on the GEP
    /// index — both produce the same 64-bit value when the source
    /// is non-negative and `zext` carries that fact onward.
    pub(crate) nonneg_locals: std::collections::HashSet<u32>,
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
    /// `BasicBlock` the block-scoped load + heap-ptr caches are
    /// valid for. Builder moves to a different block invalidate.
    pub(crate) load_cache_block: Option<BasicBlock<'ctx>>,
    /// Function-scoped heap-pointer cache for entries defined in
    /// the function's entry BB (so they dominate every use site).
    pub(crate) heap_ptr_cache_fn: HashMap<HeapPtrSlot, PointerValue<'ctx>>,
    /// Per-basic-block GEP CSE cache.
    pub(crate) gep_cache: HashMap<GepCacheKey, PointerValue<'ctx>>,
    /// Per-basic-block GEP store-forwarding cache.
    pub(crate) gep_value_cache: HashMap<u64, BasicValueEnum<'ctx>>,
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
}

impl<'ctx> Default for BlockCaches<'ctx> {
    /// Pre-size every cache to a small power-of-two so the first
    /// dozen inserts in each fresh function avoid the `HashMap`
    /// grow + rehash. Empty `HashMap::new()` allocates lazily on the
    /// first insert and then rehashes twice before settling — paying
    /// 64 buckets up front is a few hundred bytes per function and
    /// trades one alloc for none in the hot codegen path.
    fn default() -> Self {
        const CAP: usize = 64;
        Self {
            local_load_cache: HashMap::with_capacity(CAP),
            heap_ptr_cache: HashMap::with_capacity(CAP),
            load_cache_block: None,
            heap_ptr_cache_fn: HashMap::with_capacity(CAP),
            gep_cache: HashMap::with_capacity(CAP),
            gep_value_cache: HashMap::with_capacity(CAP),
            arith_cache: HashMap::with_capacity(CAP),
            cast_cache: HashMap::with_capacity(CAP),
            pending_local_stores: HashMap::with_capacity(CAP),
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

/// Key for the per-block cast CSE cache. `op_tag` distinguishes
/// `sext` / `zext` / `trunc`; `src_id` is the SSA `LLVMValueRef` of
/// the cast source; `dst_width` is the destination integer width in
/// bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CastCacheKey {
    pub op_tag: u8,
    pub src_id: u64,
    pub dst_width: u32,
}

impl CastCacheKey {
    pub(crate) const SEXT: u8 = 0;
    #[allow(dead_code)] // reserved for `zext` site cache wiring
    pub(crate) const ZEXT: u8 = 1;
}

/// Key for the per-block arithmetic CSE cache. `op_tag` is the
/// compiler-generated discriminant of [`axle_hir::ArithOp`] (via
/// [`std::mem::discriminant`]) so a new `ArithOp` variant gets a
/// fresh tag automatically — no hand-maintained table to keep in
/// sync. `lhs_id` / `rhs_id` are SSA pointer-identity
/// (`LLVMValueRef as u64`); `u64` (not `usize`) keeps the keys
/// 64-bit on 32-bit hosts so the cache stays sound regardless of
/// host pointer width.
///
/// **ABA safety.** Reusing a raw `LLVMValueRef` as the identity is
/// only sound because LLVM never recycles an SSA value pointer
/// *within the same basic block*, and the cache is cleared on every
/// block rotation by
/// [`crate::hir_codegen::ctx::BlockCacheRegistry::rotate_for_new_block`].
/// Any future change that lets cache entries cross BB boundaries
/// must add a generation counter alongside the `_id` fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ArithCacheKey {
    pub op_tag: std::mem::Discriminant<axle_hir::ArithOp>,
    pub lhs_id: u64,
    pub rhs_id: u64,
}

impl ArithCacheKey {
    /// Build a cache key from `(op, lhs_id, rhs_id)`.
    pub(in crate::hir_codegen) fn for_op(op: axle_hir::ArithOp, lhs_id: u64, rhs_id: u64) -> Self {
        Self {
            op_tag: std::mem::discriminant(&op),
            lhs_id,
            rhs_id,
        }
    }
}

/// Key for the per-block GEP CSE cache. Identity-based — two GEPs
/// with the same `(base, index, elem_ty, shape)` produce the same
/// SSA pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GepCacheKey {
    pub base: u64,
    /// For array index GEPs this is the SSA value-ref of the index
    /// expression. For struct/tuple field GEPs (`struct_field == true`)
    /// it is the literal field index — those are u32 constants, so
    /// reusing the same field name in the same block must hit the
    /// cache regardless of how the index was first lowered.
    pub index: u64,
    pub elem_ty: u64,
    /// `true` for the two-index `[0, i]` shape used by
    /// fixed-length arrays; `false` for the flat `[i]` shape used
    /// by every other pointer wrapper. Distinct shapes don't share
    /// cache entries even if `base`/`index`/`elem_ty` line up.
    pub two_index: bool,
    /// Distinguishes struct-field GEPs (`build_struct_gep`) from
    /// array index GEPs (`build_in_bounds_gep`). Without this flag a
    /// struct field index `1` would alias with an array index whose
    /// SSA value-ref happens to be `1` (vanishingly unlikely, but
    /// the LLVM ops are different shapes — keep separate cache
    /// slots).
    pub struct_field: bool,
}
