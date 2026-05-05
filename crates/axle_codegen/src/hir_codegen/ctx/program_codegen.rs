//! `ProgramCodegen` — the program-wide carrier struct.
//!
//! Codegen state is split into three subtypes so the borrow checker
//! can enforce phase separation:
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

use super::super::{decl_types, functions, types};
use super::emit_state::EmitState;
use super::runtime_attrs::apply_runtime_purity_attrs;
use crate::error::{internal_err, msg, CodegenError};
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{InitializationConfig, Target, TargetMachine};
use inkwell::values::GlobalValue;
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
    /// invariant in sema: a pass-3 push to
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
    /// constant [4 x i8] c"%d\0A\00"` global — many identical
    /// `@cstr.N` symbols. The dedup runs at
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
    /// subsequent [`Self::declare_function`] call panics — body
    /// emission cannot register new functions.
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
        super::super::dispatch_expr::lower(self, expr)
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
        self.resolve_method_with_id(class, method).map(|(v, _)| v)
    }

    /// Same as [`resolve_method`] but also surfaces the underlying
    /// `FunctionId`. Lets call-site lowering pass it to
    /// `lower_llvm_call` so the `may_throw` skip-check optimisation
    /// works on method dispatch (B-CG-04 from the 2026-05-04 audit).
    pub(crate) fn resolve_method_with_id(
        &self,
        class: axle_hir::TypeId,
        method: axle_hir::MethodId,
    ) -> Result<(inkwell::values::FunctionValue<'ctx>, axle_hir::FunctionId), CodegenError> {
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
        let fn_val = self.resolve_function(fn_id)?;
        Ok((fn_val, fn_id))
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
    /// the user see the full picture in one run.
    ///
    /// On failure the partial LLVM module stays inside `self.mcg.module`
    /// — callers that observe `Err` should not feed `into_module()`
    /// downstream. A future PR (the full `ProgramCg`/`ModuleCg`
    /// split) will make that contract type-system enforced.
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
        // panics on any subsequent push.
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
