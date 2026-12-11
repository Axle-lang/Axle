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

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::RefcountAtomicity;

use axle_hir::program::HirProgram;
use axle_hir::query::indices::TypeIndices;
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::ir::{Context, Value};
use axle_codegen_llvm_kernel::module::Module;
use axle_codegen_llvm_kernel::types::Types;

use super::emit_state::EmitState;
use super::module_cg::ModuleCg;
use super::module_target;
use crate::builtins::{self, BuiltinRouter};
use crate::error::CodegenError;
use crate::{dispatch_expr, read, types, CodegenOptions};

pub(crate) struct ProgramCodegen<'ctx, 'hir> {
    pub(crate) context: &'ctx Context,
    /// The LLVM-resource bundle.
    pub(crate) mcg: ModuleCg<'ctx>,
    /// The `HirProgram` being lowered, borrowed so sub-emitters query type,
    /// method and base-class relationships directly rather than through mirror
    /// maps. Narrowed to the crate, the whole reading surface; the lint
    /// `hir-read-outside-reading-surface` refines that by sub-tree, which a
    /// visibility cannot express.
    pub(crate) hir: &'hir HirProgram,
    /// Indices over `hir` (ctor map, base-class chain, name ↔ `TypeId`, the
    /// `TypeId → &HirTypeDef` map), populated in `compile` and immutable after.
    pub(crate) indices: axle_hir::query::indices::TypeIndices<'hir>,
    /// Read by [`crate::abi_resolver::AbiResolver`] to resolve internal roles to
    /// symbol names.
    pub(crate) stdlib_meta: StdlibMetadata,
    /// Tunables propagated from the driver's `Compiler`.
    pub(crate) opts: CodegenOptions,
    /// Per-function state, reset by [`Self::reset_per_function_state`].
    pub(crate) state: EmitState<'ctx>,
    /// Builtin dispatcher (id → arity + lowering fn), built once per
    /// compilation by [`crate::builtins::build_builtin_dispatcher`].
    /// `lookup` copies the entry out, releasing the `&self` borrow before the
    /// lowering re-borrows `self` mutably.
    pub(crate) builtins: BuiltinRouter<'ctx, 'hir>,
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    pub(crate) fn new_with_opts(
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

    pub(crate) fn into_module(self) -> Module<'ctx> {
        self.mcg.module
    }

    /// Whether `class_id` names a stdlib handle class — see
    /// [`read::class::is_stdlib_handle`].
    pub(crate) fn is_stdlib_handle(&self, class_id: TypeId) -> bool {
        read::class::is_stdlib_handle(self, class_id)
    }

    /// The refcount discipline for a site with no HIR refcount node:
    /// [`read::memory::refcount_atomicity`].
    pub(crate) fn refcount_atomicity(&self, class_id: Option<TypeId>) -> RefcountAtomicity {
        read::memory::refcount_atomicity(self, class_id)
    }

    /// Whether a call to `fid` must be followed by the exception poll — see
    /// [`read::function::may_throw`].
    pub(crate) fn callee_may_throw(&self, fid: FunctionId) -> bool {
        read::function::may_throw(self, fid)
    }

    /// Give the next body a fresh [`EmitState`].
    ///
    /// Asserts nothing, so `EmitFnCtx::drop` can call it while unwinding; the
    /// leak check is `assert_per_function_state_clean`, which `EmitFnCtx::new`
    /// runs first.
    pub(crate) fn reset_per_function_state(&mut self) {
        self.state = EmitState::default();
    }

    /// Assert that no scope stack holds a frame between function bodies. Live
    /// in release: a leaked frame is the next body routing a `break` or an
    /// unwind against a block of the previous function.
    ///
    /// Never call this from a `Drop` impl: it panics, which aborts the process
    /// when the caller is already unwinding and masks the original error. Its
    /// sites are `EmitFnCtx::new` and the success tail of `functions::emit_body`.
    pub(crate) fn assert_per_function_state_clean(&self) {
        self.state.scopes.assert_clean();
    }

    /// The LLVM type family of the context this program is emitted into.
    ///
    /// The door for a site with no builder in reach — a signature being
    /// declared, a layout being measured — so it names a width the same way a
    /// lowerer does and the two cannot answer differently.
    pub(crate) fn types(&self) -> Types<'ctx> {
        self.context.types()
    }

    /// Lower a [`HirExpr`] to its LLVM [`Value`].
    ///
    /// Thin method wrapper over [`crate::expr::lower`]
    /// so call sites read `cg.lower_expr(e)` instead of
    /// `expr::dispatcher::lower(cg, e)`.
    pub(crate) fn lower_expr(
        &mut self,
        expr: &axle_hir::expr::HirExpr,
    ) -> Result<Value<'ctx>, CodegenError> {
        dispatch_expr::lower(self, expr)
    }
}

#[cfg(test)]
#[path = "program_codegen_tests.rs"]
mod tests;
