//! Function / method resolution helpers on `ProgramCodegen`.
//!
//! Centralises the `mcg.functions[id.0 as usize]` lookup so call
//! sites stop duplicating the bounds-checked pattern. Method
//! resolution chains through the same path so the `may_throw` skip
//! optimisation works uniformly on both `HirCallTarget::Function`
//! and `HirCallTarget::Method`.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::slot::{LocalSlot, ParamSlot};
use axle_hir::{LocalId, ParamId};

/// Contextual-hint strings for [`ProgramCodegen::resolve_local`] /
/// [`ProgramCodegen::resolve_param`]. These flow into
/// `msg::local_not_bound(ctx, …)` / `msg::param_not_bound(ctx, …)` so
/// a sema bug that ships an unbound id still points at the offending
/// lowering pass. Centralised here so every spelling is enforced in
/// one place — adding a new caller picks an existing constant or
/// declares a new one beside its peers.
pub(crate) mod ctx_hint {
    pub const ADDR_OF: &str = "addr_of";
    pub const LVALUE: &str = "lvalue";
    pub const THIS: &str = "this";
    pub const INDEX_RECEIVER: &str = "index receiver";
    pub const LOAD: &str = "load";
    pub const SUPER_CALL_SELF: &str = "super_call_self";
    pub const SREM_ABS_ASSIGN: &str = "srem-abs assign";
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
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

    /// Same as [`Self::resolve_method`] but also surfaces the
    /// underlying `FunctionId`. Lets call-site lowering pass it to
    /// `lower_llvm_call` so the `may_throw` skip-check optimisation
    /// works on method dispatch.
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

    /// Look up a local binding's [`LocalSlot`] by [`LocalId`].
    ///
    /// Single source of truth for the `cg.state.locals.get(&id)
    /// .ok_or_else(...)` pattern that previously lived inline at every
    /// reader site (`expr::leaves::locals`, `assignment::lvalue`,
    /// `mem::index`, `aggregates::this_expr`, `loops::range`,
    /// `match_expr`, …). The `ctx` argument is the contextual hint
    /// previously hard-coded at each call site (`"load"`,
    /// `"lvalue"`, `"index receiver"`, …) — it surfaces in the
    /// internal-error message so a sema bug that ships an unbound
    /// `LocalId` still points at the offending lowering pass.
    pub(crate) fn resolve_local(
        &self,
        id: LocalId,
        ctx: &str,
    ) -> Result<LocalSlot<'ctx>, CodegenError> {
        self.state
            .locals
            .get(&id.0)
            .copied()
            .ok_or_else(|| internal_err(msg::local_not_bound(ctx, id.0)))
    }

    /// Look up a param binding's [`ParamSlot`] by [`ParamId`].
    /// See [`Self::resolve_local`] for the rationale.
    pub(crate) fn resolve_param(
        &self,
        id: ParamId,
        ctx: &str,
    ) -> Result<ParamSlot<'ctx>, CodegenError> {
        self.state
            .params
            .get(&id.0)
            .copied()
            .ok_or_else(|| internal_err(msg::param_not_bound(ctx, id.0)))
    }
}
