//! Value types, and which of them own nothing.
//!
//! `HirType::User(id)` spells a class, an exception, a struct and an enum
//! the same way, and three separate decisions need them told apart:
//!
//! * **`borrow_escape`** (E0513) asks whether storing a parameter into a
//!   field lets a *reference* outlive its owner. A struct is copied into
//!   the slot, so there is no reference to outlive anything.
//! * **`Nullable<T>`'s representation** asks whether `T` is pointer-shaped
//!   (null pointer = the sentinel) or needs the tagged
//!   `{ i1 present, T value }` form.
//! * **an enum payload** asks whether a field brings drop glue the
//!   tag-keyed teardown would have to emit.
//!
//! The first two need "is this a value type"; the third — and the *safe*
//! half of the first two — needs the stronger "and does it own a
//! resource". Both live here, on the program, because the answer is in
//! the type *definition* and `HirType` alone cannot reach it.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType, TupleShape};

use crate::program::{HirProgram, HirTypeDef};

impl HirProgram {
    /// `true` when `id` names a **value** type — a `struct` or an `enum`.
    ///
    /// A class and an exception are reference types: a binding holds a
    /// pointer to one instance, and two bindings can address the same
    /// object. A struct and an enum are copied at every assignment,
    /// argument pass and field store, so a second binding is a second
    /// object.
    pub fn is_value_type(&self, id: TypeId) -> bool {
        matches!(
            self.try_type_def(id),
            Some(HirTypeDef::Struct { .. }) | Some(HirTypeDef::Enum { .. })
        )
    }

    /// `true` when `ty` is a `struct` or an `enum` **value** — bare, or under a
    /// nullable — as opposed to the owning pointer an allocation (`new T(…)`)
    /// yields.
    ///
    /// `share` moves an owned *pointer* into a refcounted block; a value has
    /// no address to move, so the operand of a `share` for which this holds
    /// has nothing to wrap.
    pub fn is_bare_value_type(&self, ty: &HirType) -> bool {
        let mut ty = ty;
        while let HirType::Nullable(inner) = ty {
            ty = inner;
        }
        matches!(ty, HirType::User(id) if self.is_value_type(*id))
    }

    /// `true` when `id` names a `struct` — the one `User` kind whose value
    /// is an **aggregate** rather than a word.
    ///
    /// A class, an exception and a trait object are addresses; an `enum` is
    /// its tag. Each of those fits a register, which is what every rule that
    /// asks this needs: a struct does not, so an operation defined on words
    /// (`==`, a numeric coercion) has no shape for it and must refuse it
    /// rather than hand an aggregate to a scalar core.
    pub fn is_struct_type(&self, id: TypeId) -> bool {
        matches!(self.try_type_def(id), Some(HirTypeDef::Struct { .. }))
    }

    /// `true` when `id` names an `enum`, whose value is its tag (and, for a
    /// payload variant, the fields beside it).
    pub fn is_enum_type(&self, id: TypeId) -> bool {
        matches!(self.try_type_def(id), Some(HirTypeDef::Enum { .. }))
    }

