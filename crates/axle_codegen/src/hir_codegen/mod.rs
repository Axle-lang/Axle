//! Code generator that consumes [`HirProgram`] directly.
//!
//! Three passes:
//!   1. Declare LLVM struct types for every user type (see
//!      [`decl_types`]).
//!   2. Declare the LLVM signature of every `HirFunction`.
//!   3. Emit each function body — expression and statement dispatchers
//!      are exhaustive over every `HirExprKind` / `HirStmtKind`.
//!
//! Runtime symbols (`__axle_throw`, arena/refcount helpers, stdlib
//! `__axle_stdlib_*` externs) are declared lazily on first use by
//! the lowerers — see [`misc`] and [`builtins`].

pub mod aggregates;
mod alloca;
pub mod allocation;
mod array_storage;
pub mod assignment;
pub mod builtins;
pub mod calls;
pub mod casts;
pub mod concurrency;
pub mod control;
pub mod decl_types;
pub mod exceptions;
pub mod expr;
pub mod functions;
mod inline_hint;
pub mod logic;
pub mod loops;
mod lowering;
pub mod match_expr;
pub mod mem;
pub mod misc;
pub mod numeric;
pub mod ops;
mod param_analysis;
mod param_attrs;
pub mod pending;
pub mod runtime_call;
mod spill;
pub mod stmt;
pub mod strings;
pub mod synchronized;
mod termination;
pub mod types;

use crate::error::{internal_err, msg, CodegenError};
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;
use inkwell::basic_block::BasicBlock;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{InitializationConfig, Target, TargetMachine};
use inkwell::values::{GlobalValue, PointerValue};
use std::collections::HashMap;

/// Break/continue targets for the currently-enclosing loop.
#[derive(Clone, Copy)]
pub(crate) struct LoopContext<'ctx> {
    pub(crate) continue_block: BasicBlock<'ctx>,
    pub(crate) break_block: BasicBlock<'ctx>,
}

/// Compile an HIR program into a fresh LLVM module (empty stdlib metadata).
///
/// The caller owns the [`Context`] so multiple modules can share one.
pub fn compile_hir_to_module<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta(hir, context, module_name, &StdlibMetadata::with_defaults())
}

/// Like [`compile_hir_to_module`] but with explicit stdlib metadata
/// so the [`crate::abi_resolver::AbiResolver`] can route internal
/// roles through the metadata's `internal_functions` map.
pub fn compile_hir_to_module_with_meta<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    let mut cg =
        ProgramCodegen::new(context, module_name, meta.clone(), hir).map_err(|e| vec![e])?;
    cg.compile(hir)?;
    Ok(cg.into_module())
}

/// Audit W3.2 / W3.4 / W3.5: per-function lifetime guard.
///
/// `emit_body` constructs an `EmitFnCtx` wrapping the program-wide
/// [`ProgramCodegen`]. Per-function state on the wrapped `cg.state`
/// (locals, params, defer_stack, loop_stack, current_class,
/// current_this) is reset implicitly by [`EmitFnCtx::drop`] when
/// the guard goes out of scope at function-body exit — no more
/// explicit `cg.reset_per_function_state()` book-keeping at every
/// emit_body site, no more risk of forgetting it on an early
/// return.
///
/// `Deref` / `DerefMut` to `ProgramCodegen` keep every existing
/// helper signature (`fn foo(cg: &mut ProgramCodegen)` etc.)
/// callable through the guard via `&mut *emit`. The full audit
/// vision (state moved INTO `EmitFnCtx`, parameterised by `'ef`)
/// is W2.4/W2.5-style call-site migration territory; this commit
/// achieves the cleanup-via-Drop intent of W3.5 with a minimal
/// surface footprint.
pub(crate) struct EmitFnCtx<'cg, 'ctx, 'hir> {
    pub(crate) cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
}

impl<'cg, 'ctx, 'hir> EmitFnCtx<'cg, 'ctx, 'hir> {
    pub(crate) fn new(cg: &'cg mut ProgramCodegen<'ctx, 'hir>) -> Self {
        // Pre-check: the previous body must have left every per-fn
        // stack drained. We're not unwinding here, so a panic from
        // a leaked stack is the right failure mode — surfaces the
        // bug at the function boundary instead of producing IR
        // against the wrong scope.
        cg.assert_per_function_state_clean();
        // Reset BEFORE the body runs so a previous function's
        // leftover state can never leak into the new lowering.
        cg.reset_per_function_state();
        Self { cg }
    }
}

