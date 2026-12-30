//! Shape definitions for the on-disk stdlib metadata blob.
//!
//! Pure data — no logic. Every type round-trips through bincode via the derived
//! serde impls; methods on [`StdlibMetadata`] live in [`super`]. Split by
//! subject: `container` (the blob, prelude, roles), `exports` (modules and
//! types), `class_export` (classes and traits), `function_export` (functions
//! and their carried-body name table), `type_ref` (the shallow type language).
//!
//! Two properties hold of every type below, so neither is restated per item:
//!
//! - **A variant's position is its wire tag.** Bincode writes each enum's
//!   discriminant, so appending or reordering a variant is a breaking schema
//!   change and requires bumping [`CURRENT_SCHEMA_VERSION`] — `decode_checked`
//!   reads the blob back positionally, so an older one would bind the wrong
//!   variant with no error.
//! - **A map carrying `serialize_with = "serialize_map_sorted"` is written
//!   key-sorted**, which is what makes the blob bytes a function of the
//!   container's *contents* rather than of a `HashMap`'s draw from
//!   `RandomState`. `container::serialize_map_sorted` carries the roundtrip-stability
//!   invariant that rests on it.

mod class_export;
mod container;
mod exports;
mod function_export;
mod type_ref;

pub use class_export::{
    AbstractInstanceExport, HirClassExport, HirFieldExport, HirTraitExport, HirTraitMethodExport,
};
pub use container::{InternalRole, PreludeSpec, QualifiedName, StdlibMetadata, StdlibModule};
pub use exports::{
    ConstDefault, HirConstExport, HirModuleExport, HirStructFieldExport, HirTypeExport,
    HirTypeExportKind,
};
pub use function_export::{GenericBodyRefs, HirFunctionExport};
pub use type_ref::HirTypeRef;

/// Current on-disk schema version. Increment on any breaking
/// change to the shapes below — including a layout change of any
/// serialized HIR payload (e.g. the loop payloads carrying their
/// optimisation fields grouped in `HirLoopMeta`).
///
/// The per-version log — what changed, why the bytes move, and what the
/// mis-decode would have cost — lives beside this file in
/// `METADATA_VERSIONS.md`. **Read it before bumping, and add an entry when you
/// do**: the number alone says a blob is stale, not which shape moved under it.
pub const CURRENT_SCHEMA_VERSION: u32 = 107;

#[cfg(test)]
mod tests {
    use axle_hir_core::positions::TypeParamIndex;

    use super::*;

    fn roundtrip(t: &HirTypeRef) -> HirTypeRef {
        let bytes = bincode::serde::encode_to_vec(t, bincode::config::standard())
            .expect("HirTypeRef encodes");
        let (back, _) = bincode::serde::decode_from_slice(&bytes, bincode::config::standard())
            .expect("HirTypeRef decodes");
        back
    }

    #[test]
    fn test_type_ref_function_round_trips_through_bincode() {
        // A comparator param type `(T, T) => i32` — the inner `TypeParam`
        // must survive so a generic method taking it substitutes per
        // instantiation.
        let cmp = HirTypeRef::Function {
            params: vec![
                HirTypeRef::TypeParam(TypeParamIndex::new(0)),
                HirTypeRef::TypeParam(TypeParamIndex::new(0)),
            ],
            return_type: Box::new(HirTypeRef::I32),
            is_variadic: false,
        };
        let HirTypeRef::Function {
            params,
            return_type,
            is_variadic,
        } = roundtrip(&cmp)
        else {
            panic!("expected a Function type ref after the round-trip");
        };
        assert_eq!(params.len(), 2);
        assert!(matches!(params[0], HirTypeRef::TypeParam(at) if at.index() == 0));
        assert!(matches!(params[1], HirTypeRef::TypeParam(at) if at.index() == 0));
        assert!(matches!(*return_type, HirTypeRef::I32));
        assert!(!is_variadic);
    }

    #[test]
    fn test_type_ref_nested_function_in_array_round_trips() {
        // A nested function type (`((T) => i32)[]`) keeps its shape and its
        // inner type-param through the boundary.
        let nested = HirTypeRef::Array {
            elem: Box::new(HirTypeRef::Function {
                params: vec![HirTypeRef::TypeParam(TypeParamIndex::new(3))],
                return_type: Box::new(HirTypeRef::Bool),
                is_variadic: false,
            }),
            size: None,
        };
        let HirTypeRef::Array { elem, size } = roundtrip(&nested) else {
            panic!("expected an Array type ref");
        };
        assert!(size.is_none());
        let HirTypeRef::Function { params, .. } = *elem else {
            panic!("expected the element to be a Function type ref");
        };
        assert!(matches!(params[0], HirTypeRef::TypeParam(at) if at.index() == 3));
    }
}
