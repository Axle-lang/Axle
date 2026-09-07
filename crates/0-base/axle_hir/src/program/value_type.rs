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

use super::{HirProgram, HirTypeDef};
use crate::ids::TypeId;
use crate::ty::HirType;
use std::collections::HashSet;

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
    pub fn is_tag_only_enum(&self, id: TypeId) -> bool {
        matches!(
            self.types.get(id.0 as usize).map(|(_, def)| def),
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
        // A type reached twice on one path is a cycle. A struct cannot
        // contain itself by value (the layout would be unbounded), so
        // this is unreachable in a well-formed program — answering
        // "owns something" rather than recursing keeps a malformed one
        // from hanging the compiler.
        if !visiting.insert(id.0) {
            return false;
        }
        let inert = match self.type_def(id) {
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
            // through so a future type-def variant has to be classified
            // here before it can be called inert.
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
        // A nested value type recurses; a nullable field is inert exactly
        // when its payload is, since the present flag owns nothing.
        // Written as two guards rather than a `match` with a catch-all so
        // the remaining question — does this field own a resource — stays
        // the one enumerated predicate that answers it for every other
        // shape, instead of a wildcard arm here that would silently
        // absorb a future `HirType`.
        if let HirType::User(id) = ty {
            return self.value_type_is_inert(*id, visiting);
        }
        if let HirType::Nullable(inner) = ty {
            return self.field_type_is_inert(inner, visiting);
        }
        !ty.enum_payload_owns_resource()
    }
}
