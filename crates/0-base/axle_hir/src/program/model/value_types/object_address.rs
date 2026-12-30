//! What a value of a type can address: nothing, a buffer, or an object — the
//! question a value asks when it may outlive what it was computed from.
//!
//! One walk of the type gives an [`Addressed`], and two questions read it:
//! [`HirProgram::object_address_in`], for the holder of an object, and
//! [`HirProgram::names_no_storage`], for the owner of anything at all.
//!
//! It is not "does this lower to a pointer". A `string` does, and it addresses
//! its own buffer, a literal or a block of its own: never the inside of an
//! object. A struct value of strings is laid out in the slot that receives it,
//! so a copy of one carries no address either. A class value, a `Shared<T>`, a
//! raw `ptr` and a closure can each carry one.
//!
//! Entry: any [`HirType`]. Exit: a verdict for every type, the widest one for
//! whatever the walk cannot see through.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType};

use crate::program::{HirProgram, HirTypeDef};

/// Whether a value can carry the address of an object, or of a place inside
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum ObjectAddress {
    /// No value of the type can: it is a number, a `string`, or an aggregate
    /// laid out by value whose every part is one of those.
    Absent,
    /// A value of the type can, or the walk could not see through it.
    Possible,
}

/// The widest thing a value can address. Declared narrowest first, so an
/// aggregate reaches the `max` of its parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Addressed {
    /// Nothing: the value is its numbers.
    Nothing,
    /// A buffer of its own kind, a `string`'s or an array's, and no object.
    Buffer,
    /// An object, or something the walk could not see through.
    Object,
}

impl Addressed {
    /// What an aggregate laid out by value reaches.
    fn of_parts(parts: impl IntoIterator<Item = Self>) -> Self {
        parts.into_iter().max().unwrap_or(Self::Nothing)
    }
}

impl HirProgram {
    /// Whether a value of `ty` can carry the address of an object, or of a
    /// place inside one.
    ///
    /// **Which way it errs.** A wrong `Absent` tells a reader that a value
    /// computed from an object leaves that object unnamed, and the object is
    /// then freed, or held in a frame slot, while the value still points into
    /// it: a use-after-free. A wrong `Possible` keeps an object alive with no
    /// holder left to release it: a leak. So every type the walk cannot see
    /// through answers `Possible` — a class, a trait object, a pointer of any
    /// kind, a closure, a future, a type parameter, an unresolved or cyclic
    /// definition.
    ///
    /// A `string` answers `Absent`: the value addresses a literal or a buffer
    /// of its own, never storage inside an object, which is what lets every
    /// `string` be released uniformly. A dynamic array addresses its own block
    /// the same way, and answers for its elements.
    pub fn object_address_in(&self, ty: &HirType) -> ObjectAddress {
        match self.addressed_by(ty) {
            Addressed::Nothing | Addressed::Buffer => ObjectAddress::Absent,
            Addressed::Object => ObjectAddress::Possible,
        }
    }

    /// `true` when a value of `ty` cannot name storage another value owns: a
    /// number, an `enum` without a payload, a `struct` or a tuple of those.
    ///
    /// It sees through a value type's fields. Not [`Self::is_inert_value_ty`], which asks what a
    /// value *owns*: a struct holding a raw pointer owns nothing and still names
    /// what the pointer was taken from.
    ///
    /// **Which way it errs.** A wrong `true` releases storage the value still
    /// points into; a wrong `false` leaks what was lent to compute it. Whatever
    /// the walk cannot see through answers `false`.
    pub fn names_no_storage(&self, ty: &HirType) -> bool {
        self.addressed_by(ty) == Addressed::Nothing
    }

    fn addressed_by(&self, ty: &HirType) -> Addressed {
        self.addressed_under(ty, &mut HashSet::new())
    }

    fn addressed_under(&self, ty: &HirType, visiting: &mut HashSet<TypeId>) -> Addressed {
        match ty {
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::Bounded { .. } => Addressed::Nothing,
            HirType::String => Addressed::Buffer,
            HirType::Array {
                elem,
                size: ArraySize::Dynamic,
            } => self.addressed_under(elem, visiting).max(Addressed::Buffer),
            HirType::Nullable(inner)
            | HirType::Range(inner)
            | HirType::Array {
                elem: inner,
                size: ArraySize::Static(_),
            }
            | HirType::Vec { elem: inner, .. } => self.addressed_under(inner, visiting),
            HirType::Tuple(shape) => Addressed::of_parts(
                shape
                    .elems
                    .iter()
                    .map(|elem| self.addressed_under(elem, visiting)),
            ),
            HirType::User(id) => self.addressed_by_value_type(*id, visiting),
            HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::TraitObject { .. }
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => Addressed::Object,
        }
    }

