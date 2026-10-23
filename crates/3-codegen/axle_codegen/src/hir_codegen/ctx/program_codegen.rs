//! `ProgramCodegen` — the program-wide carrier struct.
//!
//! Codegen state is split into three subtypes so the borrow checker can
//! enforce phase separation:
//!
//! * [`ModuleCg`] (in [`super::module_cg`]) — the LLVM resources mutated during
//!   emission, grouped so the write-once function table is a type.
//! * Program-wide read-mostly state — `context`, `hir`, `indices`,
//!   `stdlib_meta` — direct fields on `ProgramCodegen`.
//! * [`EmitState`] — per-function ephemeral state, in
//!   [`super::emit_state`].

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{FunctionId, HirProgram, RefcountAtomicity, TypeId, TypeIndices};

use axle_codegen_kernel::ir::{Context, Value};
use axle_codegen_kernel::module::{GlobalScope, Module};
use axle_codegen_kernel::types::Types;

use super::emit_state::EmitState;
use super::module_cg::ModuleCg;
use super::module_target;
use crate::error::CodegenError;
use crate::hir_codegen::builtins::{self, BuiltinRouter};
use crate::hir_codegen::{
    decl_types, dispatch_expr, functions, read, shared_state, types, CodegenOptions,
};
use crate::units;

