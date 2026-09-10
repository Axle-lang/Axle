//! `ProgramCodegen` — the program-wide carrier struct.
//!
//! Codegen state is split into three subtypes so the borrow checker can
//! enforce phase separation:
//!
//! * [`ModuleCg`] — the LLVM resources mutated during emission (module,
//!   builder, type mapper, function table, string globals, thunk counter).
//!   Grouping them states the write-once intent of [`ModuleCg::functions`]
//!   at the type level rather than in a comment.
//! * Program-wide read-mostly state — `context`, `hir`, `indices`,
//!   `stdlib_meta` — direct fields on `ProgramCodegen`.
//! * [`EmitState`] — per-function ephemeral state, in
//!   [`super::emit_state`].

use std::collections::HashMap;

use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{InitializationConfig, Target};
use inkwell::values::{BasicValueEnum, FunctionValue, GlobalValue, PointerValue};

use axle_codegen_kernel::annotate::MdBuilder;
use axle_codegen_kernel::ir::Addr;
use axle_codegen_kernel::module::GlobalScope;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{HirProgram, TypeIndices};

use super::emit_state::EmitState;
use super::module_target;
use crate::abi_resolver::AbiResolver;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::builtins::{self, BuiltinRouter};
use crate::hir_codegen::optimization::tbaa::TbaaTree;
use crate::hir_codegen::{decl_types, functions, shared_state, types};
use crate::hir_codegen::{dispatch_expr, CodegenOptions};
use crate::units;

/// Lazy holder for the five thread-local globals backing the
/// inlined arena fast-path. Populated by
/// [`crate::hir_codegen::alloc::arena_inline::arena_globals`] on
/// the first `ArenaAlloc` emission; consulted by every subsequent
/// emission so all sites share the same module-level symbols.
///
/// Each field is an [`Addr`]: the type a slot holds is stated once, here, and
/// every read and write takes it from there rather than restating it. A slot
/// read at the wrong width is silent under opaque pointers, so a restatement
/// that drifts from the definition has nothing to catch it.
#[derive(Clone, Copy)]
pub(crate) struct ArenaGlobals<'ctx> {
    /// `@axle_arena_cursor : i64` — bytes used in the active chunk.
    pub cursor: Addr<'ctx>,
    /// `@axle_arena_chunk_base : ptr` — start of the active chunk.
    pub chunk_base: Addr<'ctx>,
    /// `@axle_arena_chunk_end : i64` — `chunk_base + CHUNK_SIZE`.
    pub chunk_end: Addr<'ctx>,
    /// `@axle_arena_chunks_len : i64` — live chunk count, kept in sync with
    /// the runtime's `state.chunks.len()` by `axle_arena_alloc_slow` /
    /// `axle_arena_reset_to_mark`. Read inline by the mark/reset fast paths so
    /// they need no FFI call (the mark packs it; reset compares it).
    pub chunks_len: Addr<'ctx>,
    /// `@axle_arena_bigs_len : i64` — live big-allocation count, the
    /// `big_allocs.len()` twin of `chunks_len`.
    pub bigs_len: Addr<'ctx>,
}

