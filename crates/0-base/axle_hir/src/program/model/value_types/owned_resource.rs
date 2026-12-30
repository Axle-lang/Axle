//! Whether a value owns something its holder has to release.
//!
//! ```text
//!  struct, enum ─► its fields      ┐
//!  tuple, T[N] ──► its elements    ├─► one owning part, and the whole owns
//!  T | null ─────► T               ┘
//!  anything else ► HirType::enum_payload_owns_resource
//! ```
//!
//! A copy of a value that owns nothing is only bits. A copy of one that owns
//! something would be a second owner.
//!
//! Entry: any [`HirType`], declared types included. Exit: a verdict that leans to
//! "owns" for whatever the walk cannot see through.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType, TupleShape};

use crate::program::{HirProgram, HirTypeDef};

impl HirProgram {
    /// `true` when `ty` is — or is a nullable over — a value type that
    /// owns nothing. A nullable value type is still a value type once
    /// non-null, so the two answer alike.
    pub fn is_inert_value_ty(&self, ty: &HirType) -> bool {
        if let HirType::User(id) = ty {
            return self.is_inert_value_type(*id);
        }
        if let HirType::Nullable(inner) = ty {
            return self.is_inert_value_ty(inner);
        }
        false
    }

    /// `true` when `id` is a value type that owns **no** resource,
    /// transitively — no `string`, no owning object, no `Shared` / `Weak`
    /// handle, no dynamic array, at any depth.
    ///
    /// Such a value has no teardown at all: copying it duplicates nothing
    /// that anyone must release, and dropping a copy releases nothing.
    /// That is what makes it safe to exempt from the rules that exist to
    /// stop a second owner appearing.
    ///
    /// **Which way the caution runs.** A `false` here costs an `own`
    /// keyword the author did not need, or a `T | null` they cannot
    /// write — noise. A wrong `true` would let a resource be co-owned
    /// with no bookkeeping, which is a double free. So the recursion
    /// answers `false` for anything it cannot see through: an unresolved
    /// id, a type parameter, a cycle.
    ///
    /// Ownership per field is read from
    /// [`HirType::enum_payload_owns_resource`] — the same predicate the
    /// enum teardown path keys on, so "owns a resource" cannot come to
    /// mean two things.
    pub fn is_inert_value_type(&self, id: TypeId) -> bool {
        let mut visiting = HashSet::new();
        self.value_type_is_inert(id, &mut visiting)
    }

    fn value_type_is_inert(&self, id: TypeId, visiting: &mut HashSet<TypeId>) -> bool {
        if !self.is_value_type(id) {
            return false;
        }

        // A type reached twice on one path is a cycle, unreachable in a
        // well-formed program (a struct cannot contain itself by value). Answering
        // "owns something" rather than recursing keeps a malformed one from hanging
        // the compiler.
        if !visiting.insert(id) {
            return false;
        }

        // A **reservation** has no fields and no variants, so every fold below
        // would answer "owns nothing" by vacuity — the one direction this
        // predicate's own doc calls a double free. Not resolved yet means not
        // known inert.
        let Some(def) = self.resolved_def(id) else {
            visiting.remove(&id);
            return false;
        };
        let inert = match def {
            HirTypeDef::Struct { fields, .. } => fields
                .iter()
                .all(|f| self.field_type_is_inert(&f.ty, visiting)),
            HirTypeDef::Enum { variants, .. } => variants.iter().all(|v| {
                v.fields
                    .iter()
                    .all(|t| self.field_type_is_inert(t, visiting))
            }),

            // A reference type is not a value type, and `is_value_type`
            // above already refused it — enumerated rather than waved
            // through so a new type-def variant must be classified here
            // before it can be called inert.
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => false,
        };
        visiting.remove(&id);
        inert
    }

    /// `true` when a tuple of this shape holds, at any depth, something its owner has
    /// to release. Errs as [`Self::is_inert_value_type`] does: what it cannot see
    /// through owns.
    pub fn tuple_owns_a_resource(&self, shape: &TupleShape) -> bool {
        shape
            .iter()
            .any(|elem| !self.field_type_is_inert(elem, &mut HashSet::new()))
    }

    /// `true` when a value of `ty` is laid out in the slot that holds it and owns
    /// something: a `struct` or an `enum` with an owning part, a tuple or a `T[N]`
    /// with an owning element. A pointer-shaped value is not laid out there and
    /// answers `false`, whatever it owns.
    pub fn inline_value_owns_a_resource(&self, ty: &HirType) -> bool {
        let laid_out_in_place = self.is_aggregate_value(ty) || self.is_bare_value_type(ty);
        laid_out_in_place && !self.field_type_is_inert(ty, &mut HashSet::new())
    }

