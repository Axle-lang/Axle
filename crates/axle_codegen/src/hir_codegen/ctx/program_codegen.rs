//! `ProgramCodegen` — the program-wide carrier struct.
//!
//! Audit-target shape (`AUDIT_SEMA_CODEGEN_DEEP.md` §8.2) splits
//! the codegen state into three subtypes so the borrow checker can
//! enforce phase separation:
//!
//! * [`ModuleCg`]   — the LLVM resources mutated during emission
//!                    (module / builder / type_mapper / function
//!                    table / string globals / thunk counter).
//! * Program-wide read-mostly state — `context`, `hir`, `indices`,
//!   `stdlib_meta` — kept as direct fields on `ProgramCodegen`.
//! * [`EmitState`]   — per-function ephemeral state already lives
//!                    in its own module ([`super::emit_state`]).
//!
//! The actual struct topology in this commit is `ProgramCodegen`
//! holding a `mcg: ModuleCg` field plus the program-wide state.
//! Existing call sites read `cg.mcg.builder` / `cg.mcg.module` /
//! etc. — the move from flat fields to a sub-struct is mechanical
//! but documents the intent (write-once `functions`, `indices`)
//! at the type level. Future PRs can tighten visibility on
//! `ModuleCg` so the write-once contract becomes Rust-enforced.

use super::super::{decl_types, functions, stmt, synchronized, types};
use super::emit_state::{Cleanup, EmitState, HeapPtrSlot};
use crate::error::{internal_err, msg, CodegenError};
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{InitializationConfig, Target, TargetMachine};
use inkwell::values::{GlobalValue, PointerValue};
use std::collections::HashMap;

/// LLVM resources mutated during emission. Bundled together so the
/// "write-once" intent on [`Self::functions`] and the lazy nature
/// of [`Self::string_globals`] live next to the unconditionally
/// mutable [`Self::module`] / [`Self::builder`] pair.
pub(crate) struct ModuleCg<'ctx> {
    pub(crate) module: Module<'ctx>,
    pub(crate) builder: inkwell::builder::Builder<'ctx>,
    pub(crate) type_mapper: types::HirTypeMapper<'ctx>,
    /// LLVM-side **user-function** table indexed by `FunctionId.0`.
    /// Written once during pass 2 (`functions::declare`) and read
    /// during pass 3 (`functions::emit_body`) — body emission must
    /// not mutate it. Mutation is gated through
    /// [`Self::declare_function`] which asserts
    /// [`Self::functions_frozen`] is `false`.
    ///
    /// **Scope of the freeze invariant** — this Vec only tracks
    /// HIR-level user functions reached through `FunctionId`.
    /// Two categories of LLVM functions deliberately do **not**
    /// participate:
    ///
    /// * Runtime externs declared lazily via
    ///   [`Self::declare_runtime_fn`] (e.g. `axle_arena_alloc`,
    ///   `axle_mutex_unlock`). They are looked up by symbol name
    ///   inside the module, never by index, so adding them in
    ///   pass 3 cannot shift any `FunctionId.0`.
    /// * Spawn thunks created by
    ///   [`super::super::concurrency::thunk::build_thunk`] —
    ///   internal trampolines named `__axle_spawn_thunk_<n>` and
    ///   captured directly as `FunctionValue`, never stored in
    ///   this index.
    ///
    /// Both go through `module.add_function` directly without
    /// touching this Vec. The freeze flag therefore protects the
    /// *index stability* of `FunctionId`, not the absence of LLVM
    /// `add_function` calls during pass 3 (which is by design).
    pub(crate) functions: Vec<inkwell::values::FunctionValue<'ctx>>,
    /// Set to `true` between pass 2 and pass 3 by
    /// [`Self::freeze_functions`]. Mirrors the `IdTable::frozen`
    /// invariant in sema (audit DEEP §5.1): a pass-3 push to
    /// [`Self::functions`] would shift `FunctionId.0` indices
    /// observed by callers already lowered, producing silent IR
    /// corruption. Enforced at runtime in release builds — cost
    /// is one bool check per declared function.
    functions_frozen: bool,
    /// Lazily-allocated LLVM globals backing string literals,
    /// keyed by `StringId.0`. The literal bodies themselves live on
    /// `HirProgram::strings` and are read via `cg.hir.strings[id]`.
    pub(crate) string_globals: HashMap<u32, GlobalValue<'ctx>>,
    /// Monotonic counter for synthesising unique LLVM thunk names
    /// (`__axle_spawn_thunk_<n>`). Bumped by `concurrency::spawn_expr`
    /// every time it emits a thunk.
    pub(crate) thunk_counter: u32,
    /// Module-scoped C-string interning: every distinct text body
    /// reuses the same `i8*` global. Without dedup, every
    /// `println(int)` site emitted its own `private unnamed_addr
    /// constant [4 x i8] c"%d\0A\00"` global — eight identical
    /// `@cstr.N` symbols in the audit sample. The dedup runs at
    /// codegen-time so even private globals collapse before the
    /// LLVM `mergefunc` / global-merging pass would catch them.
    pub(crate) cstring_cache: HashMap<String, inkwell::values::PointerValue<'ctx>>,
}