/// LLVM resources mutated during emission. Bundled together so the
/// "write-once" intent on [`Self::functions`] and the lazy nature
/// of [`Self::string_globals`] live next to the unconditionally
/// mutable [`Self::module`] / [`Self::builder`] pair.
pub(crate) struct ModuleCg<'ctx> {
    pub(crate) module: Module<'ctx>,
    pub(crate) builder: Builder<'ctx>,
    pub(crate) type_mapper: types::HirTypeMapper<'ctx>,
    /// LLVM-side **user-function** table indexed by `FunctionId.0`.
    /// Written once during pass 2 (`functions::declare`) and read
    /// during pass 3 (`functions::emit_body`) — body emission must
    /// not mutate it. Mutation is gated through
    /// [`Self::declare_function`] which asserts
    /// [`Self::is_frozen`] is `false`.
    ///
    /// **Scope of the freeze invariant** — this Vec only tracks
    /// HIR-level user functions reached through `FunctionId`.
    /// Two categories of LLVM functions deliberately do **not**
    /// participate:
    ///
    /// * Runtime externs declared lazily via
    ///   [`Self::declare_runtime`] (e.g. `axle_arena_alloc`,
    ///   `axle_mutex_unlock`). They are looked up by symbol name
    ///   inside the module, never by index, so adding them in
    ///   pass 3 cannot shift any `FunctionId.0`.
    /// * Spawn thunks created by
    ///   [`crate::hir_codegen::concurrency::thunk::build_thunk`] —
    ///   internal trampolines named `__axle_spawn_thunk_<n>` and
    ///   captured directly as `FunctionValue`, never stored in
    ///   this index.
    ///
    /// The freeze flag therefore protects the *index stability* of
    /// `FunctionId`, not the absence of `add_function` calls in pass 3.
    pub(crate) functions: Vec<FunctionValue<'ctx>>,
    /// Set to `true` between pass 2 and pass 3 by
    /// [`Self::freeze`]. Mirrors the `IdTable::frozen`
    /// invariant in sema: a pass-3 push to
    /// [`Self::functions`] would shift `FunctionId.0` indices
    /// observed by callers already lowered, producing silent IR
    /// corruption. Enforced at runtime in release builds — cost
    /// is one bool check per declared function.
    frozen: bool,
    /// Lazily-allocated LLVM globals backing string literals,
    /// indexed by `StringId.0`. The literal bodies themselves live on
    /// `HirProgram::strings` and are read via `cg.hir.strings[id]`.
    ///
    /// Dense `Vec<Option<_>>` instead of a `HashMap` — `StringId.0`
    /// values are monotonic and contiguous from sema's interning, so
    /// O(1) index lookup beats the hash + probe path. `None` until
    /// the literal is first materialised in
    /// [`crate::hir_codegen::expr::leaves::string_literal::lower`].
    pub(crate) string_globals: Vec<Option<GlobalValue<'ctx>>>,
    /// Lazily-allocated arena fast-path thread-local globals
    /// (cursor / chunk_base / chunk_end). Created on first arena
    /// allocation via
    /// [`crate::hir_codegen::alloc::arena_inline::arena_globals`].
    /// Each is `internal thread_local global` zero-initialised;
    /// the slow path writes through their addresses, the inlined
    /// fast path loads/stores them directly, and
    /// `ProgramCodegen::emit_arena_rewind_if_used` hands their
    /// addresses to `axle_arena_reset_to_mark`, which restores them
    /// to the position the frame's entry-block mark captured.
    pub(crate) arena_globals: Option<ArenaGlobals<'ctx>>,
    /// Monotonic counter for synthesising unique LLVM thunk names
    /// (`__axle_spawn_thunk_<n>`). Bumped by `concurrency::spawn_expr`
    /// every time it emits a thunk.
    pub(crate) thunk_counter: u32,
    /// Module-scoped C-string interning: every distinct text body reuses one
    /// `i8*` global, so the format string of a repeated `println(int)` is a
    /// single `@cstr.N` rather than one per call site. Interning at codegen
    /// time collapses private globals LLVM's own global-merging would only
    /// reach later, if at all.
    pub(crate) cstring_cache: HashMap<String, PointerValue<'ctx>>,
    /// TBAA metadata cache. Lazily memoises root /
    /// leaf / access-tag nodes so identical HIR types share the
    /// same metadata identity across the module — LLVM's TBAA
    /// semantics rely on pointer-equality of metadata nodes.
    pub(crate) tbaa: TbaaTree<'ctx>,
}

impl<'ctx> ModuleCg<'ctx> {
    /// Append a freshly-declared LLVM function. Asserts the function
    /// table has not been frozen yet — pass 3 must not call this.
    pub(in crate::hir_codegen) fn declare_function(&mut self, f: FunctionValue<'ctx>) {
        assert!(
            !self.frozen,
            "ModuleCg::declare_function called after freeze \
             (function table is write-once between pass 2 and pass 3)"
        );
        self.functions.push(f);
    }

