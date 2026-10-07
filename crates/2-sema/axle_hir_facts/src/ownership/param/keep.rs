//! What a callee does with an argument it parks somewhere that outlives the
//! call — the label [`super::store_away`] saturates along its forwarding edges.
//!
//! "The callee keeps it" is a boolean, and a boolean is one bit short of what
//! the two stores below need told apart:
//!
//! ```axle
//! class Box { pub(file) xs : i64[]; constructor(xs : i64[]) { self.xs = xs; } }
//! class Node { pub(file) next : Shared<Node>; constructor(n : Shared<Node>) { self.next = n; } }
//! ```
//!
//! `new Box(buf)` takes `buf`: the caller's binding is dead, and reading it
//! afterwards reads a buffer the box frees. `new Node(p)` stores the same
//! `Shared` the caller still holds — the store incs the refcount and the caller
//! keeps its reference. Read as one boolean the second is indistinguishable from
//! the first, and a consumer that consumes on it rejects every `Shared`-storing
//! constructor there is.
//!
//! So the fact is a three-rung ladder, and the rung comes from the stored
//! value's **type**: what a store does to the reference is what the type says it
//! does, not what the store site looks like. A `string` is the one heap-naming
//! type that cannot answer for itself, and the reason it reads `Retained` is on
//! [`Keep::of_stored_type`].
//!
//! A **value type** is the second thing the type alone cannot settle: a struct
//! or an enum is copied into the slot, so a store of one takes nothing, and
//! whether the copy duplicates a resource is in the definition. That half is
//! [`StoredTypes`].
//!
//! # Which way the ladder runs
//!
//! `Nothing ⊑ Retained ⊑ Sole`. The top rung is the strongest claim about the
//! callee and the one that kills the caller's binding, so a parameter reaching
//! both a co-owning store and a sole-owning one reads `Sole` — one sole store is
//! enough.
//!
//! An unreadable store reads `Retained`, never `Sole`: `Retained` still keeps
//! the value alive, which is the answer the boolean owed, while `Sole` would
//! reject a program on a claim nothing supports.

use axle_common::OwnershipKind;
use axle_hir::builtins::builtin_retains_arg;
use axle_hir::{BuiltinId, HirParameter, HirProgram, HirType, TypeId};

/// The type-definition questions [`Keep::of_stored_type`] cannot answer from
/// the `HirType` alone.
///
/// `HirType::User(id)` spells a class, an exception, a struct and an enum the
/// same way, and a store does not treat them alike: a class is parked as the
/// object itself, a value type is copied into the slot. Which of the two an id
/// names is in the definition, so the rung needs a door onto it — [`HirProgram`]
/// while a body is being scanned, and the table `OwnershipFacts` captured from
/// it when a later pass asks the same question of a store site. One rule, two
/// sources of the same answer.
///
/// An id neither source reaches reads as a value type that owns something,
/// which lands the rung on `Retained`: never `Sole`, because consuming a
/// binding on a claim nothing supports rejects a valid program, and never
/// `Nothing`, because that is the rung that lets a caller release what a callee
/// still holds.
pub(crate) trait StoredTypes {
    /// Whether `id` names a value type — a struct or an enum, copied into the
    /// slot it is stored in.
    fn names_value_type(&self, id: TypeId) -> bool;

    /// Whether `id` names a value type that owns nothing, transitively.
    fn names_inert_value_type(&self, id: TypeId) -> bool;
}

impl StoredTypes for HirProgram {
    fn names_value_type(&self, id: TypeId) -> bool {
        self.is_value_type(id)
    }

    fn names_inert_value_type(&self, id: TypeId) -> bool {
        self.is_inert_value_type(id)
    }
}