    /// `true` when `ty` is an aggregate held by value — a struct, a tuple, a
    /// `T[N]` — as opposed to a handle (an object, a `T[]`, a `Shared<T>`)
    /// and to a word (a number, an enum's tag).
    ///
    /// The name of such a value *is* the value: writing it in part or in whole
    /// writes the binding, where writing through a handle leaves the handle as
    /// it was. A `mut` parameter of one is the caller's value, so `p = …`
    /// writes the caller too.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn is_aggregate_value(&self, ty: &HirType) -> bool {
        match ty {
            HirType::User(id) => self.is_struct_type(*id),
            HirType::Tuple(_) => true,
            HirType::Array {
                size: ArraySize::Static(_),
                ..
            } => true,
            // Every other shape is a word or a handle: the controlled wildcard
            // answers "not an aggregate value", which keeps `p = …` refused.
            _ => false,
        }
    }

    /// Whether a body that declares a parameter of type `ty` under `written`
    /// honours a contract that declares it under `contract` — the one question
    /// both doors of trait conformance ask of a parameter's ownership.
    ///
    /// Ownership must honour ([`OwnershipKind::honours`]) **and** the two must
    /// cross the call boundary alike: a `mut` value travels by address and every
    /// other parameter by value ([`ParamPassing`](axle_hir_core::verdict::ParamPassing)),
    /// so a read-only body under a `mut` struct contract would read an address as
    /// the value it declared. The
    /// structural check reads that convention off the stamped parameters; an
    /// `impl` block is judged before the stamp, so it asks the type here.
    pub fn parameter_honours_contract(
        &self,
        written: OwnershipKind,
        contract: OwnershipKind,
        ty: &HirType,
    ) -> bool {
        written.honours(contract)
            && self.writes_callers_value(written, ty) == self.writes_callers_value(contract, ty)
    }

    /// `true` for a `mut` parameter held by value ([`Self::is_aggregate_value`]): its
    /// name is the caller's value, so every write has to land in the caller's storage.
    pub fn writes_callers_value(&self, ownership: OwnershipKind, ty: &HirType) -> bool {
        ownership == OwnershipKind::Mutable && self.is_aggregate_value(ty)
    }

    /// Whether a value of `ty` is an **object address** — a pointer an
    /// operation can read *through*: dereference, GEP, index a field, walk the
    /// object graph.
    ///
    /// Not "does this lower to an LLVM pointer": a `string` and a raw `Ptr` do,
    /// and neither addresses an object. The answer here is the one ownership,
    /// indexing and pattern lowering hold: the memory-aware pointer wrappers, a
    /// `User(id)` whose definition says so, and a `Nullable` of either.
    ///
    /// A `User(id)` is an address for a `class`, an `exception` and a trait
    /// object, the aggregate itself for a `struct` and an `enum` — and an `i64`
    /// for a stdlib handle class. A `Nullable` over an address *is* that
    /// address, every bit of it, so the wrapper does not change the answer;
    /// over a value type it is the tagged `{ i1 present, T }` pair, which is
    /// not one.
    pub fn is_pointer_represented(&self, ty: &HirType) -> bool {
        match ty {
            HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_) => true,
            HirType::Nullable(inner) => self.is_pointer_represented(inner),
            HirType::User(id) => {
                !self.is_value_type(*id) && !self.stdlib_handle_classes.contains(id)
            }
            // A trait object is an address whatever its arguments name: the
            // dispatch reads the object's own tag, and no argument changes how
            // the value is reached.
            HirType::TraitObject { .. } => true,
            HirType::Bounded { .. }
            | HirType::I8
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
            | HirType::String
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// The `User` ids a `T | null` has to carry as the tagged
    /// `{ present, value }` pair — the value types, minus the stdlib
    /// handle classes, whose runtime value is an `i64` with `0` as its own
    /// sentinel.
    ///
    /// Built once and handed to [`axle_hir_core::ty::nullable::is_tagged`] by a
    /// consumer that cannot reach the program — codegen's type mapper
    /// answers this question on every `map`, long after the type table is
    /// out of reach. The set is the *answer*; the rule stays in one place.
    pub fn tagged_nullable_user_ids(&self) -> HashSet<TypeId> {
        self.types
            .iter()
            .filter(|(id, _)| self.is_value_type(*id) && !self.stdlib_handle_classes.contains(id))
            .map(|(id, _)| *id)
            .collect()
    }

    /// `true` when `id` names an `enum` no variant of which carries a
    /// field — a named integer, stored at the width of its backing type.
    ///
    /// Such a value is a scalar in every sense a consumer cares about: it
    /// is its tag, and it owns nothing, so nothing has to be released for
    /// it and nothing has to be laid out beside it.
    ///
    /// Asked through [`HirProgram::resolved_def`], because "no variant carries
    /// a field" is `variants.iter().all(…)` and a **reservation** carries no
    /// variants at all — which would make a payload-bearing enum declared
    /// further down the file answer "scalar, nothing to release" and leak its
    /// payload. A reservation answers `false`: it is not *known* to be
    /// tag-only, and that is the direction that costs a layout rather than a
    /// release.
    pub fn is_tag_only_enum(&self, id: TypeId) -> bool {
        matches!(
            self.resolved_def(id),
            Some(HirTypeDef::Enum { variants, .. }) if variants.iter().all(|v| v.fields.is_empty())
        )
    }

    /// `true` when `ty` may be an `enum` variant's payload.
    ///
    /// The tag-keyed teardown has to be able to release whatever a
    /// variant holds, and what it can release is: a scalar (nothing to
    /// do), a tag-only `enum` (a scalar by another name), and the four
    /// owning shapes [`HirType::enum_payload_release`] classifies — a
    /// `string`, an owning object, a `Shared` / `Weak` handle, a dynamic
    /// array. A static `T[N]`, a tuple, a vector and a payload-*bearing*
    /// enum are out: releasing one would need a teardown no lowering
    /// emits, so the value would leak rather than be freed.
    pub fn is_supported_enum_payload(&self, ty: &HirType) -> bool {
        if let HirType::User(id) = ty {
            return self.is_tag_only_enum(*id);
        }
        ty.is_value_primitive() || ty.enum_payload_owns_resource()
    }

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

    /// Every struct a value of type `ty` lays out by value: the struct `ty`
    /// names — bare, under a nullable, or inside a tuple or a fixed-size array —
    /// and, recursively, each struct nested in it.
    ///
    /// A copy of such a value copies the handle every field of those structs
    /// holds, so a second name for the value is a second name for each of
    /// them. A class, an enum and a scalar answer empty: a class copy is the
    /// same object, and neither of the others holds a struct by value.
    pub fn structs_laid_out_in(&self, ty: &HirType) -> Vec<TypeId> {
        let mut structs = Vec::new();
        let mut visiting = HashSet::new();
        self.collect_structs_laid_out_in(ty, &mut visiting, &mut structs);
        structs
    }

    fn collect_structs_laid_out_in(
        &self,
        ty: &HirType,
        visiting: &mut HashSet<TypeId>,
        structs: &mut Vec<TypeId>,
    ) {
        let id = match ty {
            HirType::User(id) => id,
            HirType::Nullable(inner) => {
                return self.collect_structs_laid_out_in(inner, visiting, structs);
            }
            HirType::Tuple(shape) => {
                for elem in &shape.elems {
                    self.collect_structs_laid_out_in(elem, visiting, structs);
                }
                return;
            }
            HirType::Array {
                elem,
                size: ArraySize::Static(_),
            } => return self.collect_structs_laid_out_in(elem, visiting, structs),
            // A handle, a number or a reference: nothing laid out by value.
            HirType::Bounded { .. }
            | HirType::I8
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
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => return,
        };
        // A type reached twice on one path is a cycle a well-formed program
        // cannot spell; stopping keeps a malformed one from hanging the compiler.
        if !visiting.insert(*id) {
            return;
        }
        if let Some(HirTypeDef::Struct { fields, .. }) = self.resolved_def(*id) {
            if !structs.contains(id) {
                structs.push(*id);
            }
            for field in fields {
                self.collect_structs_laid_out_in(&field.ty, visiting, structs);
            }
        }
        visiting.remove(id);
    }

    /// `true` when a tuple of this shape holds, at any depth, something its owner has
    /// to release. Errs as [`Self::is_inert_value_type`] does: what it cannot see
    /// through owns.
    pub fn tuple_owns_a_resource(&self, shape: &TupleShape) -> bool {
        shape
            .iter()
            .any(|elem| !self.field_type_is_inert(elem, &mut HashSet::new()))
    }

    /// One field's verdict: a nested value type or tuple recurses, anything that
    /// owns a resource fails, and everything else is a scalar.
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
        !ty.enum_payload_owns_resource()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::naming::Visibility;

    use super::*;
    use crate::program::{DeclaredKind, HirEnumVariant, HirField};

    /// A reservation carries its **kind** — that is what a lowering-time rule
    /// asks it, and answering "struct" for every declaration made a cast off a
    /// forward-declared `enum` a hard error.
    #[test]
    fn test_reserved_type_reports_its_declared_kind() {
        let mut p = HirProgram::new();
        let e = p.reserve_type(DeclaredKind::Enum, "Btn", Span::dummy());
        let c = p.reserve_type(DeclaredKind::Class, "Box", Span::dummy());
        assert!(matches!(p.types[e.index()].1, HirTypeDef::Enum { .. }));
        assert!(matches!(p.types[c.index()].1, HirTypeDef::Class { .. }));
    }

    /// …and carries no **contents**, so nothing may read one. Every predicate
    /// that folds over a definition's fields or variants answers the permissive
    /// way on an empty collection, and for `is_inert_value_type` the permissive
    /// answer is a double free — so a reservation must not reach the fold at
    /// all.
    #[test]
    fn test_reserved_type_answers_no_content_question() {
        let mut p = HirProgram::new();
        let id = p.reserve_type(DeclaredKind::Enum, "Ev", Span::dummy());
        assert!(p.resolved_def(id).is_none());
        assert!(
            !p.is_tag_only_enum(id),
            "an enum with no variants *yet* is not a tag-only enum"
        );
        assert!(
            !p.is_inert_value_type(id),
            "a reservation owns nothing only by vacuity — the unsafe direction"
        );
    }

    /// `set_type` is what ends a reservation: after it the definition is
    /// readable, and the same questions answer from real contents.
    #[test]
    fn test_set_type_resolves_the_reservation() {
        let mut p = HirProgram::new();
        let id = p.reserve_type(DeclaredKind::Enum, "Ev", Span::dummy());
        p.set_type(
            id,
            HirTypeDef::Enum {
                name: "Ev".into(),
                backing: HirType::I32,
                variants: Vec::new(),
                traits: Vec::new(),
                methods: Vec::new(),
                span: Span::dummy(),
            },
        );
        assert!(p.resolved_def(id).is_some());
        assert!(p.is_tag_only_enum(id), "no variant carries a field");
    }

    /// A read-only body honours a `mut` contract on a handle, where the call
    /// convention is the same, but not on a struct, which `mut` passes by
    /// address; and a body that writes, or releases, a slot the contract keeps
    /// read-only is refused for every type.
    #[test]
    fn test_parameter_honours_contract_follows_the_call_convention() {
        let mut p = HirProgram::new();
        let aggregate = p.push_type(struct_def("Point", vec![field(HirType::I32)]));
        let handle = p.reserve_type(DeclaredKind::Class, "Obj", Span::dummy());
        let (borrowed, mutable, owned) = (
            OwnershipKind::Borrowed,
            OwnershipKind::Mutable,
            OwnershipKind::Owned,
        );
        let struct_ty = HirType::User(aggregate);
        let handle_ty = HirType::User(handle);

        assert!(p.parameter_honours_contract(borrowed, mutable, &handle_ty));
        assert!(!p.parameter_honours_contract(borrowed, mutable, &struct_ty));
        assert!(p.parameter_honours_contract(mutable, mutable, &struct_ty));
        assert!(!p.parameter_honours_contract(mutable, borrowed, &handle_ty));
        assert!(!p.parameter_honours_contract(owned, borrowed, &handle_ty));
        assert!(!p.parameter_honours_contract(borrowed, owned, &handle_ty));
    }

    /// A struct value lays out itself and every struct nested in it; a class,
    /// a scalar and a dynamic array of structs lay out none.
    #[test]
    fn test_structs_laid_out_in_reaches_nested_structs_and_stops_at_a_handle() {
        let mut p = HirProgram::new();
        let inner = p.push_type(struct_def("Inner", vec![field(HirType::I32)]));
        let outer = p.push_type(struct_def(
            "Outer",
            vec![field(HirType::I32), field(HirType::User(inner))],
        ));
        let class = p.reserve_type(DeclaredKind::Class, "Obj", Span::dummy());

        assert_eq!(
            p.structs_laid_out_in(&HirType::User(outer)),
            vec![outer, inner]
        );
        let pair = HirType::Tuple(axle_hir_core::ty::TupleShape::unlabelled(vec![
            HirType::I32,
            HirType::User(inner),
        ]));
        assert_eq!(p.structs_laid_out_in(&pair), vec![inner]);
        let buffer = HirType::Array {
            elem: Box::new(HirType::User(inner)),
            size: ArraySize::Dynamic,
        };
        assert!(p.structs_laid_out_in(&buffer).is_empty());
        assert!(p.structs_laid_out_in(&HirType::I32).is_empty());
        assert!(p.structs_laid_out_in(&HirType::User(class)).is_empty());
    }

    /// A stdlib handle class lowers to an `i64`: nothing reads *through* it, so
    /// a pattern listing its fields must be refused, and a plain class stays an
    /// address.
    #[test]
    fn test_handle_class_is_not_pointer_represented() {
        let mut p = HirProgram::new();
        let handle = p.reserve_type(DeclaredKind::Class, "Handle", Span::dummy());
        let plain = p.reserve_type(DeclaredKind::Class, "Plain", Span::dummy());
        p.stdlib_handle_classes.insert(handle);
        assert!(!p.is_pointer_represented(&HirType::User(handle)));
        assert!(!p.is_pointer_represented(&HirType::Nullable(Box::new(HirType::User(handle)))));
        assert!(p.is_pointer_represented(&HirType::User(plain)));
    }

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

    /// Only a `struct` and an `enum` copy at every assignment. A class, an
    /// alias and an id no program holds are not value types.
    #[test]
    fn test_is_value_type_holds_for_struct_and_enum_only() {
        let mut p = HirProgram::new();
        let s = p.push_type(struct_def("S", Vec::new()));
        let e = p.push_type(enum_def(Vec::new()));
        let c = p.reserve_type(DeclaredKind::Class, "C", Span::dummy());
        let a = p.push_type(HirTypeDef::Alias {
            name: "A".to_string(),
            target: HirType::I32,
            span: Span::dummy(),
        });
        assert!(p.is_value_type(s));
        assert!(p.is_value_type(e));
        assert!(!p.is_value_type(c));
        assert!(!p.is_value_type(a));
        assert!(!p.is_value_type(TypeId::new(99)));
    }

    #[test]
    fn test_is_struct_type_holds_for_a_struct_and_not_an_enum() {
        let mut p = HirProgram::new();
        let s = p.push_type(struct_def("S", Vec::new()));
        let e = p.push_type(enum_def(Vec::new()));
        assert!(p.is_struct_type(s));
        assert!(!p.is_struct_type(e));
    }

    /// A bare value is a struct or an enum under any number of nullable layers;
    /// a nullable class, a nullable string and a scalar are not.
    #[test]
    fn test_is_bare_value_type_sees_through_every_nullable_layer() {
        let mut p = HirProgram::new();
        let s = p.push_type(struct_def("S", Vec::new()));
        let e = p.push_type(enum_def(Vec::new()));
        let c = p.reserve_type(DeclaredKind::Class, "C", Span::dummy());
        assert!(p.is_bare_value_type(&HirType::User(s)));
        assert!(p.is_bare_value_type(&nullable(nullable(HirType::User(e)))));
        assert!(!p.is_bare_value_type(&HirType::User(c)));
        assert!(!p.is_bare_value_type(&nullable(HirType::String)));
        assert!(!p.is_bare_value_type(&HirType::I32));
    }

    /// An address an operation reads through: the owning and shared wrappers,
    /// a class and a nullable of either. A struct, an enum and a scalar are
    /// values, whatever their nullable wrapping.
    #[test]
    fn test_is_pointer_represented_for_addresses_and_not_for_values() {
        let mut p = HirProgram::new();
        let s = p.push_type(struct_def("S", Vec::new()));
        let e = p.push_type(enum_def(Vec::new()));
        let c = p.reserve_type(DeclaredKind::Class, "C", Span::dummy());
        assert!(p.is_pointer_represented(&HirType::HeapOwned(Box::new(HirType::I32))));
        assert!(p.is_pointer_represented(&HirType::HeapShared(Box::new(HirType::I32))));
        assert!(p.is_pointer_represented(&HirType::Borrow(Box::new(HirType::I32))));
        assert!(p.is_pointer_represented(&HirType::User(c)));
        assert!(p.is_pointer_represented(&nullable(HirType::User(c))));
        assert!(!p.is_pointer_represented(&HirType::User(s)));
        assert!(!p.is_pointer_represented(&nullable(HirType::User(s))));
        assert!(!p.is_pointer_represented(&HirType::User(e)));
        assert!(!p.is_pointer_represented(&HirType::String));
        assert!(!p.is_pointer_represented(&HirType::I32));
    }

    /// The set a codegen type mapper reads in place of the program: every value
    /// type is tagged under a nullable, and a class is not.
    #[test]
    fn test_tagged_nullable_user_ids_holds_the_value_types_only() {
        let mut p = HirProgram::new();
        let s = p.push_type(struct_def("S", Vec::new()));
        let e = p.push_type(enum_def(Vec::new()));
        let c = p.reserve_type(DeclaredKind::Class, "C", Span::dummy());
        let tagged = p.tagged_nullable_user_ids();
        assert!(tagged.contains(&s));
        assert!(tagged.contains(&e));
        assert!(!tagged.contains(&c));
        assert_eq!(tagged.len(), 2);
    }

    /// A named integer is an enum no variant of which carries a field. One field
    /// on any variant makes it a payload enum with a release to emit, and a
    /// struct is never a tag-only enum.
    #[test]
    fn test_is_tag_only_enum_refuses_an_enum_with_a_payload_field() {
        let mut p = HirProgram::new();
        let tags = p.push_type(enum_def(vec![variant(Vec::new()), variant(Vec::new())]));
        let payload = p.push_type(enum_def(vec![
            variant(Vec::new()),
            variant(vec![HirType::String]),
        ]));
        let s = p.push_type(struct_def("S", Vec::new()));
        assert!(p.is_tag_only_enum(tags));
        assert!(!p.is_tag_only_enum(payload));
        assert!(!p.is_tag_only_enum(s));
    }

    /// The payloads the tag-keyed teardown can release: a scalar, a string, an
    /// owning object, a shared handle, a dynamic array and a tag-only enum.
    #[test]
    fn test_is_supported_enum_payload_accepts_scalars_owners_and_tag_only_enums() {
        let mut p = HirProgram::new();
        let tags = p.push_type(enum_def(vec![variant(Vec::new())]));
        let class = p.reserve_type(DeclaredKind::Class, "C", Span::dummy());
        assert!(p.is_supported_enum_payload(&HirType::I32));
        assert!(p.is_supported_enum_payload(&HirType::Bool));
        assert!(p.is_supported_enum_payload(&HirType::String));
        assert!(p.is_supported_enum_payload(&HirType::HeapOwned(Box::new(HirType::User(class)))));
        assert!(p.is_supported_enum_payload(&HirType::HeapShared(Box::new(HirType::User(class)))));
        assert!(p.is_supported_enum_payload(&HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }));
        assert!(p.is_supported_enum_payload(&HirType::User(tags)));
    }

    /// A static array, a tuple and a struct are refused: releasing one would need
    /// a teardown no lowering emits, so the value would leak rather than free.
    #[test]
    fn test_is_supported_enum_payload_refuses_a_static_array_a_tuple_and_a_struct() {
        let mut p = HirProgram::new();
        let s = p.push_type(struct_def("S", Vec::new()));
        assert!(!p.is_supported_enum_payload(&HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        }));
        assert!(!p.is_supported_enum_payload(&HirType::Tuple(
            axle_hir_core::ty::TupleShape::unlabelled(vec![HirType::I32, HirType::I32])
        )));
        assert!(!p.is_supported_enum_payload(&HirType::User(s)));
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

    /// A struct reached through two fields is listed once, so the handle set a
    /// copy must duplicate is not double counted.
    #[test]
    fn test_structs_laid_out_in_lists_a_struct_reached_twice_once() {
        let mut p = HirProgram::new();
        let inner = p.push_type(struct_def("Inner", vec![field(HirType::I32)]));
        let outer = p.push_type(struct_def(
            "Outer",
            vec![field(HirType::User(inner)), field(HirType::User(inner))],
        ));
        assert_eq!(
            p.structs_laid_out_in(&HirType::User(outer)),
            vec![outer, inner]
        );
    }

    /// A nullable struct and a static array of structs both lay the struct out by
    /// value, so both reach it.
    #[test]
    fn test_structs_laid_out_in_reaches_a_struct_under_nullable_and_a_static_array() {
        let mut p = HirProgram::new();
        let inner = p.push_type(struct_def("Inner", vec![field(HirType::I32)]));
        assert_eq!(
            p.structs_laid_out_in(&nullable(HirType::User(inner))),
            vec![inner]
        );
        let fixed = HirType::Array {
            elem: Box::new(HirType::User(inner)),
            size: ArraySize::Static(2),
        };
        assert_eq!(p.structs_laid_out_in(&fixed), vec![inner]);
    }
}