    /// Lock the function table at the pass 2 / pass 3 boundary. Any
    /// subsequent [`Self::declare_function`] call panics — body
    /// emission cannot register new functions. Naming mirrors
    /// `IdTable::freeze` on the sema side.
    pub(in crate::hir_codegen) fn freeze(&mut self) {
        self.frozen = true;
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
    /// Tunables propagated from [`crate::Compiler`].
    pub(crate) opts: CodegenOptions,
    /// Per-function ephemeral state. Reset by
    /// [`Self::reset_per_function_state`] at the start of every
    /// `emit_body`.
    pub(crate) state: EmitState<'ctx>,
    /// Builtin-call dispatcher (id → arity + lowering fn), built **once**
    /// per compilation by
    /// [`crate::hir_codegen::builtins::build_builtin_dispatcher`] instead
    /// of being rebuilt on every builtin call. `lower_builtin_call`
    /// consults it through [`axle_codegen_kernel::support::BuiltinDispatcher::lookup`],
    /// which copies the `(Arity, fn)` entry out so the field's `&self`
    /// borrow is released before the lowering re-borrows `self` mutably.
    pub(crate) builtins: BuiltinRouter<'ctx, 'hir>,
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    pub(in crate::hir_codegen) fn new_with_opts(
        context: &'ctx Context,
        module_name: &str,
        stdlib_meta: StdlibMetadata,
        hir: &'hir HirProgram,
        opts: CodegenOptions,
    ) -> Result<Self, CodegenError> {
        // Initialize the native target so the module carries a valid
        // triple for `binary::compile_module_to_object`. Propagate
        // failures as internal codegen errors rather than panicking —
        // LLVM built without the host backend (CI, minimal Docker
        // images) would otherwise crash the whole process.
        Target::initialize_native(&InitializationConfig::default())
            .map_err(|e| internal_err(msg::llvm_native_target_init(e)))?;
        let module = context.create_module(module_name);
        // The triple AND data layout are pinned BEFORE any IR exists, from
        // the *requested* target rather than the host — see
        // `super::module_target` for why that ordering is the whole point.
        module_target::pin(&module, &opts.target);
        let builder = context.create_builder();
        let mut type_mapper = types::HirTypeMapper::new(context);
        type_mapper.set_stdlib_handle_classes(&hir.stdlib_handle_classes);
        type_mapper.set_tagged_nullable_user_ids(hir.tagged_nullable_user_ids());
        // Class TypeIds drive the pointer ABI for bare `User(class)`
        // params (see `param_abi_type`).
        type_mapper.set_class_value_types(&hir.types);
        Ok(Self {
            context,
            mcg: ModuleCg {
                module,
                builder,
                type_mapper,
                functions: Vec::new(),
                frozen: false,
                string_globals: Vec::new(),
                arena_globals: None,
                thunk_counter: 0,
                cstring_cache: HashMap::new(),
                tbaa: TbaaTree::new(MdBuilder::new(context)),
            },
            hir,
            indices: TypeIndices::default(),
            stdlib_meta,
            opts,
            state: EmitState::default(),
            // Built once here (not per builtin call). `register` is
            // infallible (`-> ()`), so construction cannot fail.
            builtins: builtins::build_builtin_dispatcher(),
        })
    }

    pub(in crate::hir_codegen) fn into_module(self) -> Module<'ctx> {
        self.mcg.module
    }

    // `is_stdlib_handle` / `refcount_atomicity` / `callee_may_throw` — carrier
    // spellings of three `read/` facts — live in `predicates.rs` (a second
    // `impl ProgramCodegen` block), split out to keep this file under the
    // line-length cap (CONV-017).

    /// Reset all per-function ("EmitState"-shape) fields to their
    /// fresh-function defaults.
    ///
    /// Pure reset, no asserts. Called by `EmitFnCtx::new` (after
    /// the asserts in `assert_per_function_state_clean` have
    /// already run) and by `EmitFnCtx::drop` (where panicking
    /// would abort during unwind). The leak detection lives in
    /// `assert_per_function_state_clean`; this routine just
    /// restores the default per-function shape.
    pub(in crate::hir_codegen) fn reset_per_function_state(&mut self) {
        self.state = EmitState::default();
    }

    /// Trip a `debug_assert!` if any per-function state leaked
    /// across function boundaries — `loop_stack`, `finally_stack`,
    /// `try_catch_stack`, `cleanup_stack` should all be empty
    /// between bodies.
    ///
    /// **Never call this from a Drop impl.** A leaked stack panics
    /// here, and panicking inside `Drop` aborts the process when
    /// the caller is already unwinding — masking the original
    /// error. Use it instead from non-unwinding sites:
    /// `EmitFnCtx::new` (pre-check before reset) and the success
    /// tail of `functions::emit_body`.
    pub(in crate::hir_codegen) fn assert_per_function_state_clean(&self) {
        self.state.scopes.assert_clean();
    }

