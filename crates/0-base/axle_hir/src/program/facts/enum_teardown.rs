//! `EnumTeardown` — what each variant of an enum releases when a value of it
//! dies.
//!
//! A fact of the enum and not of the release statement: a variant takes its
//! payload over when it is built, so every value of the enum owes the same
//! releases wherever it dies.
//!
//! Entry: the destructors are in the program, which is what tells an element that
//! runs one from an element that does not. Exit: codegen switches on the tag and
//! transcribes the shapes.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayElementCleanup, ReleaseShape};

use crate::program::HirEnumVariant;

/// One payload field of one variant of an enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PayloadField {
    /// The enum that declares the variant.
    pub enum_ty: TypeId,
    /// The variant, by its place in the declaration.
    pub variant: VariantIndex,
    /// The field, by its place in the variant.
    pub field: FieldIndex,
}

/// The releases an enum owes, one entry per variant that owes any.
#[derive(Debug, Clone, PartialEq)]
pub struct EnumTeardown {
    /// In declaration order. A variant left out has nothing to release.
    pub variants: Vec<VariantTeardown>,
}

/// The releases one variant owes.
#[derive(Debug, Clone, PartialEq)]
pub struct VariantTeardown {
    /// The variant's index in the enum's declaration.
    pub variant: VariantIndex,
    /// Never empty, in the order the payload fields are declared.
    pub payloads: Vec<PayloadRelease>,
}

/// The release one payload field owes.
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadRelease {
    /// The field's index in its variant.
    pub field: FieldIndex,
    /// How it is released.
    pub shape: ReleaseShape,
}

impl EnumTeardown {
    /// The teardown of `enum_ty`, which declares `variants`; `None` when none of them
    /// owns anything. `slots_of` says what the slots of a `T[]` payload are owed.
    pub fn of(
        enum_ty: TypeId,
        variants: &[HirEnumVariant],
        slots_of: impl Fn(PayloadField, &HirType) -> ArrayElementCleanup,
    ) -> Option<Self> {
        let owing: Vec<VariantTeardown> = VariantIndex::numbered(variants)
            .map(|(variant, declared)| VariantTeardown {
                variant,
                payloads: declared.owned_payloads(|field, elem| {
                    let payload = PayloadField {
                        enum_ty,
                        variant,
                        field,
                    };
                    slots_of(payload, elem)
                }),
            })
            .filter(|teardown| !teardown.payloads.is_empty())
            .collect();

        match owing.is_empty() {
            true => None,
            false => Some(EnumTeardown { variants: owing }),
        }
    }

    /// Every release the enum may owe, whichever variant a value holds.
    pub fn shapes(&self) -> impl Iterator<Item = &ReleaseShape> {
        self.variants
            .iter()
            .flat_map(|variant| &variant.payloads)
            .map(|payload| &payload.shape)
    }
}

impl HirEnumVariant {
    /// The payload fields this variant owns, with the release each is owed.
    fn owned_payloads(
        &self,
        slots_of: impl Fn(FieldIndex, &HirType) -> ArrayElementCleanup,
    ) -> Vec<PayloadRelease> {
        FieldIndex::numbered(&self.fields)
            .filter_map(|(field, ty)| {
                Some(PayloadRelease {
                    field,
                    shape: ty.enum_payload_release(|elem| slots_of(field, elem))?,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::ArraySize;

    use super::*;

    const NODE: TypeId = TypeId::new(4);
    const ENUM: TypeId = TypeId::new(5);

    fn variant(name: &str, fields: Vec<HirType>) -> HirEnumVariant {
        HirEnumVariant {
            name: name.to_string(),
            fields,
            discriminant: 0,
            span: Span::dummy(),
        }
    }

    fn array_of(elem: HirType, size: ArraySize) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size,
        }
    }

    /// The slots of a `Node[]` run a destructor, those of any other array none.
    fn node_slots(_: PayloadField, elem: &HirType) -> ArrayElementCleanup {
        match elem.directly_owned_user() {
            Some(class) => ArrayElementCleanup::DtorThenFree(class),
            None => ArrayElementCleanup::None,
        }
    }

    #[test]
    fn test_an_enum_that_owns_nothing_has_no_teardown() {
        let plain = [
            variant("Off", vec![]),
            variant("At", vec![HirType::I32, HirType::F64]),
            variant("Row", vec![array_of(HirType::String, ArraySize::Static(3))]),
        ];
        assert_eq!(EnumTeardown::of(ENUM, &plain, node_slots), None);
    }

    /// The scalars between two owned fields keep their place in the numbering, and
    /// a variant that owns nothing is left out without shifting the next one.
    #[test]
    fn test_a_payload_keeps_the_index_it_is_declared_at() {
        let declared = [
            variant("Off", vec![HirType::I32]),
            variant(
                "Full",
                vec![
                    HirType::I64,
                    HirType::String,
                    HirType::Bool,
                    HirType::heap_owned_class(NODE),
                ],
            ),
        ];
        let expected = EnumTeardown {
            variants: vec![VariantTeardown {
                variant: VariantIndex::new(1),
                payloads: vec![
                    PayloadRelease {
                        field: FieldIndex::new(1),
                        shape: ReleaseShape::String,
                    },
                    PayloadRelease {
                        field: FieldIndex::new(3),
                        shape: ReleaseShape::Object(Some(NODE)),
                    },
                ],
            }],
        };
        assert_eq!(
            EnumTeardown::of(ENUM, &declared, node_slots),
            Some(expected)
        );
    }

    /// Two arrays of one variant are asked separately: the answer for the slots of
    /// one says nothing of the other.
    #[test]
    fn test_each_array_payload_is_asked_what_its_own_slots_are_owed() {
        let declared = [variant(
            "Both",
            vec![
                array_of(HirType::I32, ArraySize::Dynamic),
                array_of(HirType::heap_owned_class(NODE), ArraySize::Dynamic),
            ],
        )];
        let teardown =
            EnumTeardown::of(ENUM, &declared, node_slots).expect("both arrays are owned");
        assert_eq!(
            teardown.shapes().collect::<Vec<_>>(),
            [
                &ReleaseShape::Array(ArrayElementCleanup::None),
                &ReleaseShape::Array(ArrayElementCleanup::DtorThenFree(NODE)),
            ]
        );
    }
}