    /// A `struct` or an `enum` answers for its fields; a class, an exception
    /// and a trait are object addresses themselves.
    fn addressed_by_value_type(&self, id: TypeId, visiting: &mut HashSet<TypeId>) -> Addressed {
        // A value type cannot contain itself by value, so a type met twice on one
        // path is a malformed program; answering `Object` keeps it from hanging
        // the compiler.
        if !visiting.insert(id) {
            return Addressed::Object;
        }
        // A reservation has no fields yet, and an empty fold would answer
        // `Nothing` by vacuity.
        let verdict = match self.resolved_def(id) {
            Some(HirTypeDef::Struct { fields, .. }) => Addressed::of_parts(
                fields
                    .iter()
                    .map(|field| self.addressed_under(&field.ty, visiting)),
            ),
            Some(HirTypeDef::Enum { variants, .. }) => Addressed::of_parts(
                variants
                    .iter()
                    .flat_map(|variant| &variant.fields)
                    .map(|field| self.addressed_under(field, visiting)),
            ),
            Some(
                HirTypeDef::Class { .. }
                | HirTypeDef::Exception { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Alias { .. },
            )
            | None => Addressed::Object,
        };
        visiting.remove(&id);
        verdict
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::TupleShape;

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

    fn enum_def(fields: Vec<HirType>) -> HirTypeDef {
        HirTypeDef::Enum {
            name: "E".to_string(),
            backing: HirType::I32,
            variants: vec![HirEnumVariant {
                name: "V".to_string(),
                fields,
                discriminant: 0,
                span: Span::dummy(),
            }],
            traits: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        }
    }

    fn dynamic(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Dynamic,
        }
    }

    #[test]
    fn test_object_address_in_scalars_and_strings_is_absent() {
        let p = HirProgram::new();
        for ty in [HirType::I32, HirType::F64, HirType::Unit, HirType::String] {
            assert_eq!(p.object_address_in(&ty), ObjectAddress::Absent);
        }
        assert_eq!(
            p.object_address_in(&dynamic(HirType::String)),
            ObjectAddress::Absent
        );
    }

    #[test]
    fn test_object_address_in_pointers_and_closures_is_possible() {
        let mut p = HirProgram::new();
        let class = p.reserve_type(DeclaredKind::Class, "Obj", Span::dummy());
        let object = HirType::HeapOwned(Box::new(HirType::User(class)));
        for ty in [
            object.clone(),
            HirType::User(class),
            HirType::HeapShared(Box::new(HirType::User(class))),
            HirType::Ptr(None),
            dynamic(object),
        ] {
            assert_eq!(p.object_address_in(&ty), ObjectAddress::Possible);
        }
    }

    /// A struct of strings is copied into the slot that receives it; one with a
    /// field that is an object address carries that address with it.
    #[test]
    fn test_object_address_in_a_struct_answers_for_its_fields() {
        let mut p = HirProgram::new();
        let class = p.reserve_type(DeclaredKind::Class, "Obj", Span::dummy());
        let paths = p.push_type(struct_def(
            "Paths",
            vec![field(HirType::String), field(HirType::I32)],
        ));
        let nested = HirType::Tuple(TupleShape::unlabelled(vec![
            HirType::I64,
            HirType::User(paths),
        ]));
        let holder = p.push_type(struct_def(
            "Holder",
            vec![field(HirType::User(paths)), field(HirType::User(class))],
        ));
        assert_eq!(
            p.object_address_in(&HirType::User(paths)),
            ObjectAddress::Absent
        );
        assert_eq!(p.object_address_in(&nested), ObjectAddress::Absent);
        assert_eq!(
            p.object_address_in(&HirType::User(holder)),
            ObjectAddress::Possible
        );
    }

    #[test]
    fn test_object_address_in_an_enum_answers_for_its_payloads() {
        let mut p = HirProgram::new();
        let class = p.reserve_type(DeclaredKind::Class, "Obj", Span::dummy());
        let text = p.push_type(enum_def(vec![HirType::String]));
        let object = p.push_type(enum_def(vec![HirType::User(class)]));
        assert_eq!(
            p.object_address_in(&HirType::User(text)),
            ObjectAddress::Absent
        );
        assert_eq!(
            p.object_address_in(&HirType::User(object)),
            ObjectAddress::Possible
        );
    }

    /// Plain data at any depth names nothing; one buffer anywhere in it does.
    #[test]
    fn test_names_no_storage_sees_through_a_value_type() {
        let mut p = HirProgram::new();
        let tag = p.push_type(enum_def(Vec::new()));
        let plain = p.push_type(struct_def(
            "Plain",
            vec![field(HirType::I64), field(HirType::User(tag))],
        ));
        let named = p.push_type(struct_def("Named", vec![field(HirType::String)]));
        let plain = HirType::User(plain);
        let named = HirType::User(named);
        let types = [
            HirType::I32,
            HirType::Unit,
            plain.clone(),
            HirType::Nullable(Box::new(plain.clone())),
            HirType::Tuple(TupleShape::unlabelled(vec![plain.clone(), HirType::Bool])),
        ];
        for ty in types {
            assert!(p.names_no_storage(&ty), "{ty:?} is its numbers");
        }
        let types = [
            HirType::String,
            named.clone(),
            HirType::Tuple(TupleShape::unlabelled(vec![plain.clone(), named])),
            dynamic(plain),
        ];
        for ty in types {
            assert!(!p.names_no_storage(&ty), "{ty:?} names a buffer");
        }
    }

    /// A struct holding a raw pointer owns nothing, and still names what the
    /// pointer was taken from: the two questions part here.
    #[test]
    fn test_names_no_storage_refuses_a_struct_holding_a_raw_pointer() {
        let mut p = HirProgram::new();
        let view = p.push_type(struct_def("View", vec![field(HirType::Ptr(None))]));
        assert!(p.is_inert_value_type(view));
        assert!(!p.names_no_storage(&HirType::User(view)));
    }

    #[test]
    fn test_names_no_storage_refuses_a_reserved_enum() {
        let mut p = HirProgram::new();
        let id = p.reserve_type(DeclaredKind::Enum, "Later", Span::dummy());
        assert!(!p.names_no_storage(&HirType::User(id)));
    }

    /// A reservation has no fields yet: `Absent` there would be a verdict by
    /// vacuity, the use-after-free direction.
    #[test]
    fn test_object_address_in_a_reserved_struct_is_possible() {
        let mut p = HirProgram::new();
        let id = p.reserve_type(DeclaredKind::Struct, "Later", Span::dummy());
        assert_eq!(
            p.object_address_in(&HirType::User(id)),
            ObjectAddress::Possible
        );
    }
}