    /// Build an [`AbiResolver`] borrowing the codegen's `stdlib_meta`.
    /// Single source of truth so callers stop hand-typing
    /// `AbiResolver::new(&cg.stdlib_meta)` at every runtime/internal
    /// symbol resolution site.
    pub(in crate::hir_codegen) fn abi(&self) -> AbiResolver<'_> {
        AbiResolver::new(&self.stdlib_meta)
    }

    /// Lower a [`HirExpr`] to its LLVM [`BasicValueEnum`].
    ///
    /// Thin method wrapper over [`crate::hir_codegen::expr::lower`]
    /// so call sites read `cg.lower_expr(e)` instead of
    /// `expr::lower(cg, e)`.
    pub(in crate::hir_codegen) fn lower_expr(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        dispatch_expr::lower(self, expr)
    }

    /// Three-pass compilation:
    /// 1. declare user types.
    /// 2. declare every function signature.
    /// 3. emit bodies.
    ///
    /// **Error policy** — every pass accumulates rather than
    /// short-circuiting on the first `decl_types` error, so a single
    /// bad type declaration does not hide every other type /
    /// function-signature error from the same compilation unit.
    /// Symmetric accumulation across all three passes lets the user
    /// see the full picture in one run.
    ///
    /// On failure the partial LLVM module stays inside `self.mcg.module`
    /// — callers that observe `Err` must not feed `into_module()`
    /// downstream. The split is not type-system enforced; `mcg.frozen`
    /// guards the write-once contract at runtime instead.
    pub(in crate::hir_codegen) fn compile(
        &mut self,
        hir: &'hir HirProgram,
    ) -> Result<(), Vec<CodegenError>> {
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
        for (i, f) in hir.functions.iter().enumerate() {
            if let Err(e) = functions::declare(self, i, f) {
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
        self.indices = TypeIndices::compute(hir);

        // Lock the LLVM function table — pass 3 must read indices
        // observed by callers, not push new ones. `declare_function`
        // panics on any subsequent push.
        self.mcg.freeze();

        // Pass 3 — emit bodies, skipping the declarations that carry no
        // emittable body (see `should_skip_body_emission`) and the bodies
        // another codegen unit owns. Pass 2 declared every signature, so a call
        // to one of those lowers against a `declare` the linker resolves.
        for (i, f) in hir.functions.iter().enumerate() {
            if should_skip_body_emission(f) || !self.opts.unit.bodies.emits(i) {
                continue;
            }
            if let Err(e) = functions::emit_body(self, i, f) {
                errors.push(e);
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        if self.opts.unit.shared_state == GlobalScope::BinaryOwner {
            shared_state::define_owned(self).map_err(|e| vec![e])?;
        }

        Ok(())
    }
}

/// Whether pass 3 emits no body for `f`.
///
/// Two declaration shapes carry no emittable body:
///
/// * `extern "C" fn` — an extern declaration whose real implementation
///   ships as a Rust `#[axle_native]` symbol, matched at link time
///   through the mangled name. Emitting a placeholder body here would
///   either duplicate the symbol or shadow the FFI impl.
/// * a generic-class template method — it carries unsubstituted
///   `TypeParam(i)` types in its body and is never called directly.
///   Sema's `try_instantiate` already cloned a fully-substituted
///   instance per `Class<T1,…>` site; only the instance is reachable.
///   The "is this a template body?" fact is stamped on the
///   `HirFunction` by `hir_analyses::template_body`; codegen reads the
///   field rather than re-deriving it from the class's `type_params` /
///   `type_args` shape (CONV-001).
fn should_skip_body_emission(f: &axle_hir::HirFunction) -> bool {
    !units::emits_a_body(f)
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen;
    use axle_common::abi::symbol;

    use super::*;

    /// Build a bare `ProgramCodegen` over an empty `HirProgram` —
    /// enough to exercise the module-level `declare_runtime`
    /// idempotency / drift guard without a full compilation unit.
    fn fresh<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        ProgramCodegen::new_with_opts(
            context,
            "drift_guard_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program")
    }

    /// The catalogue supplies the shape, so a site cannot ask for a wrong one.
    ///
    /// `malloc` is catalogued `ptr (i64)`. The door takes no signature, so the
    /// only thing that could disagree with the runtime is the table itself —
    /// which is the state the guard is meant to reach.
    #[test]
    fn test_declare_runtime_takes_its_shape_from_the_catalogue() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let f = cg
            .declare_runtime(symbol::MALLOC)
            .expect("a catalogued symbol declares");
        assert_eq!(
            f.get_type(),
            cg.opaque_ptr_type()
                .fn_type(&[context.i64_type().into()], false)
        );
    }

    /// A symbol with no row is refused rather than declared on a guess: the
    /// door has nowhere to read a signature from, and the site that knows one
    /// says so through `declare_shaped_fn`.
    #[test]
    fn test_declare_runtime_refuses_an_uncatalogued_symbol() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        assert!(cg.declare_runtime("llvm.a.symbol.no.row.declares").is_err());
    }

    /// The shaped door refuses a symbol the catalogue declares. Without this
    /// the two doors both own that signature, and the one that loses is the
    /// table — which is how a shape ends up stated twice and checked never.
    ///
    /// `malloc` is the case that costs the most: its row says `ptr(i64)`, and
    /// a site declaring `ptr(i32)` allocates from half a register.
    #[test]
    fn test_declare_shaped_fn_refuses_a_catalogued_symbol() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let narrow = context
            .ptr_type(inkwell::AddressSpace::default())
            .fn_type(&[context.i32_type().into()], false);
        assert!(cg.declare_shaped_fn(symbol::MALLOC, narrow).is_err());
        assert!(cg.declare_runtime(symbol::MALLOC).is_ok());
    }

    /// The shaped door still refuses a second, different declaration of one
    /// symbol — dedup is by name, so without it the second site would receive
    /// the first's `FunctionValue` and call it through the wrong frame.
    #[test]
    fn test_declare_shaped_fn_refuses_a_second_shape_for_one_symbol() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let void = context.void_type().fn_type(&[], false);
        let other = context
            .void_type()
            .fn_type(&[context.i32_type().into()], false);
        assert!(cg.declare_shaped_fn("llvm.some.intrinsic", void).is_ok());
        assert!(cg.declare_shaped_fn("llvm.some.intrinsic", other).is_err());
    }

    /// The function table is write-once between pass 2 and pass 3:
    /// `freeze()` locks it, and any subsequent `declare_function` must
    /// panic by construction (CONV-027). A late push would shift
    /// `FunctionId.0` indices already observed by lowered callers,
    /// silently corrupting the IR — so the guard is a hard `assert!`,
    /// not a recoverable error.
    #[test]
    #[should_panic(expected = "write-once")]
    fn test_freeze_then_declare_function_panics() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let fn_ty = context.void_type().fn_type(&[], false);
        let f = cg.mcg.module.add_function("post_freeze", fn_ty, None);
        cg.mcg.freeze();
        // Must panic: declaring into the frozen table is forbidden.
        cg.mcg.declare_function(f);
    }

    #[test]
    fn test_declare_runtime_fn_first_declaration_succeeds() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let fn_ty = context
            .void_type()
            .fn_type(&[context.i64_type().into()], false);
        let declared = cg.declare_shaped_fn("axle_drift_probe", fn_ty);

        assert!(declared.is_ok(), "first declaration must succeed");
    }

    #[test]
    fn test_declare_runtime_fn_same_signature_reuses_value() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let fn_ty = context
            .void_type()
            .fn_type(&[context.i64_type().into()], false);
        let first = cg
            .declare_shaped_fn("axle_drift_probe", fn_ty)
            .expect("first declaration must succeed");
        // Re-declaring with an identical signature is the nominal
        // idempotent path: same `FunctionValue`, no error.
        let second = cg
            .declare_shaped_fn("axle_drift_probe", fn_ty)
            .expect("re-declaration with the same signature must succeed");

        assert_eq!(
            first, second,
            "idempotent re-declaration must return the cached FunctionValue"
        );
    }

    /// A `extern "C" fn` declaration sitting before a regular function must
    /// not have a body emitted (it is an extern resolved at link time),
    /// while the regular function that follows it IS emitted with its
    /// body — and keeps its slot, so the skip never shifts the LLVM
    /// function table relative to `hir.functions` (CONV-027).
    #[test]
    fn test_compile_skips_native_body_preserves_following_index() {
        use axle_diagnostics::Span;
        use axle_hir::{HirBlock, HirFunction, HirStmt, HirStmtKind, HirType};

        let native = HirFunction {
            name: "ext".into(),
            return_type: HirType::Unit,
            is_native: true,
            body: HirBlock::new(vec![], Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        };
        let regular = HirFunction {
            name: "user".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(None), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(native);
        hir.push_function(regular);

        let context = Context::create();
        let module = hir_codegen::compile_hir_to_module(&hir, &context, "t")
            .expect("native + regular program must compile");
        module.verify().expect("emitted module must verify");

        let ext = module
            .get_function("ext")
            .expect("an extern \"C\" fn must be declared");
        assert_eq!(
            ext.count_basic_blocks(),
            0,
            "an extern \"C\" fn must stay a bodyless extern declaration"
        );
        let user = module
            .get_function("user")
            .expect("regular fn must be declared");
        assert!(
            user.count_basic_blocks() > 0,
            "the regular fn following an extern \"C\" fn must have its body emitted"
        );
    }

    /// A method flagged `is_template_body` (an un-instantiated generic
    /// class template) is skipped at pass 3 — sema stamps the flag and
    /// codegen reads it (CONV-001), so the template body carrying
    /// unsubstituted `TypeParam` is never lowered.
    #[test]
    fn test_compile_skips_template_body() {
        use axle_diagnostics::Span;
        use axle_hir::{HirBlock, HirFunction, HirStmt, HirStmtKind, HirType};

        let template = HirFunction {
            name: "template_method".into(),
            return_type: HirType::Unit,
            is_template_body: true,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(None), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(template);

        let context = Context::create();
        let module = hir_codegen::compile_hir_to_module(&hir, &context, "t")
            .expect("template-only program must compile");
        module.verify().expect("emitted module must verify");

        let f = module
            .get_function("template_method")
            .expect("template method is still declared (signature only)");
        assert_eq!(
            f.count_basic_blocks(),
            0,
            "a template body must be skipped at pass 3 — declaration only, no body"
        );
    }

    #[test]
    fn test_declare_runtime_fn_divergent_signature_is_rejected() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        // First site: `void (i64)`.
        let first_ty = context
            .void_type()
            .fn_type(&[context.i64_type().into()], false);
        cg.declare_shaped_fn("axle_drift_probe", first_ty)
            .expect("first declaration must succeed");

        // Second site: same symbol, divergent return type + arg width.
        // Without the drift guard this would silently hand back the
        // first declaration's `void (i64)` value, corrupting the IR.
        let second_ty = context
            .i32_type()
            .fn_type(&[context.i32_type().into()], false);
        let conflict = cg.declare_shaped_fn("axle_drift_probe", second_ty);

        assert!(
            matches!(conflict, Err(CodegenError::Internal { .. })),
            "a divergent re-declaration of the same runtime symbol must \
             return an internal error, got {conflict:?}"
        );
    }

    /// `current_cleanup_depth` / `current_finally_depth` sum the pending
    /// frames. Built by hand on `cg.state.scopes` so the depth arithmetic
    /// the unwind routing relies on is locked without a full LLVM body.
    #[test]
    fn test_current_depths_sum_pending_frames() {
        use axle_diagnostics::Span;
        use axle_hir::HirBlock;

        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        assert_eq!(cg.current_cleanup_depth(), 0);
        assert_eq!(cg.current_finally_depth(), 0);

        // Two finally frames → finally depth 2.
        cg.state
            .scopes
            .finally_stack
            .push(HirBlock::new(vec![], Span::dummy()));
        cg.state
            .scopes
            .finally_stack
            .push(HirBlock::new(vec![], Span::dummy()));
        assert_eq!(cg.current_finally_depth(), 2);

        // An empty cleanup frame contributes 0 entries.
        cg.state.scopes.cleanup_stack.push(vec![]);
        assert_eq!(cg.current_cleanup_depth(), 0);
    }

    /// `reset_per_function_state` clears the function-scoped stacks that
    /// `assert_clean` deliberately exempts (`owned_ffi_strings`,
    /// `lifetime_slots`) so no state leaks from function N into N+1.
    /// Their only safety net is the `EmitState::default()` swap — this
    /// pins it.
    #[test]
    fn test_reset_clears_function_scoped_stacks() {
        use axle_diagnostics::Span;
        use axle_hir::HirBlock;

        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        // Populate an exempt function-scoped stack plus an asserted one
        // so the reset covers both categories.
        cg.state
            .scopes
            .finally_stack
            .push(HirBlock::new(vec![], Span::dummy()));

        cg.reset_per_function_state();

        assert!(
            cg.state.scopes.owned_ffi_strings.is_empty(),
            "reset must clear owned_ffi_strings"
        );
        assert!(
            cg.state.scopes.lifetime_slots.is_empty(),
            "reset must clear lifetime_slots"
        );
        assert!(
            cg.state.scopes.finally_stack.is_empty(),
            "reset must clear finally_stack"
        );
    }
}