    /// One field's verdict: a nested value type, a tuple or a `T[N]` recurses into what
    /// it lays out, anything that owns a resource fails, and everything else is a
    /// scalar.
    fn field_type_is_inert(&self, ty: &HirType, visiting: &mut HashSet<TypeId>) -> bool {
        // Written as guards rather than a `match` with a catch-all, so the
        // remaining question — does this field own a resource — is answered by
        // the one enumerated predicate for every other shape, not absorbed by a
        // wildcard that would swallow a new `HirType` variant.
        if let HirType::User(id) = ty {
            return self.value_type_is_inert(*id, visiting);
        }
        if let HirType::Nullable(inner) = ty {
            return self.field_type_is_inert(inner, visiting);
        }
        if let HirType::Tuple(shape) = ty {
            return shape
                .iter()
                .all(|elem| self.field_type_is_inert(elem, visiting));
        }
        if let HirType::Array {
            elem,
            size: ArraySize::Static(_),
        } = ty
        {
            return self.field_type_is_inert(elem, visiting);
        }
        // An object behind a trait is owned like any other; an enum cannot carry one, so
        // the payload predicate does not list it.
        let object_behind_a_trait = matches!(ty, HirType::TraitObject { .. });
        !object_behind_a_trait && !ty.enum_payload_owns_resource()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::naming::Visibility;

    use super::*;
    use crate::program::{DeclaredKind, HirEnumVariant, HirField};

    fn field(ty: HirType) -> HirField {
        HirField {
            name: "f".to_string(),
            ty,
            span: Span::dummy(),
            visibility: Visibility::Public,
        }
    }

    fn struct_def(name: &str, fields: Vec<HirField>) -> HirTypeDef {
        HirTypeDef::Struct {
            name: name.to_string(),
            fields,
            traits: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        }
    }

    fn enum_def(variants: Vec<HirEnumVariant>) -> HirTypeDef {
        HirTypeDef::Enum {
            name: "E".to_string(),
            backing: HirType::I32,
            variants,
            traits: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        }
    }

    fn variant(fields: Vec<HirType>) -> HirEnumVariant {
        HirEnumVariant {
            name: "V".to_string(),
            fields,
            discriminant: 0,
            span: Span::dummy(),
        }
    }

    fn nullable(ty: HirType) -> HirType {
        HirType::Nullable(Box::new(ty))
    }

    /// The nullable form answers like the bare value; a class is not a value
    /// type that owns nothing, and a scalar is not one either.
    #[test]
    fn test_is_inert_value_ty_sees_through_a_nullable_inert_struct() {
        let mut p = HirProgram::new();
        let inert = p.push_type(struct_def("Plain", vec![field(HirType::I32)]));
        let c = p.reserve_type(DeclaredKind::Class, "C", Span::dummy());
        assert!(p.is_inert_value_ty(&nullable(HirType::User(inert))));
        assert!(!p.is_inert_value_ty(&HirType::User(c)));
        assert!(!p.is_inert_value_ty(&HirType::I32));
    }

    /// Scalar fields, a static array and a nested inert struct own nothing, so a
    /// copy of the outer struct releases nothing.
    #[test]
    fn test_is_inert_value_type_holds_for_scalar_fields_and_a_nested_inert_struct() {
        let mut p = HirProgram::new();
        let inner = p.push_type(struct_def("Inner", vec![field(HirType::I64)]));
        let outer = p.push_type(struct_def(
            "Outer",
            vec![
                field(HirType::I32),
                field(HirType::User(inner)),
                field(HirType::Array {
                    elem: Box::new(HirType::I32),
                    size: ArraySize::Static(4),
                }),
            ],
        ));
        assert!(p.is_inert_value_type(inner));
        assert!(p.is_inert_value_type(outer));
    }

    /// A string held one struct down still makes the outer value own a resource:
    /// the check recurses through nested structs rather than reading one level.
    #[test]
    fn test_is_inert_value_type_refuses_a_string_held_by_a_nested_struct() {
        let mut p = HirProgram::new();
        let inner = p.push_type(struct_def("Inner", vec![field(HirType::String)]));
        let outer = p.push_type(struct_def(
            "Outer",
            vec![field(HirType::I32), field(HirType::User(inner))],
        ));
        assert!(!p.is_inert_value_type(inner));
        assert!(!p.is_inert_value_type(outer));
    }

    /// An enum is inert only when every variant's payload is. One shared handle
    /// in any variant makes the whole enum own a resource.
    #[test]
    fn test_is_inert_value_type_judges_an_enum_by_every_variant_payload() {
        let mut p = HirProgram::new();
        let plain = p.push_type(enum_def(vec![variant(vec![HirType::I32])]));
        let owning = p.push_type(enum_def(vec![
            variant(Vec::new()),
            variant(vec![HirType::HeapShared(Box::new(HirType::I32))]),
        ]));
        assert!(p.is_inert_value_type(plain));
        assert!(!p.is_inert_value_type(owning));
    }

    /// A struct holding itself by value is malformed. The walk must answer
    /// "owns something" rather than recurse without end.
    #[test]
    fn test_is_inert_value_type_refuses_a_struct_that_contains_itself() {
        let mut p = HirProgram::new();
        let s = p.reserve_type(DeclaredKind::Struct, "S", Span::dummy());
        p.set_type(s, struct_def("S", vec![field(HirType::User(s))]));
        assert!(!p.is_inert_value_type(s));
    }

    /// Every element a teardown would have to release makes the array own it, the
    /// counted handles and the trait objects included.
    #[test]
    fn test_inline_value_owns_a_resource_judges_a_fixed_array_by_its_element() {
        let mut p = HirProgram::new();
        let class = p.reserve_type(DeclaredKind::Class, "C", Span::dummy());
        let shape = p.reserve_type(DeclaredKind::Trait, "Shape", Span::dummy());
        let object = HirType::User(class);
        let fixed = |elem: HirType| HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Static(2),
        };
        let elements = [
            HirType::String,
            HirType::HeapOwned(Box::new(object.clone())),
            HirType::HeapShared(Box::new(object.clone())),
            HirType::HeapWeak(Box::new(object.clone())),
            HirType::User(shape),
            HirType::TraitObject {
                trait_id: shape,
                args: Vec::new(),
            },
            nullable(HirType::HeapShared(Box::new(object))),
            fixed(HirType::String),
        ];
        for elem in elements {
            let ty = fixed(elem);
            assert!(p.inline_value_owns_a_resource(&ty), "{ty:?}");
        }
        assert!(!p.inline_value_owns_a_resource(&fixed(HirType::I32)));
        assert!(!p.inline_value_owns_a_resource(&fixed(fixed(HirType::Bool))));
        assert!(!p.inline_value_owns_a_resource(&HirType::String));
    }
}