/// What a callee does with an argument it parks somewhere that outlives the
/// call.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// Keeps nothing past the call: the argument is read for its duration, and
    /// the caller's binding is untouched.
    #[default]
    Nothing,
    /// Keeps a hold on what the argument names **without taking sole
    /// possession** — a co-owning store (`Shared<T>`), or a store of something
    /// with no ownership to move. The caller's binding stays live.
    Retained,
    /// Keeps the value itself: the store takes sole possession, so the call
    /// consumes the caller's binding.
    Sole,
}

impl Keep {
    /// The rung of a builtin, read off its table row: a row declares only
    /// whether the builtin keeps an argument, and none takes sole possession.
    pub fn of_builtin(id: BuiltinId) -> Keep {
        if builtin_retains_arg(id) {
            Keep::Retained
        } else {
            Keep::Nothing
        }
    }

    /// The rung that wins when one parameter reaches two stores — or when a
    /// store meets the convention the signature declared.
    ///
    /// Written rung by rung rather than with a wildcard: a rung added to the
    /// ladder must decide where it joins, since the weakest rung is the one
    /// answer a join never gives.
    pub(crate) fn join(self, other: Keep) -> Keep {
        match (self, other) {
            (Keep::Sole, _) | (_, Keep::Sole) => Keep::Sole,
            (Keep::Retained, _) | (_, Keep::Retained) => Keep::Retained,
            (Keep::Nothing, Keep::Nothing) => Keep::Nothing,
        }
    }

    /// `true` when anything at all is kept past the call — the ladder read as
    /// the single boolean, for the consumers that only ask whether something is
    /// kept.
    pub fn retains(self) -> bool {
        !matches!(self, Keep::Nothing)
    }

    /// The rung a parameter's declaration keeps its argument at.
    ///
    /// `own` transfers the value: the callee may park it in a long-lived
    /// container, so the caller's binding does not survive the call — for a
    /// value the callee then holds alone. A strong-refcounted handle is not that
    /// value: `own` on a `Shared<T>` hands the callee one more reference, the
    /// store that parks it raises the count, and the caller's handle stays as
    /// live as before — the co-ownership [`Keep::of_stored_type`] reads for the
    /// same value stored in a field. Read as `Sole`, it would refuse a second
    /// use of the caller's handle as a use-after-move (E0501), and a `Shared<T>`
    /// field handed on as a transfer out of `self` (E0765).
    pub(crate) fn declared(p: &HirParameter) -> Keep {
        Keep::of_declaration(p.ownership, &p.ty)
    }

    /// [`Keep::declared`] of a parameter declared `own` over `ty`.
    pub(crate) fn of_declaration(own: OwnershipKind, ty: &HirType) -> Keep {
        match own {
            OwnershipKind::Owned if ty.is_strong_refcounted() => Keep::Retained,
            own => Keep::of_ownership(own),
        }
    }

    /// The rung an ownership keyword alone implies, the type unread.
    pub(crate) fn of_ownership(own: OwnershipKind) -> Keep {
        match own {
            OwnershipKind::Owned => Keep::Sole,
            OwnershipKind::Borrowed | OwnershipKind::Mutable => Keep::Nothing,
        }
    }