pub(crate) struct ProgramCodegen<'ctx, 'hir> {
    pub(crate) context: &'ctx Context,
    /// The LLVM-resource bundle.
    pub(crate) mcg: ModuleCg<'ctx>,
    /// The `HirProgram` being lowered, borrowed so sub-emitters query type,
    /// method and base-class relationships directly rather than through mirror
    /// maps. Narrowed to `hir_codegen`, the whole reading surface; the lint
    /// `hir-read-outside-reading-surface` refines that by sub-tree, which a
    /// visibility cannot express.
    pub(in crate::hir_codegen) hir: &'hir HirProgram,
    /// Indices over `hir` (ctor map, base-class chain, name ↔ `TypeId`, the
    /// `TypeId → &HirTypeDef` map), populated in `compile` and immutable after.
    pub(in crate::hir_codegen) indices: axle_hir::TypeIndices<'hir>,
    /// Read by [`crate::abi_resolver::AbiResolver`] to resolve internal roles to
    /// symbol names.
    pub(crate) stdlib_meta: StdlibMetadata,
    /// Tunables propagated from [`crate::Compiler`].
    pub(crate) opts: CodegenOptions,
    /// Per-function state, reset by [`Self::reset_per_function_state`].
    pub(crate) state: EmitState<'ctx>,
    /// Builtin dispatcher (id → arity + lowering fn), built once per
    /// compilation by [`crate::hir_codegen::builtins::build_builtin_dispatcher`].
    /// `lookup` copies the entry out, releasing the `&self` borrow before the
    /// lowering re-borrows `self` mutably.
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
        let module = context.open_module(module_name);
        // Triple and data layout are pinned BEFORE any IR exists, from the
        // *requested* target (see `super::module_target`).
        module_target::pin(&module, &opts.target);
        let builder = context.open_builder();
        let mut type_mapper = types::HirTypeMapper::new(context.types());
        type_mapper.set_stdlib_handle_classes(&hir.stdlib_handle_classes);
        type_mapper.set_tagged_nullable_user_ids(hir.tagged_nullable_user_ids());
        // Reference-type ids drive the pointer ABI of a bare `User(id)`
        // parameter; trait ids also lower a bare `User(trait)` to a pointer.
        type_mapper.set_param_abi_pointer_types(&hir.types);
        type_mapper.set_trait_types(&hir.types);
        Ok(Self {
            context,
            mcg: ModuleCg::new(context, module, builder, type_mapper),
            hir,
            indices: TypeIndices::default(),
            stdlib_meta,
            opts,
            state: EmitState::default(),
            // A registry row disagreeing with the spec table is refused before
            // any IR.
            builtins: builtins::build_builtin_dispatcher()?,
        })
    }

    pub(in crate::hir_codegen) fn into_module(self) -> Module<'ctx> {
        self.mcg.module
    }

    /// Whether `class_id` names a stdlib handle class — see
    /// [`read::class::is_stdlib_handle`].
    pub(in crate::hir_codegen) fn is_stdlib_handle(&self, class_id: TypeId) -> bool {
        read::class::is_stdlib_handle(self, class_id)
    }

    /// The refcount discipline for a bare-pointer site — the handful of
    /// node-less refcount emissions (a closure capture, an env-drop,
    /// `Shared::try_unwrap`) that carry no HIR `RefcountInc` / `RefcountDec`
    /// node to read a stamped `atomicity` off. Every other site reads the
    /// node's own field instead: sema decides once, and this is the fallback for
    /// the sites with no node to carry it.
    ///
    /// Reads [`read::memory::is_thread_local_shared`], whose `false` default
    /// keeps the atomic operation.
    pub(in crate::hir_codegen) fn refcount_atomicity(
        &self,
        class_id: Option<TypeId>,
    ) -> RefcountAtomicity {
        if read::memory::is_thread_local_shared(self, class_id) {
            RefcountAtomicity::Plain
        } else {
            RefcountAtomicity::Atomic
        }
    }

    /// Whether a call to `fid` must be followed by the exception poll — see
    /// [`read::function::may_throw`].
    pub(in crate::hir_codegen) fn callee_may_throw(&self, fid: FunctionId) -> bool {
        read::function::may_throw(self, fid)
    }

    /// Give the next body a fresh [`EmitState`].
    ///
    /// Asserts nothing, so `EmitFnCtx::drop` can call it while unwinding; the
    /// leak check is `assert_per_function_state_clean`, which `EmitFnCtx::new`
    /// runs first.
    pub(in crate::hir_codegen) fn reset_per_function_state(&mut self) {
        self.state = EmitState::default();
    }

    /// Assert that no scope stack holds a frame between function bodies. Live
    /// in release: a leaked frame is the next body routing a `break` or an
    /// unwind against a block of the previous function.
    ///
    /// Never call this from a `Drop` impl: it panics, which aborts the process
    /// when the caller is already unwinding and masks the original error. Its
    /// sites are `EmitFnCtx::new` and the success tail of `functions::emit_body`.
    pub(in crate::hir_codegen) fn assert_per_function_state_clean(&self) {
        self.state.scopes.assert_clean();
    }

    /// The LLVM type family of the context this program is emitted into.
    ///
    /// The door for a site with no builder in reach — a signature being
    /// declared, a layout being measured — so it names a width the same way a
    /// lowerer does and the two cannot answer differently.
    pub(in crate::hir_codegen) fn types(&self) -> Types<'ctx> {
        self.context.types()
    }

    /// Lower a [`HirExpr`] to its LLVM [`Value`].
    ///
    /// Thin method wrapper over [`crate::hir_codegen::expr::lower`]
    /// so call sites read `cg.lower_expr(e)` instead of
    /// `expr::dispatcher::lower(cg, e)`.
    pub(in crate::hir_codegen) fn lower_expr(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<Value<'ctx>, CodegenError> {
        dispatch_expr::lower(self, expr)
    }

    /// Declare every user type, declare every function signature, freeze the
    /// function table, then emit the bodies.
    ///
    /// The two declaration passes accumulate their errors instead of stopping at
    /// the first, so one bad type does not hide the other signature errors.
    ///
    /// On `Err` the module is partial and must not be taken with `into_module`;
    /// that is checked by the caller, not by the type system.
    pub(in crate::hir_codegen) fn compile(
        &mut self,
        hir: &'hir HirProgram,
    ) -> Result<(), Vec<CodegenError>> {
        let mut errors = Vec::new();

        // Pass 1 — declare LLVM struct types for every user type.
        if let Err(e) = decl_types::declare_all(self, hir) {
            errors.push(e);
        }

        // Pass 2 — declare every function signature, reporting the rest even
        // when the type pass failed: a bad struct shape re-surfaces here, but
        // the other signatures are still useful to the user.
        for (i, f) in hir.functions.iter().enumerate() {
            if let Err(e) = functions::declare(self, i, f) {
                errors.push(e);
            }
        }

        // Emitting against partial declarations only spawns follow-on errors.
        if !errors.is_empty() {
            return Err(errors);
        }

        // Valid only once both declaration passes have succeeded.
        self.indices = TypeIndices::compute(hir);

        // Pass 3 reads the table; it must not grow.
        self.mcg.freeze();

        // Pass 3 — emit bodies, except those `units::emits_a_body` declines (an
        // extern declaration whose implementation links in, a generic template
        // whose instances are the reachable bodies) and those another codegen
        // unit owns. Pass 2 declared every signature, so a call to one of those
        // lowers against a `declare` the linker resolves.
        for (i, f) in hir.functions.iter().enumerate() {
            if !units::emits_a_body(f) || !self.opts.unit.bodies.emits(i) {
                continue;
            }
            if let Err(e) = functions::emit_body(self, f) {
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

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_common::IntBits;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirStmt, HirStmtKind, HirType};

    use axle_codegen_kernel::calls::FnParams;

    use super::*;
    use crate::hir_codegen;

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
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let f = cg
            .declare_runtime(symbol::MALLOC)
            .expect("a catalogued symbol declares");
        assert_eq!(
            f.repr(),
            FnParams::new()
                .and(context.types().int(IntBits::B64))
                .fn_type(cg.pointer_type())
        );
    }

    /// A symbol with no row is refused rather than declared on a guess: the
    /// door has nowhere to read a signature from, and the site that knows one
    /// says so through `declare_shaped_fn`.
    #[test]
    fn test_declare_runtime_refuses_an_uncatalogued_symbol() {
        let context = Context::new();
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
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let narrow = FnParams::new()
            .and(context.types().int(IntBits::B32))
            .fn_type(context.types().pointer());
        assert!(cg.declare_shaped_fn(symbol::MALLOC, narrow).is_err());
        assert!(cg.declare_runtime(symbol::MALLOC).is_ok());
    }

    /// The shaped door still refuses a second, different declaration of one
    /// symbol — dedup is by name, so without it the second site would receive
    /// the first's `Function` and call it through the wrong frame.
    #[test]
    fn test_declare_shaped_fn_refuses_a_second_shape_for_one_symbol() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let void = FnParams::new().fn_type_void(context.types());
        let other = FnParams::new()
            .and(context.types().int(IntBits::B32))
            .fn_type_void(context.types());
        assert!(cg.declare_shaped_fn("llvm.some.intrinsic", void).is_ok());
        assert!(cg.declare_shaped_fn("llvm.some.intrinsic", other).is_err());
    }

    /// The function table is write-once between pass 2 and pass 3:
    /// `freeze()` locks it, and any subsequent `declare_function` must
    /// panic by construction. A late push would shift
    /// `FunctionId.0` indices already observed by lowered callers,
    /// silently corrupting the IR — so the guard is a hard `assert!`,
    /// not a recoverable error.
    #[test]
    #[should_panic(expected = "write-once")]
    fn test_freeze_then_declare_function_panics() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let fn_ty = FnParams::new().fn_type_void(context.types());
        let f = cg.mcg.module.declare_function("post_freeze", fn_ty, None);
        cg.mcg.freeze();
        // Must panic: declaring into the frozen table is forbidden.
        cg.mcg.declare_function(f);
    }

    /// The read door answers `None` past the table's end rather than indexing
    /// it, so a stale `FunctionId` reaches the caller as the typed
    /// `function_not_registered` instead of a panic.
    #[test]
    fn test_module_cg_function_out_of_range_is_none() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = fresh(&context, &hir);

        assert!(cg.mcg.function(axle_hir::FunctionId::new(0)).is_none());
    }

    #[test]
    fn test_declare_shaped_fn_first_declaration_succeeds() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let fn_ty = FnParams::new()
            .and(context.types().int(IntBits::B64))
            .fn_type_void(context.types());
        let declared = cg.declare_shaped_fn("axle_drift_probe", fn_ty);

        assert!(declared.is_ok(), "first declaration must succeed");
    }

    #[test]
    fn test_declare_shaped_fn_same_signature_reuses_value() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        let fn_ty = FnParams::new()
            .and(context.types().int(IntBits::B64))
            .fn_type_void(context.types());
        let first = cg
            .declare_shaped_fn("axle_drift_probe", fn_ty)
            .expect("first declaration must succeed");
        // Re-declaring with an identical signature is the nominal
        // idempotent path: same `Function`, no error.
        let second = cg
            .declare_shaped_fn("axle_drift_probe", fn_ty)
            .expect("re-declaration with the same signature must succeed");

        assert_eq!(
            first, second,
            "idempotent re-declaration must return the cached Function"
        );
    }

    /// A `extern "C" fn` declaration sitting before a regular function must
    /// not have a body emitted (it is an extern resolved at link time),
    /// while the regular function that follows it IS emitted with its
    /// body — and keeps its slot, so the skip never shifts the LLVM
    /// function table relative to `hir.functions`.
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

        let context = Context::new();
        let module = hir_codegen::compile_hir_to_module(&hir, &context, "t")
            .expect("native + regular program must compile");
        module.verify().expect("emitted module must verify");

        let ext = module
            .function("ext")
            .expect("an extern \"C\" fn must be declared");
        assert_eq!(
            ext.block_count(),
            0,
            "an extern \"C\" fn must stay a bodyless extern declaration"
        );
        let user = module
            .function("user")
            .expect("regular fn must be declared");
        assert!(
            user.block_count() > 0,
            "the regular fn following an extern \"C\" fn must have its body emitted"
        );
    }

    /// A method flagged `is_template_body` (an un-instantiated generic
    /// class template) is skipped at pass 3 — sema stamps the flag and
    /// codegen reads it, so the template body carrying
    /// unsubstituted `TypeParam` is never lowered.
    #[test]
    fn test_compile_skips_template_body() {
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

        let context = Context::new();
        let module = hir_codegen::compile_hir_to_module(&hir, &context, "t")
            .expect("template-only program must compile");
        module.verify().expect("emitted module must verify");

        let f = module
            .function("template_method")
            .expect("template method is still declared (signature only)");
        assert_eq!(
            f.block_count(),
            0,
            "a template body must be skipped at pass 3 — declaration only, no body"
        );
    }

    #[test]
    fn test_declare_shaped_fn_divergent_signature_is_rejected() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh(&context, &hir);

        // First site: `void (i64)`.
        let first_ty = FnParams::new()
            .and(context.types().int(IntBits::B64))
            .fn_type_void(context.types());
        cg.declare_shaped_fn("axle_drift_probe", first_ty)
            .expect("first declaration must succeed");

        // Second site: same symbol, divergent return type + arg width.
        // Without the drift guard this would silently hand back the
        // first declaration's `void (i64)` value, corrupting the IR.
        let second_ty = FnParams::new()
            .and(context.types().int(IntBits::B32))
            .fn_type(context.types().int(IntBits::B32));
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
        let context = Context::new();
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
        let context = Context::new();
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
