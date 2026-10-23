//! Facts stamped on a `HirParameter`, read by the parameter-attribute modules
//! over [`super::function::abi_params`]'s slice so a slot and its fact come from
//! the same answer.

use axle_hir::{HirParameter, HirType, ParamAbiAttrs};

/// The ABI attributes sema stamped for this slot (`hir_analyses::param_abi_attrs`,
/// `param_ref_attrs`). Each is a proof about the pointer, so an over-stated flag
/// is a silent miscompile and the soundness lives wholly in the sema derivation.
pub(in crate::hir_codegen) fn abi_attrs(p: &HirParameter) -> ParamAbiAttrs {
    p.abi_attrs
}

/// The declared type of the parameter.
pub(in crate::hir_codegen) fn ty(p: &HirParameter) -> &HirType {
    &p.ty
}