impl<'cg, 'ctx, 'hir> std::ops::Deref for EmitFnCtx<'cg, 'ctx, 'hir> {
    type Target = ProgramCodegen<'ctx, 'hir>;
    fn deref(&self) -> &Self::Target {
        self.cg
    }
}

impl<'cg, 'ctx, 'hir> std::ops::DerefMut for EmitFnCtx<'cg, 'ctx, 'hir> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.cg
    }
}

impl<'cg, 'ctx, 'hir> Drop for EmitFnCtx<'cg, 'ctx, 'hir> {
    fn drop(&mut self) {
        // **Drop must never panic.** If `emit_body` was unwinding
        // because of a panic deeper in the lowering, panicking here
        // (panic-in-panic) aborts the whole process and masks the
        // original error. The leak asserts that used to live in
        // `reset_per_function_state` were moved to the dedicated
        // `assert_per_function_state_clean` helper, called by the
        // success path (`emit_body`) and by the next `EmitFnCtx::new`
        // — both of which run with no unwind in flight.
        //
        // The reset itself is just an assignment to `EmitState::default()`,
        // which can't panic (no allocator failure paths reachable from
        // primitive defaults), so it stays in Drop and guarantees that
        // a leaked state in fn N can never observably leak into fn N+1.
        self.cg.reset_per_function_state();
    }
}

/// Per-function ephemeral codegen state.
///
/// Vague 5 of the rearchitecture (`AXLE_REARCHITECTURE.md` §3.5 / F-03)
/// extracts these fields out of [`ProgramCodegen`] (the god-object) so
/// that:
///
/// 1. `emit_function` resets them through a single `Default::default()`
///    swap rather than reaching into half a dozen scattered fields.
/// 2. The state shape is named, documented, and constructible in
///    isolation — useful for unit-testing helpers that depend on it.
/// 3. P-35 ("`current_class` / `current_this` duplicated") is closed
///    by lifecycle: nothing per-function exists outside this struct.
///
/// `EmitState` is held as a sub-field of `ProgramCodegen` (`cg.state`) so
/// downstream call sites read `cg.state.locals` etc. The eventual
/// stricter form keeps `EmitState<'ctx, 'ef>` parameterised by a
/// shorter `'ef` ("emit-fn") lifetime that the borrow checker would
/// reject as outliving any single body — that finalisation is queued.
#[derive(Default)]
pub(crate) struct EmitState<'ctx> {
    /// `TypeId.0` of the class whose method/ctor/dtor body is being
    /// lowered, or `None` for a free function. Set from
    /// `f.kind.class()` at the start of `emit_body` (vague 5 / F-37).
    pub(crate) current_class: Option<u32>,
    /// `ParamId.0` of the implicit `self`, `None` outside methods.
    /// Consumed by `aggregates::this_expr` — keeps lowering free of
    /// the hardcoded `ParamId(0)` assumption.
    pub(crate) current_this: Option<u32>,
    /// `LocalId.0` → alloca pointer.
    pub(crate) locals: HashMap<u32, PointerValue<'ctx>>,
    /// `LocalId.0` → direct SSA value, for locals that are bound
    /// once and never written through (today: for-of induction
    /// variables, which sema's Phase 2.4 fix marks `Const`). Skipping
    /// the alloca + per-block load triple is what mem2reg does at
    /// -O1+; the map gives -O0 the same shape.
    pub(crate) direct_locals: HashMap<u32, inkwell::values::BasicValueEnum<'ctx>>,
    /// `ParamId.0` → alloca pointer. Populated only for params
    /// that are mutated or have their address taken; read-only
    /// params live in `direct_params` instead.
    pub(crate) params: HashMap<u32, PointerValue<'ctx>>,
    /// `ParamId.0` → incoming SSA value, for parameters that
    /// `param_analysis::mutated_param_ids` proved are read-only.
    /// Skipping the entry-block alloca + load round-trip removes
    /// 4 IR instructions per use at -O0; mem2reg produces the same
    /// shape at -O1+ but doesn't run at -O0.
    pub(crate) direct_params: HashMap<u32, inkwell::values::BasicValueEnum<'ctx>>,
    /// Stack of loop contexts for `break` / `continue` resolution.
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    /// LIFO stack of statements registered by `defer stmt;`. Each
    /// `emit_body` pushes a fresh frame; `flush_pending_defers` pops
    /// the top before each terminator.
    pub(crate) defer_stack: Vec<Vec<axle_hir::HirStmt>>,
    /// Audit W5.1: stack of `try { ... } catch { ... }` scopes the
    /// builder is currently lowering inside. A `throw` statement
    /// emitted while this stack is non-empty branches to the
    /// innermost scope's dispatch BB instead of the unconditional
    /// `__axle_throw` + `unreachable` (which still applies outside
    /// any try-scope). See `exceptions::TryScope` for the scope
    /// payload — slot allocas + dispatch BB.
    pub(crate) try_catch_stack: Vec<TryScope<'ctx>>,
    /// Audit P5 Tâche F: set when the function being lowered
    /// contains any `HirExprKind::ArenaAlloc`. `lower_return` and
    /// `emit_default_return` honour this by emitting a single
    /// `axle_arena_reset()` runtime call right before the
    /// terminator, so the bump-pointer arena's chunks return to the
    /// freelist instead of leaking across calls.
    pub(crate) function_uses_arena: bool,
    /// LLVM-side cleanup stack ran on `return` / `throw`. Each
    /// `synchronized` block pushes a `MutexUnlock` cleanup; the
    /// terminator paths walk the stack top-to-bottom and emit a
    /// runtime call before the actual `ret` / `unreachable`.
    /// Without this, an early-return inside a `synchronized` block
    /// would leak the mutex (audit `axle_unfinished_audit.md` §1).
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
}

