//! Place-access payloads: field, index and array-length reads.
//!
//! Each carries the access-width and bounds verdicts sema stamps.

use crate::expr::{AccessBytes, HirExpr, HirLenSource};
use crate::ids::TypeId;
use crate::stamp::Stamped;
use crate::verdict::{BoundsCheckPolicy, IndexSignedness};

/// Field access payload — `receiver.field` where `index` is the
/// position of the field within the type identified by `origin`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirFieldExpr {
    pub receiver: Box<HirExpr>,
    pub index: u32,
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
    pub fn new(receiver: Box<HirExpr>, index: u32, origin: TypeId) -> Self {
        Self {
            receiver,
            index,
            origin,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
            receiver_storage: FieldReceiverStorage::default(),
        }
    }

    /// Stamp [`Self::receiver_storage`].
    pub fn set_receiver_storage(&mut self, storage: FieldReceiverStorage) {
        self.receiver_storage = storage;
    }
}

/// How a field read reaches its receiver's storage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FieldReceiverStorage {
    /// The receiver is lowered as a value, and spilled when it is an
    /// aggregate. Always correct; the only answer for a class receiver, whose
    /// value is the pointer the field is addressed through.
    #[default]
    Value,
    /// The receiver is a struct stored inline in an array element — `arr[i]`,
    /// or a struct field chain rooted at one. The field is addressed in the
    /// array's own storage rather than through a copy of the whole element.
    InlineArrayElement,
}

/// LLVM attribute summary for a memory load that materialises a
/// pointer-typed value. The fields mirror the LLVM `!nonnull` and
/// `!dereferenceable` load metadata.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoadAbiAttrs {
    /// The loaded pointer is statically non-null (`HeapOwned` /
    /// `HeapShared` / `HeapWeak` / `Borrow` / `ArenaRef`, never
    /// `Nullable<T>`). Codegen stamps `!nonnull` when set.
    pub nonnull: bool,
    /// When `Some(class)`, the loaded pointer addresses a live,
    /// statically-sized user class — an `own` / `shared` / `borrow` /
    /// `arenaref` field (never `weak`, whose payload may be freed).
    /// Codegen projects the class's `abi_size` off its own layout
    /// oracle and stamps `!dereferenceable(N)`; the *size* stays in
    /// codegen (the authoritative `TargetData`), so sema and codegen
    /// cannot drift on an over-stated `N` (an over-stated N would be a
    /// UB speculative read). `#[serde(default)]` keeps pre-field
    /// `stdlib_meta.bin` blobs loadable.
    #[serde(default)]
    pub dereferenceable: Option<TypeId>,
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

    use super::*;
    use crate::expr::{HirExprKind, HirLenSource};
    use crate::verdict::IndexSignedness;
    use crate::{BoundsCheckPolicy, HirNodeId, HirType, LocalId, PassId, Reason};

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
