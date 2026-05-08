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
//! so downstream call sites read `cg.state.locals` etc.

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
}

/// LLVM-side cleanup action emitted before any function-exit
/// terminator. Currently only mutex release; future variants might
/// cover refcount drops or arena pin/unpin.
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
/// `try_catch_stmt` lowering pops its scope.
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
    pub(crate) fn store_and_branch<'hir>(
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

/// Per-function ephemeral codegen state.
#[derive(Default)]
pub(crate) struct EmitState<'ctx> {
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
    /// `LocalId.0` → its storage slot.
    ///
    /// A single map per category (idem `params`) so the
    /// `Direct` (immutable SSA) vs `Alloca` (mutable / address-taken)
    /// distinction lives in the type system rather than across two
    /// parallel HashMaps that readers had to cascade through.
    pub(crate) locals: HashMap<u32, slot::LocalSlot<'ctx>>,
    /// `LocalId.0` → static element count of the heap buffer the
    /// local addresses, when sema lowered the var-decl from a
    /// `T[N]` / `T[N](v)` form with a constant N. Populated by
    /// `var_decl::lower_variable_decl` from the init expression's
    /// `HirExprKind::ArrayRepeat { count: const }` /
    /// `MallocArray { count: const }` shape.
    ///
    /// Consumed by `mem::index::compute_index_gep`: when the
    /// receiver is a `Local(id)` registered here, the GEP uses
    /// the `[N x elem]` two-index typed shape instead of a flat
    /// byte/elem GEP. The typed shape preserves the buffer-size
    /// info that LLVM's SCEV / IndVarSimplify uses to widen i32
    /// inductions to i64 + tighten the LV cost model — without it
    /// LV mis-vectorises strided-store loops (e.g. sieve of
    /// Eratosthenes) into N-way scatter, which scalarises on
    /// x86-64 and ends up slower than the original scalar loop.
    /// clang and rustc reach the same IR shape natively because
    /// their array indexing always emits typed GEPs.
    pub(crate) heap_buf_sizes: HashMap<u32, u64>,
    /// `ParamId.0` → its storage slot. See [`slot::ParamSlot`] for
    /// the `Direct` vs `Alloca` rules; `param_analysis::mutated_param_ids`
    /// is the source of truth for which kind a given param gets.
    pub(crate) params: HashMap<u32, slot::ParamSlot<'ctx>>,
    /// Stack of loop contexts for `break` / `continue` resolution.
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    /// LIFO stack of statements registered by `defer stmt;`. Each
    /// `emit_body` pushes a fresh frame; `flush_pending_defers` pops
    /// the top before each terminator.
    pub(crate) defer_stack: Vec<Vec<axle_hir::HirStmt>>,
    /// Stack of `try { ... } catch { ... }` scopes the
    /// builder is currently lowering inside. A `throw` statement
    /// emitted while this stack is non-empty branches to the
    /// innermost scope's dispatch BB instead of the unconditional
    /// `__axle_throw` + `unreachable` (which still applies outside
    /// any try-scope). See [`TryScope`] for the scope payload —
    /// slot allocas + dispatch BB.
    pub(crate) try_catch_stack: Vec<TryScope<'ctx>>,
    /// Per-function arena-usage decision.
    ///
    /// - `None` (default) — body has not been scanned yet for the
    ///   current function. Reading this slot before
    ///   `emit_body::pre_scan_arena_usage` runs is a bug; every
    ///   `emit_arena_reset_if_used` call site `debug_assert!`s on
    ///   `Some(_)` so a regression that flushes a return before
    ///   the pre-scan ran is caught immediately rather than
    ///   silently emitting (or not emitting) the wrong runtime call.
    /// - `Some(true)` — body contains at least one
    ///   `HirExprKind::ArenaAlloc`. Every return / throw / unwind
    ///   path emits a single `axle_arena_reset()` runtime call
    ///   right before the terminator so the bump-pointer arena's
    ///   chunks return to the freelist instead of leaking across
    ///   calls.
    /// - `Some(false)` — body never touches the arena. The
    ///   `emit_arena_reset_if_used` short-circuit costs zero IR.
    ///
    /// Reset to `None` between functions via the
    /// `EmitState::default()` baseline that
    /// `reset_per_function_state` installs; explicitly populated
    /// at the start of `emit_body` from
    /// `function_body_uses_arena(&f.body)`.
    pub(crate) function_uses_arena: Option<bool>,
    /// LLVM-side cleanup stack ran on `return` / `throw`. Each
    /// `synchronized` block pushes a `MutexUnlock` cleanup; the
    /// terminator paths walk the stack top-to-bottom and emit a
    /// runtime call before the actual `ret` / `unreachable`.
    /// Without this, an early-return inside a `synchronized` block
    /// would leak the mutex.
    pub(crate) cleanup_stack: Vec<Vec<Cleanup<'ctx>>>,
    /// Per-basic-block load cache: avoids re-emitting `load Local`
    /// when the same id is read more than once with no intervening
    /// store / call / branch. Source patterns like `si * si` or
    /// `arr[i] + arr[i + 1]` collapse to one load instead of two.
    /// Stores are folded back into the cache as a forward — a
    /// `local = local + 1` collapses to `add + store` instead of
    /// `add + store + load`. Invalidation is conservative (full
    /// clear on call, on `&local`, on block change). At -O1+ mem2reg
    /// + GVN produce the same shape; the cache makes -O0 IR mirror it.
    pub(crate) local_load_cache: HashMap<u32, inkwell::values::BasicValueEnum<'ctx>>,
    /// Per-basic-block heap-pointer cache: when a `Local` / `Param`
    /// of a heap-pointer type (`HeapOwned<T>`, `HeapShared<T>`,
    /// `Borrow<T>`, `ArenaRef<T>`) is indexed multiple times in the
    /// same block — e.g. `arr[i] = arr[j] + 1` or a tight `arr[idx]`
    /// loop body — `heap_pointer_payload` would otherwise re-emit
    /// `load ptr, ptr %slot` for every access. The cache collapses
    /// those reloads to a single SSA pointer for the duration of
    /// the block. Same lifecycle / invalidation rules as
    /// `local_load_cache`; piggybacks on `load_cache_block`.
    pub(crate) heap_ptr_cache: HashMap<HeapPtrSlot, PointerValue<'ctx>>,
    /// `BasicBlock` the load + heap-ptr caches are valid for. When
    /// the builder moves to a different block, the next access
    /// clears both caches before reading.
    pub(crate) load_cache_block: Option<BasicBlock<'ctx>>,
    /// Function-scoped heap-pointer cache: holds entries whose
    /// definition site is the function entry block (so it dominates
    /// every other BB in the function). A `let arr : i32[N] = i32[N]`
    /// at top-level lowers to `malloc + store` in entry; the SSA
    /// pointer value is reusable everywhere downstream without
    /// re-emitting `load ptr, ptr %arr`. Tight loops over the same
    /// array (matmul, GoL, sieve) used to pay one such load per
    /// iteration and per access at -O0.
    ///
    /// Invalidated only on writes through the same slot
    /// (`Assign(Local(id), …)`) or on calls that are not provably
    /// alias-free (any pointer-typed argument). Block changes do
    /// **not** invalidate — the dominance contract is established
    /// at insertion time.
    pub(crate) heap_ptr_cache_fn: HashMap<HeapPtrSlot, PointerValue<'ctx>>,
    /// The function's entry basic block. Used as the dominance
    /// reference: any SSA value defined in this BB dominates every
    /// other BB in the function, so it's safe to cache function-
    /// wide. Set by `enter_function` at the start of each body
    /// emission and cleared on exit.
    pub(crate) entry_block: Option<BasicBlock<'ctx>>,
    /// `LocalId.0` → its sema-decided storage class. Populated at
    /// function-body entry from `HirFunction.locals`. Read by
    /// `lower_variable_decl` to pick between an alloca + store +
    /// load chain and a direct SSA binding.
    ///
    /// Locals absent from the map default to `Alloca` — covers
    /// match-pattern binders that haven't been routed through the
    /// slot_class pass yet.
    pub(crate) local_slot_classes: HashMap<u32, axle_hir::SlotClass>,
    /// Per-basic-block GEP CSE cache: `(base ptr identity, index
    /// SSA identity, source element-type identity, two-index flag)`
    /// → freshly computed `PointerValue`. GEPs are pure pointer
    /// arithmetic — two of them with the same SSA operands and the
    /// same source type produce equivalent results, so collapsing
    /// repeats inside one block (e.g. `arr[i] = arr[i] + arr[i-1]`)
    /// drops needless `getelementptr` instructions at -O0. Cleared
    /// in lockstep with `local_load_cache` / `heap_ptr_cache` on
    /// block change.
    ///
    /// The keys are raw `usize` value-ref pointers; identity
    /// equality is enough since reused SSA values keep the same
    /// underlying `LLVMValueRef`. Cache miss on different SSA
    /// operands is the right behaviour even when the operands hold
    /// the same numeric value (LLVM-O2's GVN handles structural
    /// equivalence — at -O0 we only chase identity hits).
    pub(crate) gep_cache: HashMap<GepCacheKey, PointerValue<'ctx>>,
    /// Per-basic-block GEP store-forwarding cache: when a value `V`
    /// is stored to a GEP pointer `G`, and a later load from the
    /// **same SSA pointer** `G` occurs in the same block before any
    /// aliasing event, return `V` directly instead of emitting a
    /// real load.
    ///
    /// Source pattern: `arr[col] = arr[col] + arr[col-1]; if (arr[col] > N)`
    /// — three GEPs, but the trailing `arr[col]` read is a load
    /// from the SSA pointer we just stored to. At -O0 this collapses
    /// the explicit `load i32, ptr %lv.idx` into a reuse of the
    /// stored value; mem2reg + GVN do the same at -O1+.
    ///
    /// Keys are raw `LLVMValueRef` pointer-identity (`PointerValue`'s
    /// `as_value_ref() as usize`). Identity is sufficient because two
    /// GEPs that produce the same SSA pointer share their underlying
    /// `LLVMValueRef`; numerically-equivalent-but-distinct GEPs
    /// (different SSA index expressions) miss the cache, which is
    /// the conservative answer: they could alias the same address
    /// or not, and only LLVM's alias analysis can tell. Cache miss
    /// in that scenario is a missed opportunity, never a wrong
    /// value.
    ///
    /// Invalidation: any store to a *different* SSA GEP clears the
    /// cache (a numerically-aliased index could overwrite); any
    /// non-pure call clears it (alias-leaking through pointer
    /// arguments); block change clears it (the cache is BB-scoped).
    pub(crate) gep_value_cache: HashMap<u64, BasicValueEnum<'ctx>>,
    /// Per-basic-block arithmetic CSE: `(op_tag, lhs_id, rhs_id)` →
    /// previously emitted result. Key components:
    ///   * `op_tag`  — discriminant of the [`ArithOp`] (one byte) so
    ///     `Add`/`Sub`/`Mul`/`Div`/`Mod` keep distinct cache slots.
    ///   * `lhs_id`, `rhs_id` — `LLVMValueRef` identity of the SSA
    ///     operands. Two arith ops with the same operator and same
    ///     SSA operands produce the same SSA result, so we can
    ///     reuse it.
    ///
    /// Drops repeated `(row-1) * 50`, `row * 32`, `row * 50`, …
    /// computations within a single basic block — the Game-of-Life
    /// neighbour walk and the matmul inner kernel rebuild these
    /// expressions from the AST shape every visit, and at -O0
    /// no GVN runs to merge them.
    ///
    /// Pure arithmetic has no aliasing concerns — calls and `&local`
    /// can't change the SSA value of a previously emitted `add`/`mul`.
    /// `clear_local_load_cache` still wipes this cache alongside the
    /// load caches; that's over-conservative but cheap, and the cache
    /// is naturally cleared by the per-block rotation anyway.
    ///
    /// Float ops are intentionally **not** cached: their result
    /// depends on FP rounding/exception flags that the surrounding
    /// IR may rely on, and reusing a previously emitted FP add
    /// across distant uses can mask UB the user wanted to keep.
    pub(crate) arith_cache: HashMap<ArithCacheKey, BasicValueEnum<'ctx>>,
    /// Stack-alloca slots registered for `@llvm.lifetime.{start,end}`
    /// emission (audit 3.1.8 / 3.1.9). Every
    /// [`super::super::ProgramCodegen::build_entry_alloca`] call
    /// pushes its slot; every clean function-exit
    /// ([`super::super::exit::ExitReason`]) pops the whole vec and
    /// emits a matching `lifetime.end`. Reset to empty between
    /// functions through the `Default` impl.
    pub(crate) lifetime_slots: Vec<LifetimeSlot<'ctx>>,
}