/// Identifies the alloca slot a heap-pointer load reads from. Mirrors
/// the `Local` / `Param` dispatch in `mem::receiver_base_ptr` so the
/// cache key tracks the slot kind alongside its id.
#[derive(Hash, Eq, PartialEq, Clone, Copy, Debug)]
pub(crate) enum HeapPtrSlot {
    Local(u32),
    Param(u32),
}

/// LLVM-side cleanup action emitted before any function-exit
/// terminator. Currently only mutex release; future variants might
/// cover refcount drops or arena pin/unpin.
#[derive(Clone, Copy)]
pub(crate) enum Cleanup<'ctx> {
    MutexUnlock(PointerValue<'ctx>),
}

/// Audit W5.1: per-`try {…}` scope state kept on `EmitState` while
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
}

/// Carrier for the HIR-driven compilation state.
///
/// Program-wide fields (context, module, hir, indices, type_mapper,
/// stdlib_meta, string_globals, functions table, thunk counter) live
/// here. Per-function ephemeral fields live in [`EmitState`].
pub(crate) struct ProgramCodegen<'ctx, 'hir> {
    pub(crate) context: &'ctx Context,
    pub(crate) module: Module<'ctx>,
    pub(crate) builder: inkwell::builder::Builder<'ctx>,
    pub(crate) type_mapper: types::HirTypeMapper<'ctx>,
    /// The `HirProgram` currently being lowered. Borrowed from the
    /// caller so sub-emitters can query type / method / base-class
    /// relationships directly instead of maintaining redundant
    /// mirror maps.
    pub(crate) hir: &'hir HirProgram,
    pub(crate) functions: Vec<inkwell::values::FunctionValue<'ctx>>,
    /// Pre-computed indices over `hir` — ctor map, base-class
    /// chain, name ↔ TypeId reverse index, plus the full
    /// `TypeId → &HirTypeDef` map for O(1) method resolution.
    /// Populated in `compile`; immutable afterwards.
    pub(crate) indices: axle_hir::TypeIndices<'hir>,
    /// Lazily-allocated LLVM globals backing string literals,
    /// keyed by `StringId.0`. The literal bodies themselves live on
    /// `HirProgram::strings` and are read via `cg.hir.strings[id]`.
    pub(crate) string_globals: HashMap<u32, GlobalValue<'ctx>>,
    /// Stdlib metadata used by [`crate::abi_resolver::AbiResolver`] to
    /// resolve internal roles to LLVM symbol names.
    pub(crate) stdlib_meta: StdlibMetadata,
    /// Monotonic counter for synthesising unique LLVM thunk names
    /// (`__axle_spawn_thunk_<n>`). Bumped by `concurrency::spawn_expr`
    /// every time it emits a thunk.
    pub(crate) thunk_counter: u32,
    /// Per-function ephemeral state. Reset by
    /// [`ProgramCodegen::reset_per_function_state`] at the start of every
    /// `emit_body`.
    pub(crate) state: EmitState<'ctx>,
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    pub(crate) fn new(
        context: &'ctx Context,
        module_name: &str,
        stdlib_meta: StdlibMetadata,
        hir: &'hir HirProgram,
    ) -> Result<Self, CodegenError> {
        // Initialize the native target so the module carries a valid
        // triple for `binary::compile_module_to_object`. Propagate
        // failures as internal codegen errors rather than panicking —
        // LLVM built without the host backend (CI, minimal Docker
        // images) would otherwise crash the whole process.
        Target::initialize_native(&InitializationConfig::default())
            .map_err(|e| internal_err(msg::llvm_native_target_init(e)))?;
        let module = context.create_module(module_name);
        module.set_triple(&TargetMachine::get_default_triple());
        let builder = context.create_builder();
        let mut type_mapper = types::HirTypeMapper::new(context);
        type_mapper.set_stdlib_handle_classes(&hir.stdlib_handle_classes);
        Ok(Self {
            context,
            module,
            builder,
            type_mapper,
            hir,
            functions: Vec::new(),
            indices: axle_hir::TypeIndices::default(),
            string_globals: HashMap::new(),
            stdlib_meta,
            thunk_counter: 0,
            state: EmitState::default(),
        })
    }

