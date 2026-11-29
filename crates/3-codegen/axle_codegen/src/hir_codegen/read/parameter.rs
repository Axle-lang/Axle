//! Facts stamped on a `HirParameter`, read by the parameter-attribute modules
//! over [`super::function::abi_params`]'s slice so a slot and its fact come from
//! the same answer.

use axle_hir::{HirParameter, HirType, ParamAbiAttrs, ParamPassing, SlotWindow};

/// The ABI attributes sema stamped for this slot (`hir_analyses::param_abi_attrs`,
/// `param_ref_attrs`). Each is a proof about the pointer, so an over-stated flag
/// is a silent miscompile and the soundness lives wholly in the sema derivation.
pub(in crate::hir_codegen) fn abi_attrs(p: &HirParameter) -> ParamAbiAttrs {
    p.abi_attrs
}

/// The window every caller hands this integer parameter, when sema proved each
/// one was held to it (`hir_analyses::window_claims`). `None` states nothing.
pub(in crate::hir_codegen) fn entry_window(p: &HirParameter) -> Option<SlotWindow> {
    p.abi_attrs.window
}

/// The declared type of the parameter.
pub(in crate::hir_codegen) fn ty(p: &HirParameter) -> &HirType {
    &p.ty
}

/// How the argument crosses the call boundary, as sema stamped it
/// (`hir_passes::param_passing`): the signature and the body's slot both read it.
pub(in crate::hir_codegen) fn passing(p: &HirParameter) -> ParamPassing {
    p.passing
}
