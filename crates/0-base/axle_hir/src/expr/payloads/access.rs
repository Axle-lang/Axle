//! Place-access payloads: field, index and array-length reads.
//!
//! Each carries the access-width and bounds verdicts sema stamps.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::verdict::{
    AccessBytes, BoundsCheckPolicy, FieldReceiverStorage, FieldSlot, HirLenSource, IndexSignedness,
    LoadAbiAttrs,
};

use crate::expr::HirExpr;

/// Field access payload — `receiver.field` where `index` is the
/// position of the field within the type identified by `origin`.
///
/// `origin` is the class that placed the slot, not the one the receiver is typed
/// as: an inherited field has one `(origin, index)` in the whole program. The index
/// holds in every subclass, whose layout starts with its base's.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirFieldExpr {
    pub receiver: Box<HirExpr>,
    pub index: FieldIndex,
    pub origin: TypeId,
    /// LLVM-attribute summary codegen attaches to the load
    /// instruction that materialises the field's value. Stamped by
    /// sema's `hir_analyses::load_abi_attrs::run` so codegen reads
    /// `load_attrs.nonnull` / `load_attrs.dereferenceable` instead of
    /// consulting `HirType::is_nonnull_pointer` at emit time. The
    /// `noundef` slot is reserved for when the load site carries the
    /// witness that attribute needs.
    pub load_attrs: LoadAbiAttrs,
    /// What the load may claim about the bytes it reads — stamped by
    /// `axle_sema_passes::hir_analyses::access_bytes`.
    #[serde(default)]
    pub bytes: AccessBytes,
    /// Where the receiver's storage is, written through
    /// [`Self::set_receiver_storage`] by `axle_sema_passes::hir_analyses::field_receiver`.
    ///
    /// Not persisted: the default is the answer that loads the receiver whole,
    /// correct for every receiver, and every build re-stamps the bodies it emits.
    #[serde(skip)]
    pub receiver_storage: FieldReceiverStorage,
}

impl HirFieldExpr {
    /// A field access with real `(receiver, index, origin)` and `load_attrs`
    /// at its `Default` — the shape sema builds before
    /// `hir_analyses::load_abi_attrs::run` stamps the load attributes.
    pub fn new(receiver: Box<HirExpr>, index: FieldIndex, origin: TypeId) -> Self {
        Self {
            receiver,
            index,
            origin,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
            receiver_storage: FieldReceiverStorage::default(),
        }
    }

    /// The read of `slot` of the object `receiver` names.
    pub fn of_slot(slot: FieldSlot, receiver: HirExpr) -> Self {
        Self::new(Box::new(receiver), slot.index, slot.origin)
    }

    /// Stamp [`Self::bytes`]; `hir_analyses::layout::access_bytes` alone
    /// concludes it, from the addressing chain, and restates it on every run.
    pub fn set_bytes(&mut self, bytes: AccessBytes) {
        self.bytes = bytes;
    }

    /// Stamp [`Self::receiver_storage`].
    pub fn set_receiver_storage(&mut self, storage: FieldReceiverStorage) {
        self.receiver_storage = storage;
    }
}

/// Array / pointer index payload — `receiver[idx]`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirIndexExpr {
    pub receiver: Box<HirExpr>,
    pub idx: Box<HirExpr>,
    /// Sema-stamped signedness for the i32→i64 widening codegen
    /// emits before the GEP. Sema's
    /// `hir_analyses::index_signedness` propagates known-nonneg via
    /// the for-of induction set and IntLiteral ≥ 0 leaves.
    pub idx_signedness: IndexSignedness,
    /// Sema-stamped bounds-guard policy, and the system that concluded it.
    /// Default `Checked`; `Elided` by whichever elision system proves
    /// `0 ≤ idx < N` first, written through [`Self::set_check`] alone; the one
    /// elision put back is the lowering-time length proof whose loop end is
    /// bound once ([`Self::withdraw_symbolic_length_proof`]).
    pub check: Stamped<BoundsCheckPolicy>,
    /// Where this receiver's element count comes from — see
    /// [`HirLenSource`]. Stamped alongside `check`, from the same
    /// receiver match, because that is the last point the receiver's type still
    /// distinguishes a static array from a dynamic one.
    #[serde(default)]
    pub len_source: HirLenSource,
    /// What the load may claim about the bytes it reads — stamped by
    /// `axle_sema_passes::hir_analyses::access_bytes`.
    #[serde(default)]
    pub bytes: AccessBytes,
}

/// `receiver.length` payload — the element count of an array place.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArrayLen {
    pub receiver: Box<HirExpr>,
    /// Where the count is read from — see [`HirLenSource`]. Stamped
    /// at lowering from the receiver's type, for the same reason the sibling
    /// stamp on [`HirIndexExpr`] is: that is the last point the type still
    /// distinguishes a static array from a dynamic one, and codegen must not
    /// re-derive it (CONV-001).
    #[serde(default)]
    pub len_source: HirLenSource,
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::stamp::{PassId, Reason};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use super::*;
    use crate::expr::HirExprKind;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// A carried body keeps the system that proved each access, not only the
    /// policy: the provenance is part of the serialised stamp.
    #[test]
    fn test_index_check_provenance_survives_the_metadata_codec() {
        let verdict = Stamped::new(
            BoundsCheckPolicy::Elided,
            PassId::FaultLower,
            Reason::RelationalUpperAndLower,
        );
        let access = HirIndexExpr {
            receiver: Box::new(local(0)),
            idx: Box::new(local(1)),
            idx_signedness: IndexSignedness::default(),
            check: verdict,
            len_source: HirLenSource::Header,
            bytes: AccessBytes::default(),
        };
        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(&access, cfg).expect("encode");
        let (back, _): (HirIndexExpr, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        assert_eq!(back.check, verdict);
    }
}