    pub(crate) fn into_module(self) -> Module<'ctx> {
        self.module
    }

    /// Reset all per-function ("EmitState"-shape) fields to their
    /// fresh-function defaults.
    ///
    /// Vague 5 of the rearchitecture (`AXLE_REARCHITECTURE.md` §3.5 /
    /// F-03) plans to lift these fields into a dedicated
    /// `EmitState<'ctx, 'ef>` struct whose lifetime makes leakage
    /// across function bodies a compile error. Until that lands, this
    /// method centralises the reset logic so `emit_body` can't
    /// accidentally forget one of the per-function fields and let
    /// state leak from an earlier body — the failure mode behind P-35.
    ///
    /// In debug builds, the `assert!`s below also trip if a previous
    /// body left a non-empty `loop_stack` / `defer_stack`, surfacing
    /// the bug at the boundary instead of letting it produce IR
    /// against the wrong scope.
    pub(crate) fn reset_per_function_state(&mut self) {
        // Pure reset, no asserts. Called by `EmitFnCtx::new` (after
        // the asserts in `assert_per_function_state_clean` have
        // already run) and by `EmitFnCtx::drop` (where panicking
        // would abort during unwind). The leak detection lives in
        // `assert_per_function_state_clean`; this routine just
        // restores the default per-function shape.
        self.state = EmitState::default();
    }

    /// Trip a `debug_assert!` if any per-function state leaked
    /// across function boundaries — `loop_stack`, `defer_stack`,
    /// `try_catch_stack`, `cleanup_stack` should all be empty
    /// between bodies.
    ///
    /// **Never call this from a Drop impl.** A leaked stack panics
    /// here, and panicking inside `Drop` aborts the process when
    /// the caller is already unwinding — masking the original
    /// error. Use it instead from non-unwinding sites:
    /// `EmitFnCtx::new` (pre-check before reset) and the success
    /// tail of `functions::emit_body`.
    pub(crate) fn assert_per_function_state_clean(&self) {
        debug_assert!(
            self.state.loop_stack.is_empty(),
            "loop_stack leaked across functions: {} frame(s) still pending",
            self.state.loop_stack.len(),
        );
        debug_assert!(
            self.state.defer_stack.is_empty(),
            "defer_stack leaked across functions: {} frame(s) still pending",
            self.state.defer_stack.len(),
        );
        debug_assert!(
            self.state.try_catch_stack.is_empty(),
            "try_catch_stack leaked across functions: {} scope(s) still pending",
            self.state.try_catch_stack.len(),
        );
        debug_assert!(
            self.state.cleanup_stack.is_empty(),
            "cleanup_stack leaked across functions: {} frame(s) still pending",
            self.state.cleanup_stack.len(),
        );
    }

    /// Lower a [`HirExpr`] to its LLVM [`BasicValueEnum`].
    ///
    /// Thin method wrapper over [`expr::lower`] so call sites read
    /// `cg.lower_expr(e)` instead of `expr::lower(cg, e)`.
    pub(crate) fn lower_expr(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        expr::lower(self, expr)
    }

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
    fn rotate_caches_for_current_block(&mut self) -> bool {
        let current = self.builder.get_insert_block();
        if self.state.load_cache_block != current {
            self.state.local_load_cache.clear();
            self.state.heap_ptr_cache.clear();
            self.state.load_cache_block = current;
            true
        } else {
            false
        }
    }

    /// Look up a previously-cached `Local(id)` load for the current
    /// basic block. Returns `None` if no cache entry exists or the
    /// builder has moved to a different block since the cache was
    /// populated.
    pub(crate) fn cached_local_load(
        &mut self,
        id: u32,
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.local_load_cache.get(&id).copied()
    }

    /// Record a freshly-emitted `Local(id)` load so the next read
    /// in the same block can short-circuit. Mirrors
    /// [`Self::cached_local_load`]'s block-change reset.
    pub(crate) fn record_local_load(
        &mut self,
        id: u32,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.local_load_cache.insert(id, value);
    }

    /// Drop every cached load — used after function calls
    /// (callee may write through aliased pointers) and on `&local`
    /// (defensively pessimistic). Heap-pointer entries follow the
    /// same fate: a callee that observed `&arr` could `realloc`
    /// behind our back, so any cached buffer pointer is suspect.
    pub(crate) fn clear_local_load_cache(&mut self) {
        self.state.local_load_cache.clear();
        self.state.heap_ptr_cache.clear();
    }

    /// Per-block cache lookup for the heap-buffer pointer behind
    /// `slot`. Returns `None` when the cache is stale (block change)
    /// or the slot wasn't previously recorded.
    pub(crate) fn cached_heap_ptr(&mut self, slot: HeapPtrSlot) -> Option<PointerValue<'ctx>> {
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.heap_ptr_cache.get(&slot).copied()
    }

    /// Record a freshly-emitted heap-pointer load so the next index
    /// into the same `slot` in the same block reuses the SSA pointer
    /// instead of re-loading from the alloca.
    pub(crate) fn record_heap_ptr(&mut self, slot: HeapPtrSlot, value: PointerValue<'ctx>) {
        self.rotate_caches_for_current_block();
        self.state.heap_ptr_cache.insert(slot, value);
    }

    /// Drop the cached heap-buffer pointer for `slot` after a write
    /// through the same alloca. A `local = otherArr` style assignment
    /// invalidates any prior buffer pointer for that local; the next
    /// `arr[i]` access must reload to observe the new buffer.
    pub(crate) fn invalidate_heap_ptr(&mut self, slot: HeapPtrSlot) {
        self.state.heap_ptr_cache.remove(&slot);
    }

    /// Emit every pending [`Cleanup`] before a function-exit
    /// terminator (`lower_return` / `throw_stmt`). Walks the stack
    /// top-to-bottom; frames stay in place so the owning
    /// `synchronized_stmt` can still pop on normal block exit (the
    /// `current_block_is_terminated` guard there avoids double-emission).
    pub(crate) fn emit_pending_cleanups(&mut self) -> Result<(), CodegenError> {
        let frames: Vec<Vec<Cleanup<'ctx>>> =
            self.state.cleanup_stack.iter().rev().cloned().collect();
        for frame in frames {
            for cleanup in frame.iter().rev() {
                synchronized::emit_cleanup(self, *cleanup)?;
            }
        }
        Ok(())
    }

    /// Emit any deferred statements registered in the current function
    /// frame in LIFO order, without popping the frame itself (`return`
    /// may be the first of several terminators in a body). Returns
    /// early on the first error so partial emission stays consistent.
    pub(crate) fn flush_pending_defers(&mut self) -> Result<(), CodegenError> {
        // ★ KEY FIX (P-32, AXLE_REARCHITECTURE.md §2.9 / F-32): if
        // `stmt::lower` returns Err, the popped stmt would be lost.
        // We restore it on the failure path so the defer stack stays
        // coherent — a later retry can resume from the same point
        // instead of silently dropping the deferred statement.
        loop {
            let Some(stmt) = self
                .state
                .defer_stack
                .last_mut()
                .and_then(|frame| frame.pop())
            else {
                return Ok(());
            };
            if let Err(e) = stmt::lower(self, &stmt) {
                if let Some(frame) = self.state.defer_stack.last_mut() {
                    frame.push(stmt);
                }
                return Err(e);
            }
        }
    }

    /// The default opaque LLVM pointer type (`ptr` in textual IR).
    /// Centralises the `self.context.ptr_type(AddressSpace::default())`
    /// chain so every site that just wants "a pointer" reads the same.
    pub(crate) fn opaque_ptr_type(&self) -> inkwell::types::PointerType<'ctx> {
        self.context.ptr_type(inkwell::AddressSpace::default())
    }

    /// The canonical placeholder value for `HirType::Unit`. Unit is
    /// size-1 at the HIR level (to keep expression slots populated),
    /// so any site that needs "a zero of Unit" uses an `i8 0`.
    pub(crate) fn unit_placeholder(&self) -> inkwell::values::BasicValueEnum<'ctx> {
        self.context.i8_type().const_zero().into()
    }

    /// LLVM `i1` constant for a bool literal.
    pub(crate) fn const_bool(&self, b: bool) -> inkwell::values::IntValue<'ctx> {
        self.context.bool_type().const_int(b as u64, false)
    }

    /// LLVM `i32 0` — the first GEP index on array / struct address
    /// computations.
    pub(crate) fn const_i32_zero(&self) -> inkwell::values::IntValue<'ctx> {
        self.context.i32_type().const_zero()
    }

    /// Extract the basic value returned by a runtime / user call,
    /// escalating to `CodegenError::Internal(msg)` when the callee
    /// actually returned `void`.
    pub(crate) fn call_basic_value(
        &self,
        site: inkwell::values::CallSiteValue<'ctx>,
        msg: impl Into<String>,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        site.try_as_basic_value()
            .left()
            .ok_or_else(|| internal_err(msg))
    }

    /// Resolve a top-level `FunctionId` to its LLVM `FunctionValue`.
    /// Single source of truth so call-sites can stop duplicating the
    /// bounds-checked `self.functions.get(id.0 as usize).copied()`
    /// pattern.
    pub(crate) fn resolve_function(
        &self,
        id: axle_hir::FunctionId,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.functions
            .get(id.0 as usize)
            .copied()
            .ok_or_else(|| internal_err(msg::function_not_registered(id)))
    }

    /// Resolve `(class TypeId, MethodId)` to its LLVM `FunctionValue`
    /// by reading the class's method list via `TypeIndices.class_defs`
    /// — O(1).
    pub(crate) fn resolve_method(
        &self,
        class: axle_hir::TypeId,
        method: axle_hir::MethodId,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        let def = self
            .indices
            .class_defs
            .get(&class)
            .copied()
            .ok_or_else(|| internal_err(msg::class_type_not_found(class)))?;
        let methods = match def {
            axle_hir::HirTypeDef::Class { methods, .. } => methods,
            _ => return Err(internal_err(msg::type_id_not_class(class))),
        };
        let fn_id = methods
            .get(method.0 as usize)
            .copied()
            .ok_or_else(|| internal_err(msg::method_out_of_range(method, class)))?;
        self.resolve_function(fn_id)
    }

    /// Idempotently declare a runtime function on the current module.
    /// Returns the existing `FunctionValue` if one is already bound
    /// to `symbol`, otherwise adds it with the provided type.
    pub(crate) fn declare_runtime_fn(
        &mut self,
        symbol: &str,
        fn_ty: inkwell::types::FunctionType<'ctx>,
    ) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function(symbol) {
            return f;
        }
        self.module.add_function(symbol, fn_ty, None)
    }

    /// Three-pass compilation:
    /// 1. declare user types.
    /// 2. declare every function signature.
    /// 3. emit bodies.
    pub(crate) fn compile(&mut self, hir: &'hir HirProgram) -> Result<(), Vec<CodegenError>> {
        let mut errors = Vec::new();

        // Pass 0 — declare LLVM struct types for every user type.
        if let Err(e) = decl_types::declare_all(self, hir) {
            errors.push(e);
            return Err(errors);
        }

        for f in &hir.functions {
            if let Err(e) = functions::declare(self, f) {
                errors.push(e);
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        // Populate the derived TypeIndices in one shot.
        self.indices = axle_hir::TypeIndices::compute(hir);

        for (i, f) in hir.functions.iter().enumerate() {
            // `native fn` bodies are extern declarations — the
            // real implementation ships as a Rust `#[axle_native]`
            // symbol, matched at link time through the mangled
            // name. Emitting a placeholder body here would either
            // duplicate the symbol or shadow the FFI impl.
            if f.is_native {
                continue;
            }
            if let Err(e) = functions::emit_body(self, i, f) {
                errors.push(e);
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::HirProgram;

    #[test]
    fn compile_empty_program_produces_empty_module() {
        let context = Context::create();
        let hir = HirProgram::new();
        let module = compile_hir_to_module(&hir, &context, "empty").expect("must compile");
        // Module verifies as valid LLVM IR.
        module
            .verify()
            .expect("empty module must verify as valid LLVM IR");
        // No functions emitted.
        assert!(module.get_first_function().is_none());
    }
}
