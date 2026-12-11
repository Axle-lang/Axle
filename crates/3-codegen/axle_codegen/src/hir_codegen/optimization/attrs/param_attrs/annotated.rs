//! `noalias` parameter attribute — pure projection of the sema-stamped
//! `HirParameter.abi_attrs.noalias`.
//!
//! The boolean is decided once in sema
//! (`axle_sema_passes::hir_analyses::param_abi_attrs`): it OR-es the explicit
//! source `@noalias` annotation with the structural "lone `own<T>`
//! pointer parameter" rule. Codegen does not re-derive it — it reads
//! the field and answers LLVM `noalias` for every pointer-shaped slot
//! that carries it, the same `restrict`-style invariant LLVM's
//! vectoriser uses to emit SIMD loops instead of the scalar safe path.
//!
//! Nothing is answered for a parameter that does not lower to a pointer:
//! `noalias` is meaningful only on a pointer-shaped LLVM slot, and an
//! `i32` slot carrying the flag has nothing to bear it.

use axle_hir::HirParameter;

use axle_codegen_llvm_kernel::annotate::AttrKind;

use super::SlotShape;
use crate::hir_codegen::read;

/// `noalias` when sema stamped it and the slot is a pointer — the only
/// shape LLVM accepts it on.
pub(in crate::hir_codegen) fn attrs(p: &HirParameter, shape: SlotShape) -> Vec<AttrKind> {
    if read::parameter::abi_attrs(p).noalias && shape == SlotShape::Pointer {
        vec![AttrKind::Noalias]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::ParamAbiAttrs;

    use super::*;

    fn param(noalias: bool) -> HirParameter {
        HirParameter {
            abi_attrs: ParamAbiAttrs {
                noalias,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// `noalias` needs both the stamp and a pointer slot — LLVM rejects it
    /// on a scalar, so a stamped integer parameter must answer nothing.
    #[test]
    fn test_attrs_needs_both_the_stamp_and_a_pointer_slot() {
        assert_eq!(
            attrs(&param(true), SlotShape::Pointer),
            vec![AttrKind::Noalias]
        );
        assert_eq!(attrs(&param(true), SlotShape::Other), vec![]);
        assert_eq!(attrs(&param(false), SlotShape::Pointer), vec![]);
    }
}
