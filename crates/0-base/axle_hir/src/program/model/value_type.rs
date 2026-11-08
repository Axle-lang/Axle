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

use crate::ids::TypeId;
use crate::program::{HirProgram, HirTypeDef};
use crate::ty::HirType;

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
            self.types.get(id.0 as usize).map(|(_, def)| def),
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
        matches!(
            self.types.get(id.0 as usize).map(|(_, def)| def),
            Some(HirTypeDef::Struct { .. })
        )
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
    /// Built once and handed to [`crate::nullable::is_tagged`] by a
    /// consumer that cannot reach the program — codegen's type mapper
    /// answers this question on every `map`, long after the type table is
    /// out of reach. The set is the *answer*; the rule stays in one place.
    pub fn tagged_nullable_user_ids(&self) -> HashSet<u32> {
        self.types
            .iter()
            .filter(|(id, _)| self.is_value_type(*id) && !self.stdlib_handle_classes.contains(id))
            .map(|(id, _)| id.0)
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
    /// owning shapes [`HirType::enum_payload_drop`] classifies — a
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

    fn value_type_is_inert(&self, id: TypeId, visiting: &mut HashSet<u32>) -> bool {
        if !self.is_value_type(id) {
            return false;
        }
        // A type reached twice on one path is a cycle, unreachable in a
        // well-formed program (a struct cannot contain itself by value). Answering
        // "owns something" rather than recursing keeps a malformed one from hanging
        // the compiler.
        if !visiting.insert(id.0) {
            return false;
        }
        // A **reservation** has no fields and no variants, so every fold below
        // would answer "owns nothing" by vacuity — the one direction this
        // predicate's own doc calls a double free. Not resolved yet means not
        // known inert.
        let Some(def) = self.resolved_def(id) else {
            visiting.remove(&id.0);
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
        visiting.remove(&id.0);
        inert
    }

    /// One field's verdict: a nested value type recurses, anything that
    /// owns a resource fails, and everything else is a scalar.
    fn field_type_is_inert(&self, ty: &HirType, visiting: &mut HashSet<u32>) -> bool {
        // Written as two guards rather than a `match` with a catch-all, so the
        // remaining question — does this field own a resource — is answered by
        // the one enumerated predicate for every other shape, not absorbed by a
        // wildcard that would swallow a new `HirType` variant.
        if let HirType::User(id) = ty {
            return self.value_type_is_inert(*id, visiting);
        }
        if let HirType::Nullable(inner) = ty {
            return self.field_type_is_inert(inner, visiting);
        }
        !ty.enum_payload_owns_resource()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::program::DeclaredKind;

    /// A reservation carries its **kind** — that is what a lowering-time rule
    /// asks it, and answering "struct" for every declaration made a cast off a
    /// forward-declared `enum` a hard error.
    #[test]
    fn test_reserved_type_reports_its_declared_kind() {
        let mut p = HirProgram::new();
        let e = p.reserve_type(DeclaredKind::Enum, "Btn", Span::dummy());
        let c = p.reserve_type(DeclaredKind::Class, "Box", Span::dummy());
        assert!(matches!(p.types[e.0 as usize].1, HirTypeDef::Enum { .. }));
        assert!(matches!(p.types[c.0 as usize].1, HirTypeDef::Class { .. }));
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
                implements: Vec::new(),
                methods: Vec::new(),
                span: Span::dummy(),
            },
        );
        assert!(p.resolved_def(id).is_some());
        assert!(p.is_tag_only_enum(id), "no variant carries a field");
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
}