/// Key for the per-block arithmetic CSE cache. `op_tag` is the
/// numeric discriminant of [`axle_hir::ArithOp`], `lhs_id` /
/// `rhs_id` are SSA pointer-identity (`LLVMValueRef as u64`). Using
/// `u64` (not `usize`) keeps the keys 64-bit on 32-bit hosts so the
/// cache stays sound regardless of host pointer width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ArithCacheKey {
    pub op_tag: u8,
    pub lhs_id: u64,
    pub rhs_id: u64,
}

impl ArithCacheKey {
    /// Stable u8 tag for an [`axle_hir::ArithOp`] — co-located with the
    /// cache key so adding a new variant fails to compile here rather
    /// than silently producing collisions in the CSE table. Audit
    /// Phase F5 moved this off `ops/mod.rs::arith_op_tag`.
    pub(crate) fn op_tag(op: axle_hir::ArithOp) -> u8 {
        match op {
            axle_hir::ArithOp::Add => 0,
            axle_hir::ArithOp::Sub => 1,
            axle_hir::ArithOp::Mul => 2,
            axle_hir::ArithOp::Div => 3,
            axle_hir::ArithOp::Mod => 4,
        }
    }

    /// Build a cache key from `(op, lhs_id, rhs_id)`.
    pub(crate) fn for_op(op: axle_hir::ArithOp, lhs_id: u64, rhs_id: u64) -> Self {
        Self {
            op_tag: Self::op_tag(op),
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