    /// The rung a store of a value of type `ty` lands on.
    ///
    /// A co-owned value is stored as a reference; a buffer or an object is
    /// stored as the thing itself. A scalar, a borrow and a raw pointer have no
    /// ownership to move, and land on `Nothing`: the store copies a number or an
    /// address, so the callee holds nothing of the caller's to release, and a
    /// rung above `Nothing` would shadow the declared convention that still has
    /// to answer. `Nothing` narrows the retention set, and here it is the true
    /// answer — there is no block behind a copied `i64` to free.
    ///
    /// A `string` lands on `Retained` though it names heap storage: the
    /// type cannot say whether the store takes possession, because the same
    /// type holds a literal into static storage and a freshly allocated buffer.
    /// The compiler settles it per **field** instead: the string-field ownership
    /// scan gives a field a destructor only when every store writes an owned
    /// producer, and a store from an `own` parameter qualifies (the caller gave
    /// the reference up) while a store from a borrowed one does not — so a
    /// `string` store proves no possession. Reading it as `Sole` rejects every
    /// constructor that parks a `string`, which is the shape every exception
    /// class is built on.
    ///
    /// The gap this leaves runs one way: a `string` field that *is* owned, its
    /// class freeing it in the destructor, stores a value the caller must not
    /// keep, and no rung here reports that. It is a missing diagnostic rather
    /// than a wrong one, which is the side to err on — the alternative rejects
    /// a program that is correct.
    ///
    /// A **value type** is copied into the slot, so what the store does to the
    /// caller's binding is what the copy holds rather than what the store looks
    /// like. A struct owning nothing lands on `Nothing` — the copy duplicates no
    /// resource and the caller's binding is untouched — while one owning a
    /// resource lands on `Retained`, because the slot's copy names that resource
    /// too and a caller that released it would double-free. Neither takes the
    /// value, which is what `Sole` would claim; `Sole` is what a class lands on,
    /// because a class binding is a pointer and the slot takes that pointer.
    pub(crate) fn of_stored_type(ty: &HirType, types: &impl StoredTypes) -> Keep {
        if ty.is_strong_refcounted() || is_string(ty) {
            return Keep::Retained;
        }
        if ty.names_heap_storage() {
            return Keep::Sole;
        }
        if let HirType::Nullable(inner) = ty {
            // A nullable is the same value with a sentinel beside it, so what a
            // store does to it is what it does to the value inside.
            return Keep::of_stored_type(inner, types);
        }
        match ty.sole_owned_class_id() {
            Some(id) if !types.names_value_type(id) => Keep::Sole,
            Some(id) if types.names_inert_value_type(id) => Keep::Nothing,
            Some(_) => Keep::Retained,
            None => Keep::Nothing,
        }
    }
}

