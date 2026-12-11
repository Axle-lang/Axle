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

use axle_codegen_llvm_kernel::ir::{Context, Value};
use axle_codegen_llvm_kernel::module::{GlobalScope, Module};
use axle_codegen_llvm_kernel::types::Types;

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

    /// The refcount discipline for a site with no HIR refcount node:
    /// [`read::memory::refcount_atomicity`].
    pub(in crate::hir_codegen) fn refcount_atomicity(
        &self,
        class_id: Option<TypeId>,
    ) -> RefcountAtomicity {
        read::memory::refcount_atomicity(self, class_id)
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
#[path = "program_codegen_tests.rs"]
mod tests;
