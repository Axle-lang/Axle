//! Facts stamped on a `HirParameter`, read by the parameter-attribute modules
//! over [`super::function::abi_params`]'s slice so a slot and its fact come from
//! the same answer.

use axle_hir_core::ids::ParamId;
use axle_hir_core::ty::{HirType, SlotWindow};
use axle_hir_core::verdict::{ParamAbiAttrs, ParamPassing, SlotClass};

use axle_hir::program::{HirFunction, HirParameter};

/// The ABI attributes sema stamped for this slot (`hir_analyses::param_abi_attrs`,
/// `param_ref_attrs`). Each is a proof about the pointer, so an over-stated flag
/// is a silent miscompile and the soundness lives wholly in the sema derivation.
pub(crate) fn abi_attrs(p: &HirParameter) -> ParamAbiAttrs {
    p.abi_attrs
}

/// The window every caller hands this integer parameter, when sema proved each
/// one was held to it (`hir_analyses::window_claims`). `None` states nothing.
pub(crate) fn entry_window(p: &HirParameter) -> Option<SlotWindow> {
    p.abi_attrs.window
}

/// The declared type of the parameter.
pub(crate) fn ty(p: &HirParameter) -> &HirType {
    &p.ty
}

/// The declared name, which names the slot in the IR.
pub(crate) fn name(p: &HirParameter) -> &str {
    &p.name
}

/// Whether the body keeps the parameter in memory (`hir_passes::slot_class`).
pub(crate) fn slot_class(p: &HirParameter) -> SlotClass {
    p.slot_class
}

/// How the argument crosses the call boundary, as sema stamped it
/// (`hir_passes::param_passing`): the signature and the body's slot both read it.
pub(crate) fn passing(p: &HirParameter) -> ParamPassing {
    p.passing
}

/// Whether `function` declares the parameter `id` and takes it behind a
/// read-only address: the storage a call may hand on without copying it.
pub(crate) fn is_read_only_address(function: &HirFunction, id: ParamId) -> bool {
    function
        .params
        .iter()
        .any(|p| p.id == id && p.passing == ParamPassing::ByReadOnlyAddress)
}