/// Whether `ty` is a `string`, read through the nullability that wraps one
/// without changing what the store does to it.
fn is_string(ty: &HirType) -> bool {
    match ty {
        HirType::String => true,
        HirType::Nullable(inner) => is_string(inner),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{ArraySize, HirProgram, TypeId};

    use crate::test_support::analyze_code;

    use super::*;

    /// The value-type half of the rung is a question about the *definition*, so
    /// the guards below ask it of a program the front end lowered rather than
    /// of a hand-built `HirProgram` — a hand-built one proves only that the rule
    /// agrees with the test's model of sema, and the model is what drifts.
    fn program() -> HirProgram {
        analyze_code(
            "struct Point { pub x : i32; pub y : i32; }
struct Buffer { pub data : i64[]; }
class Box { pub(file) n : i64; }

fn guard() : void {}
",
        )
        .expect("the guard program must compile")
    }

    fn id_of(program: &HirProgram, name: &str) -> TypeId {
        program
            .types
            .iter()
            .find(|(_, def)| def.name() == name)
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("no type named {name}"))
    }

    #[test]
    fn test_keep_join_takes_the_strongest_rung() {
        assert_eq!(Keep::Nothing.join(Keep::Nothing), Keep::Nothing);
        assert_eq!(Keep::Nothing.join(Keep::Retained), Keep::Retained);
        assert_eq!(Keep::Nothing.join(Keep::Sole), Keep::Sole);
        assert_eq!(Keep::Retained.join(Keep::Sole), Keep::Sole);
        // Commutative, and idempotent: the engine's ascent rests on both.
        assert_eq!(Keep::Sole.join(Keep::Retained), Keep::Sole);
        assert_eq!(Keep::Retained.join(Keep::Retained), Keep::Retained);
    }

    #[test]
    fn test_keep_retains_is_false_only_for_the_bottom_rung() {
        assert!(!Keep::Nothing.retains());
        assert!(Keep::Retained.retains());
        assert!(Keep::Sole.retains());
    }

    /// A co-owned value is stored as a reference, whatever tier the allocation
    /// sits on: the store incs, so the caller keeps its own.
    #[test]
    fn test_keep_of_stored_type_reads_a_co_owned_value_as_retained() {
        let p = program();
        let shared = HirType::HeapShared(Box::new(HirType::User(id_of(&p, "Box"))));
        assert_eq!(Keep::of_stored_type(&shared, &p), Keep::Retained);
        assert_eq!(
            Keep::of_stored_type(&HirType::Nullable(Box::new(shared)), &p),
            Keep::Retained
        );
    }

    /// A buffer and a class are stored as the thing itself: the store moves the
    /// value and the caller's binding is dead.
    #[test]
    fn test_keep_of_stored_type_reads_a_sole_owned_value_as_sole() {
        let p = program();
        let buffer = HirType::Array {
            elem: Box::new(HirType::I8),
            size: ArraySize::Dynamic,
        };
        assert_eq!(Keep::of_stored_type(&buffer, &p), Keep::Sole);
        assert_eq!(
            Keep::of_stored_type(&HirType::User(id_of(&p, "Box")), &p),
            Keep::Sole
        );
        assert_eq!(
            Keep::of_stored_type(
                &HirType::HeapOwned(Box::new(HirType::User(id_of(&p, "Box")))),
                &p
            ),
            Keep::Sole
        );
    }

    /// A struct owning nothing is **copied** into the slot: the copy duplicates
    /// no resource, so the caller's binding is untouched and a rung above
    /// `Nothing` would consume a binding the store never took. Read as `Sole`
    /// this rejects every function that takes a `Point`, which is what a
    /// `User(id)` meaning "class" everywhere made it do.
    #[test]
    fn test_keep_of_stored_type_reads_a_value_type_owning_nothing_as_nothing() {
        let p = program();
        assert_eq!(
            Keep::of_stored_type(&HirType::User(id_of(&p, "Point")), &p),
            Keep::Nothing
        );
        assert_eq!(
            Keep::of_stored_type(
                &HirType::Nullable(Box::new(HirType::User(id_of(&p, "Point")))),
                &p
            ),
            Keep::Nothing
        );
    }

    /// A struct that owns a resource is copied too, and its copy names that
    /// resource: `Nothing` would let the caller release what the slot still
    /// holds. `Retained` keeps the value alive without claiming a transfer the
    /// copy did not make — only a declared `own` raises the rung to `Sole`.
    #[test]
    fn test_keep_of_stored_type_reads_a_value_type_owning_a_resource_as_retained() {
        let p = program();
        assert_eq!(
            Keep::of_stored_type(&HirType::User(id_of(&p, "Buffer")), &p),
            Keep::Retained
        );
    }

    /// A `string` names heap storage and still reads `Retained`: the type holds
    /// a literal into static storage as readily as a fresh buffer, so a store of
    /// one proves no possession. The field-level analysis is what decides, and a
    /// `string` field written from a borrowed parameter stays borrowed.
    #[test]
    fn test_keep_of_stored_type_reads_a_string_as_retained() {
        let p = program();
        assert_eq!(Keep::of_stored_type(&HirType::String, &p), Keep::Retained);
        assert_eq!(
            Keep::of_stored_type(&HirType::Nullable(Box::new(HirType::String)), &p),
            Keep::Retained
        );
    }

    /// A scalar, a borrow and a raw pointer have no ownership to move: the
    /// store copies a number or an address and the caller's binding is
    /// untouched. All three read `Nothing`, so the declared convention still
    /// answers — a rung above the bottom would shadow it.
    #[test]
    fn test_keep_of_stored_type_reads_an_ownership_free_value_as_nothing() {
        let p = program();
        assert_eq!(Keep::of_stored_type(&HirType::I64, &p), Keep::Nothing);
        assert_eq!(
            Keep::of_stored_type(&HirType::Borrow(Box::new(HirType::I64)), &p),
            Keep::Nothing
        );
        assert_eq!(Keep::of_stored_type(&HirType::Ptr(None), &p), Keep::Nothing);
    }
}
