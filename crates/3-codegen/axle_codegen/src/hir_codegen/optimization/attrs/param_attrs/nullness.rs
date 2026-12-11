//! `nonnull` + `noundef` parameter attributes — lowering only.
//!
//! The classification rule lives in sema
//! (`axle_sema_passes::hir_analyses::param_abi_attrs`) and is
//! stamped onto each [`HirParameter::abi_attrs`] before codegen
//! runs. This file reads the stamp and answers the matching LLVM
//! attributes; it does NOT inspect `HirType` itself — keeping the
//! decision in sema means the classification is testable without
//! standing up an LLVM context, and answering with data rather than
//! attaching keeps this half testable the same way.
//!
//! The companion `dereferenceable(N)` attribute — which needs the
//! pointee's `size_of`, so it also reads the class layout — lives in
//! the sibling [`super::dereferenceable`] module.
//!
//! ## `noundef` invariant
//!
//! `noundef` is applied to *every* parameter slot the stamp marks,
//! across all types. That is sound only because every Axle parameter
//! is fully initialised by the caller at the call site — Axle exposes
//! no `mem::uninitialized`, no by-value `union`, and no read of a
//! not-yet-written field passed by value. A `noundef` parameter that
//! received `undef` / `poison` would be UB, so the day a feature can
//! pass a partially-initialised value, the sema stamp
//! (`param_abi_attrs::derive`) must stop setting `noundef` for it —
//! this emission site trusts that decision and does not re-check it.

use axle_hir::HirParameter;

use axle_codegen_llvm_kernel::annotate::AttrKind;

use super::SlotShape;
use crate::hir_codegen::read;

/// The nullness attributes one parameter earns, read off sema's stamp.
pub(in crate::hir_codegen) fn attrs(p: &HirParameter, shape: SlotShape) -> Vec<AttrKind> {
    let mut out = Vec::new();
    // `nonnull` describes a pointer; `noundef` describes any value, so it is
    // the one of the two that a non-pointer slot still earns.
    let attrs = read::parameter::abi_attrs(p);
    if attrs.nonnull && shape == SlotShape::Pointer {
        out.push(AttrKind::Nonnull);
    }
    if attrs.noundef {
        out.push(AttrKind::Noundef);
    }
    out
}

#[cfg(test)]
mod tests {
    use axle_hir::ParamAbiAttrs;

    use super::*;

    fn param(nonnull: bool, noundef: bool) -> HirParameter {
        HirParameter {
            abi_attrs: ParamAbiAttrs {
                nonnull,
                noundef,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// The whole table in one assertion: `nonnull` is pointer-only, while
    /// `noundef` is valid on any scalar and survives a non-pointer slot.
    #[test]
    fn test_attrs_gates_nonnull_on_the_slot_shape_and_noundef_on_neither() {
        use AttrKind::{Nonnull, Noundef};

        for (stamps, shape, expected) in [
            ((true, true), SlotShape::Pointer, vec![Nonnull, Noundef]),
            ((true, true), SlotShape::Other, vec![Noundef]),
            ((true, false), SlotShape::Other, vec![]),
            ((false, false), SlotShape::Pointer, vec![]),
        ] {
            let (nonnull, noundef) = stamps;
            assert_eq!(
                attrs(&param(nonnull, noundef), shape),
                expected,
                "nonnull={nonnull} noundef={noundef} on {shape:?}"
            );
        }
    }
}
