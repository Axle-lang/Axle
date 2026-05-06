//! Function / method resolution helpers on `ProgramCodegen`.
//!
//! Centralises the `mcg.functions[id.0 as usize]` lookup so call
//! sites stop duplicating the bounds-checked pattern. Method
//! resolution chains through the same path so the `may_throw` skip
//! optimisation works uniformly on both `HirCallTarget::Function`
//! and `HirCallTarget::Method` (B-CG-04).

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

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
}