impl<'ctx> ModuleCg<'ctx> {
    /// Append a freshly-declared LLVM function. Asserts the function
    /// table has not been frozen yet — pass 3 must not call this.
    pub(crate) fn declare_function(&mut self, f: inkwell::values::FunctionValue<'ctx>) {
        assert!(
            !self.functions_frozen,
            "ModuleCg::declare_function called after freeze_functions \
             (function table is write-once between pass 2 and pass 3)"
        );
        self.functions.push(f);
    }

    /// Lock the function table at the pass 2 / pass 3 boundary. Any
    /// subsequent [`Self::declare_function`] call panics — the audit
    /// invariant says body emission cannot register new functions.
    pub(crate) fn freeze_functions(&mut self) {
        self.functions_frozen = true;
    }
}

pub(crate) struct ProgramCodegen<'ctx, 'hir> {
    pub(crate) context: &'ctx Context,
    /// LLVM-resource bundle — see [`ModuleCg`].
    pub(crate) mcg: ModuleCg<'ctx>,
    /// The `HirProgram` currently being lowered. Borrowed from the
    /// caller so sub-emitters can query type / method / base-class
    /// relationships directly instead of maintaining redundant
    /// mirror maps.
    pub(crate) hir: &'hir HirProgram,
    /// Pre-computed indices over `hir` — ctor map, base-class
    /// chain, name ↔ TypeId reverse index, plus the full
    /// `TypeId → &HirTypeDef` map for O(1) method resolution.
    /// Populated in `compile`; immutable afterwards.
    pub(crate) indices: axle_hir::TypeIndices<'hir>,
    /// Stdlib metadata used by [`crate::abi_resolver::AbiResolver`] to
    /// resolve internal roles to LLVM symbol names.
    pub(crate) stdlib_meta: StdlibMetadata,
    /// Per-function ephemeral state. Reset by
    /// [`Self::reset_per_function_state`] at the start of every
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
            mcg: ModuleCg {
                module,
                builder,
                type_mapper,
                functions: Vec::new(),
                functions_frozen: false,
                string_globals: HashMap::new(),
                thunk_counter: 0,
                cstring_cache: HashMap::new(),
            },
            hir,
            indices: axle_hir::TypeIndices::default(),
            stdlib_meta,
            state: EmitState::default(),
        })
    }

    pub(crate) fn into_module(self) -> Module<'ctx> {
        self.mcg.module
    }

    /// Reset all per-function ("EmitState"-shape) fields to their
    /// fresh-function defaults.
    ///
    /// Pure reset, no asserts. Called by `EmitFnCtx::new` (after
    /// the asserts in `assert_per_function_state_clean` have
    /// already run) and by `EmitFnCtx::drop` (where panicking
    /// would abort during unwind). The leak detection lives in
    /// `assert_per_function_state_clean`; this routine just
    /// restores the default per-function shape.
    pub(crate) fn reset_per_function_state(&mut self) {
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
    /// Thin method wrapper over [`crate::hir_codegen::expr::lower`]
    /// so call sites read `cg.lower_expr(e)` instead of
    /// `expr::lower(cg, e)`.
    pub(crate) fn lower_expr(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        super::super::expr::lower(self, expr)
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
        let current = self.mcg.builder.get_insert_block();
        if self.state.load_cache_block != current {
            self.state.local_load_cache.clear();
            self.state.heap_ptr_cache.clear();
            self.state.gep_cache.clear();
            self.state.gep_value_cache.clear();
            self.state.arith_cache.clear();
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
    /// behind our back, so any cached buffer pointer is suspect —
    /// including the function-scoped cache, since the callee can
    /// observe whichever alias was passed to it.
    pub(crate) fn clear_local_load_cache(&mut self) {
        self.state.local_load_cache.clear();
        self.state.heap_ptr_cache.clear();
        self.state.heap_ptr_cache_fn.clear();
        self.state.gep_cache.clear();
        self.state.gep_value_cache.clear();
        self.state.arith_cache.clear();
    }

    /// Look up an integer-arith result previously emitted in the
    /// current basic block with the same `(op, lhs, rhs)` SSA
    /// operands. Returns `Some(V)` on hit, `None` after a block
    /// change or on first sight.
    pub(crate) fn cached_arith(
        &mut self,
        key: super::emit_state::ArithCacheKey,
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.arith_cache.get(&key).copied()
    }

    /// Record a freshly emitted integer-arith result so the next
    /// occurrence of the same `(op, lhs, rhs)` in the same block
    /// reuses it.
    pub(crate) fn record_arith(
        &mut self,
        key: super::emit_state::ArithCacheKey,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.arith_cache.insert(key, value);
    }

    /// Look up a previously-stored value at the same SSA GEP
    /// pointer for the current basic block. Returns `Some(V)` when
    /// the most recent store to `gep` carried `V` and no aliasing
    /// event has happened since (block change, call, store to a
    /// different SSA GEP). The returned value is the **storage-typed**
    /// payload — callers that work in HIR-typed values must run it
    /// through [`super::super::array_storage::narrow_to_hir`].
    pub(crate) fn cached_gep_value(
        &mut self,
        gep: inkwell::values::PointerValue<'ctx>,
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        use inkwell::values::AsValueRef;
        if self.rotate_caches_for_current_block() {
            return None;
        }
        let key = gep.as_value_ref() as usize;
        self.state.gep_value_cache.get(&key).copied()
    }

    /// Record the storage-typed value `value` as the most recent
    /// content of `gep` after a **store** in the current basic
    /// block, and conservatively invalidate every other GEP-value
    /// entry. Same-SSA-pointer reads after this call hit the cache;
    /// reads through any other SSA GEP must reload — they could
    /// numerically alias `gep` and pre-store stale values would now
    /// be wrong.
    pub(crate) fn record_gep_value(
        &mut self,
        gep: inkwell::values::PointerValue<'ctx>,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        use inkwell::values::AsValueRef;
        self.rotate_caches_for_current_block();
        let key = gep.as_value_ref() as usize;
        // Invalidate every entry that isn't `gep` — see the field's
        // doc on `gep_value_cache` for why a store to a different
        // SSA GEP must clear unrelated entries.
        self.state
            .gep_value_cache
            .retain(|&existing, _| existing == key);
        self.state.gep_value_cache.insert(key, value);
    }

    /// Seed the GEP store-forwarding cache from a freshly emitted
    /// **load**, without invalidating the entries for other SSA
    /// GEPs. Two reads of distinct SSA pointers don't conflict —
    /// the load doesn't change memory, so existing cached values
    /// for other GEPs remain valid.
    pub(crate) fn seed_gep_value_from_load(
        &mut self,
        gep: inkwell::values::PointerValue<'ctx>,
        value: inkwell::values::BasicValueEnum<'ctx>,
    ) {
        use inkwell::values::AsValueRef;
        self.rotate_caches_for_current_block();
        let key = gep.as_value_ref() as usize;
        self.state.gep_value_cache.insert(key, value);
    }

    /// Drop every entry in the GEP store-forwarding cache. Called
    /// after a write whose target's address could alias a previously
    /// cached `arr[i]` address — `Field` / `Deref` writes, where we
    /// don't have the alias analysis to prove disjointness. Other
    /// caches (local-load, heap-ptr, GEP CSE, arith) stay live —
    /// only memory contents may have changed, not the SSA value-
    /// identities those caches track.
    pub(crate) fn invalidate_all_gep_values(&mut self) {
        self.rotate_caches_for_current_block();
        self.state.gep_value_cache.clear();
    }

    /// Cache lookup for the heap-buffer pointer behind `slot`.
    ///
    /// First consults the function-scoped cache: entries there were
    /// established at entry-block defs and dominate every BB in the
    /// function, so they're valid regardless of the current block.
    /// Falls back to the per-block cache for non-entry defs.
    pub(crate) fn cached_heap_ptr(&mut self, slot: HeapPtrSlot) -> Option<PointerValue<'ctx>> {
        if let Some(p) = self.state.heap_ptr_cache_fn.get(&slot).copied() {
            return Some(p);
        }
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.heap_ptr_cache.get(&slot).copied()
    }

    /// Record a freshly-emitted heap-pointer load so the next index
    /// into the same `slot` reuses the SSA pointer instead of
    /// re-loading from the alloca.
    ///
    /// When the builder's current insertion block is the function's
    /// entry, the value is also promoted into the function-scoped
    /// cache: entry dominates every other BB so the SSA value is
    /// reusable everywhere downstream until the slot is written
    /// (`invalidate_heap_ptr`) or a non-pure call clears all caches
    /// (`clear_local_load_cache`). For non-entry defs the value
    /// stays in the per-block cache only.
    /// Per-block cache update only — used after a lazy
    /// `load ptr, ptr %slot` that picked up the heap pointer at an
    /// arbitrary access site. The def BB may be any control-flow
    /// branch (if.then, loop body, etc.) that does not dominate
    /// later uses, so the value is cached only for the current BB.
    pub(crate) fn record_heap_ptr(&mut self, slot: HeapPtrSlot, value: PointerValue<'ctx>) {
        self.rotate_caches_for_current_block();
        self.state.heap_ptr_cache.insert(slot, value);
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
    pub(crate) fn record_heap_ptr_dominator_stable(
        &mut self,
        slot: HeapPtrSlot,
        value: PointerValue<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.heap_ptr_cache.insert(slot, value);
        self.state.heap_ptr_cache_fn.insert(slot, value);
    }

    /// Drop the cached heap-buffer pointer for `slot` after a write
    /// through the same alloca. A `local = otherArr` style assignment
    /// invalidates any prior buffer pointer for that local; the next
    /// `arr[i]` access must reload to observe the new buffer.
    pub(crate) fn invalidate_heap_ptr(&mut self, slot: HeapPtrSlot) {
        self.state.heap_ptr_cache.remove(&slot);
        self.state.heap_ptr_cache_fn.remove(&slot);
    }

    /// Look up a previously-emitted GEP whose `(base, index,
    /// elem_ty, shape)` operands match. Returns the cached pointer
    /// when the cache is fresh for the current block; `None` after
    /// a block change.
    pub(crate) fn cached_gep(
        &mut self,
        key: super::emit_state::GepCacheKey,
    ) -> Option<PointerValue<'ctx>> {
        if self.rotate_caches_for_current_block() {
            return None;
        }
        self.state.gep_cache.get(&key).copied()
    }

    /// Record a freshly-emitted GEP so the next access with the
    /// same operands in the same block reuses the SSA pointer.
    pub(crate) fn record_gep(
        &mut self,
        key: super::emit_state::GepCacheKey,
        value: PointerValue<'ctx>,
    ) {
        self.rotate_caches_for_current_block();
        self.state.gep_cache.insert(key, value);
    }

    /// Emit every pending [`Cleanup`] before a function-exit
    /// terminator (`lower_return` / `throw_stmt`). Walks the stack
    /// top-to-bottom; frames stay in place so the owning
    /// `synchronized_stmt` can still pop on normal block exit (the
    /// `current_block_is_terminated` guard there avoids double-emission).
    pub(crate) fn emit_pending_cleanups(&mut self) -> Result<(), CodegenError> {
        self.emit_cleanups_above_depth(0)
    }

    /// Total number of [`Cleanup`] entries currently pending across
    /// every frame on `cleanup_stack`. Snapshot at try-scope push
    /// time so unwind paths can emit only the cleanups registered
    /// *inside* the try body (`emit_cleanups_above_depth`).
    pub(crate) fn current_cleanup_depth(&self) -> usize {
        self.state.cleanup_stack.iter().map(|f| f.len()).sum()
    }

    /// Emit pending cleanups whose stack position is **strictly
    /// above** `target_depth` — i.e. the ones registered after the
    /// matching scope was pushed. Used on unwind paths that route
    /// to a try-scope still englobed by an outer `synchronized`
    /// (etc.): the englobing scope's cleanup will fire on its own
    /// normal-fall-through or on a later, function-leaving unwind,
    /// so emitting it here would cause a double-unlock.
    pub(crate) fn emit_cleanups_above_depth(
        &mut self,
        target_depth: usize,
    ) -> Result<(), CodegenError> {
        let mut to_emit = self
            .current_cleanup_depth()
            .saturating_sub(target_depth);
        if to_emit == 0 {
            return Ok(());
        }
        let frames: Vec<Vec<Cleanup<'ctx>>> =
            self.state.cleanup_stack.iter().rev().cloned().collect();
        for frame in frames {
            for cleanup in frame.iter().rev() {
                if to_emit == 0 {
                    return Ok(());
                }
                synchronized::emit_cleanup(self, *cleanup)?;
                to_emit -= 1;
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
    /// bounds-checked `self.mcg.functions.get(id.0 as usize).copied()`
    /// pattern.
    pub(crate) fn resolve_function(
        &self,
        id: axle_hir::FunctionId,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.mcg
            .functions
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
    ///
    /// **Bypasses [`ModuleCg::declare_function`] by design** —
    /// runtime externs are addressed by symbol name (deduplicated
    /// via `module.get_function(symbol)`), never by `FunctionId.0`,
    /// so they don't go through and don't perturb the
    /// `mcg.functions` index protected by `functions_frozen`. See
    /// [`ModuleCg::functions`] for the freeze-scope contract.
    pub(crate) fn declare_runtime_fn(
        &mut self,
        symbol: &str,
        fn_ty: inkwell::types::FunctionType<'ctx>,
    ) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(f) = self.mcg.module.get_function(symbol) {
            return f;
        }
        let fn_val = self.mcg.module.add_function(symbol, fn_ty, None);
        apply_runtime_purity_attrs(self.context, symbol, fn_val);
        fn_val
    }

    /// Three-pass compilation:
    /// 1. declare user types.
    /// 2. declare every function signature.
    /// 3. emit bodies.
    ///
    /// **Error policy** — every pass accumulates. The previous
    /// implementation short-circuited on the first `decl_types`
    /// error, so a single bad type declaration hid every other
    /// type / function-signature error from the same compilation
    /// unit. Symmetric accumulation across all three passes lets
    /// the user see the full picture in one run (audit §4.3).
    ///
    /// On failure the partial LLVM module stays inside `self.mcg.module`
    /// — callers that observe `Err` should not feed `into_module()`
    /// downstream. A future PR (the full `ProgramCg`/`ModuleCg`
    /// split, audit §8.2 / §11.10) will make that contract type-
    /// system enforced.
    pub(crate) fn compile(&mut self, hir: &'hir HirProgram) -> Result<(), Vec<CodegenError>> {
        let mut errors = Vec::new();

        // Pass 1 — declare LLVM struct types for every user type.
        if let Err(e) = decl_types::declare_all(self, hir) {
            errors.push(e);
        }

        // Pass 2 — declare every function signature. Skip the type
        // pass's failures from blocking signature reporting: a bad
        // struct shape will surface its layout error here too, but
        // surfacing the rest of the function signatures is still
        // useful for the user.
        for f in &hir.functions {
            if let Err(e) = functions::declare(self, f) {
                errors.push(e);
            }
        }

        // Bail before body emission if either declaration pass
        // reported any error — emitting bodies against partial
        // declarations would only generate spurious follow-on
        // errors. Type indices are likewise computed only when
        // both declaration passes succeeded.
        if !errors.is_empty() {
            return Err(errors);
        }

        // Populate the derived TypeIndices in one shot. Only valid
        // once `decl_types` and `functions::declare` have succeeded.
        self.indices = axle_hir::TypeIndices::compute(hir);

        // Lock the LLVM function table — pass 3 must read indices
        // observed by callers, not push new ones. `declare_function`
        // panics on any subsequent push (audit DEEP §5.1 mirror).
        self.mcg.freeze_functions();

        // Pass 3 — emit bodies.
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

/// Apply LLVM function attributes to runtime externs whose
/// observable effects are narrower than "may read and write
/// arbitrary memory and unwind". Today this covers the
/// polling-model exception-state readers + a couple of helpers
/// that the codegen calls in the hot post-call path.
///
/// The attribute is attached at first declaration only;
/// `declare_runtime_fn` short-circuits on subsequent lookups and
/// returns the already-attributed function. Symbols not in the
/// purity set keep the LLVM default (pessimistic, conservative).
///
/// LLVM 18 dropped the legacy `readonly` function-attribute name
/// in favour of `memory(read)`, which inkwell 0.6 doesn't expose
/// via a typed builder. We therefore only apply `nounwind` here —
/// it lets LLVM fold the calls across throwing user-fn calls in
/// the same basic block and avoid emitting unwind-table entries
/// for them. CSE / LICM gains from `memory(read)` will land when
/// the bumped inkwell exposes the attribute (or via raw
/// `LLVMAddAttributeAtIndex` / `llvm-sys` if we go direct).
fn apply_runtime_purity_attrs<'ctx>(
    ctx: &'ctx Context,
    symbol: &str,
    fn_val: inkwell::values::FunctionValue<'ctx>,
) {
    use axle_common::abi::symbol as sym;
    // The polling readers + `axle_take_exception` are guaranteed
    // never to unwind. `axle_unhandled_exception` aborts the
    // process (`-> !`) — also nounwind in the LLVM sense (it
    // never returns AT ALL, which is a strict subset of "doesn't
    // unwind"; a future attempt could add `noreturn` too).
    // `nounwind`: function never unwinds. Polling primitives never
    // throw; libc allocators never throw either (they return null on
    // failure). Marking them lets LLVM elide unwind-table entries
    // and fold calls across throwing user-fn calls in the same BB.
    let is_nounwind = matches!(
        symbol,
        s if s == sym::HAS_EXCEPTION
            || s == sym::CURRENT_EXCEPTION
            || s == sym::CURRENT_EXCEPTION_CLASS_ID
            || s == sym::TAKE_EXCEPTION
            || s == sym::UNHANDLED_EXCEPTION
            || s == sym::MALLOC
            || s == sym::CALLOC
            || s == sym::FREE
    );
    if is_nounwind {
        let nounwind_kind = inkwell::attributes::Attribute::get_named_enum_kind_id("nounwind");
        if nounwind_kind != 0 {
            let attr = ctx.create_enum_attribute(nounwind_kind, 0);
            fn_val.add_attribute(inkwell::attributes::AttributeLoc::Function, attr);
        }
    }
    // `noalias` on the return value: each call returns a pointer
    // that is provably distinct from every other live pointer
    // (libc allocator semantics). Without this, LLVM's alias
    // analysis must assume two `calloc` results in the same
    // function may overlap, blocking vectorisation of
    // `arr_a[i] = arr_b[i] * arr_c[i]` style loops at -O2.
    //
    // libc declares `malloc` / `calloc` as `__attribute__((malloc))`
    // which implies returning a noalias pointer; LLVM's frontend
    // for C code translates that to `noalias` on the return. Our
    // codegen-emitted declarations don't go through clang, so we
    // re-attach the attribute manually here.
    let returns_noalias = matches!(symbol, s if s == sym::MALLOC || s == sym::CALLOC);
    if returns_noalias {
        let noalias_kind = inkwell::attributes::Attribute::get_named_enum_kind_id("noalias");
        if noalias_kind != 0 {
            let attr = ctx.create_enum_attribute(noalias_kind, 0);
            fn_val.add_attribute(inkwell::attributes::AttributeLoc::Return, attr);
        }
    }
}
