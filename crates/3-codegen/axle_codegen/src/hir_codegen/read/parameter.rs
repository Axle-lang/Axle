//! Facts stamped on a `HirParameter` — the LLVM attribute set the slot carries
//! and the type it lowers from.
//!
//! Read by the parameter-attribute modules, which project one stamped boolean
//! onto one LLVM attribute apiece. The slice those modules walk is
//! [`super::function::abi_params`]'s, so the slot a fact belongs to and the
//! fact itself come from the same answer.

use axle_hir::{HirParameter, HirType, ParamAbiAttrs};

/// The ABI attribute set sema's `hir_analyses::param_abi_attrs` /
/// `param_ref_attrs` stamped for this slot.
///
/// One field per LLVM attribute; each is a *proof* about the pointer (never
/// written through, never captured, always live for `size_of` bytes), so an
/// over-stated flag is a silent miscompile and the soundness lives wholly in
/// the sema derivation this reads.
pub(in crate::hir_codegen) fn abi_attrs(p: &HirParameter) -> ParamAbiAttrs {
    p.abi_attrs
}

/// The type the slot lowers from.
pub(in crate::hir_codegen) fn ty(p: &HirParameter) -> &HirType {
    &p.ty
}
