//! What a callee does with an argument it parks somewhere that outlives the
//! call — the label [`super::store_away`] saturates along its forwarding edges.
//!
//! "The callee keeps it" as a boolean is one bit short of telling these two
//! stores apart:
//!
//! ```axle
//! class Box { pub(file) xs : i64[]; Box(xs : i64[]) { self.xs = xs; } }
//! class Node { pub(file) next : Shared<Node>; Node(n : Shared<Node>) { self.next = n; } }
//! ```
//!
//! `new Box(buf)` takes `buf`: the caller's binding is dead and a read of it
//! reads a buffer the box frees. `new Node(p)` stores the same `Shared` the caller
//! still holds: the store incs the refcount and the caller keeps its reference.
//! As one boolean they coincide, and a consumer that consumes on it rejects every
//! `Shared`-storing constructor.
//!
//! So the fact is a three-rung ladder whose rung comes from the stored value's
//! **type**: what a store does to the reference is what the type says. A `string`
//! cannot answer for itself (see [`Keep::of_stored_type`]), and a **value type**
//! is copied into the slot, whether the copy duplicates a resource being in its
//! definition ([`StoredTypes`]).
//!
//! # Which way the ladder runs
//!
//! `Nothing ⊑ Unfollowed ⊑ Retained ⊑ Sole`. The top rung kills the caller's
//! binding, so a parameter reaching a co-owning and a sole-owning store reads
//! `Sole`. An unreadable store reads `Retained`, never `Sole`: it keeps the value
//! alive while `Sole` would reject a program on an unsupported claim.

use axle_common::OwnershipKind;
use axle_hir_core::ids::{BuiltinId, TypeId};
use axle_hir_core::tables::builtins::builtin_retains_arg;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::BodyKeep;

use axle_hir::program::{HirFunction, HirParameter, HirProgram};

/// The type-definition questions [`Keep::of_stored_type`] cannot answer from
/// the `HirType` alone.
///
/// `HirType::User(id)` spells a class, exception, struct and enum alike, yet a
/// class is parked as the object and a value type copied into the slot. The
/// definition says which, so the rung needs a door onto it: [`HirProgram`] while
/// a body is scanned, the table `OwnershipFacts` captured from it for a later
/// store site.
///
/// An unreached id reads as a value type that owns something, landing on
/// `Retained`: not `Sole` (rejects a valid program), not `Nothing` (lets a caller
/// release what the callee holds).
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
    /// Puts the argument in a value the scan does not follow
    /// ([`super::store_away`]): not proven kept, so every reader of
    /// [`Self::retains`] sees [`Self::Nothing`], and not proven dead either.
    Unfollowed,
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

    /// The rung that wins when a parameter reaches two stores, or a store meets
    /// the declared convention. Written rung by rung: a new rung must decide where
    /// it joins, since the weakest rung is the one answer a join never gives.
    pub(crate) fn join(self, other: Keep) -> Keep {
        match (self, other) {
            (Keep::Sole, _) | (_, Keep::Sole) => Keep::Sole,
            (Keep::Retained, _) | (_, Keep::Retained) => Keep::Retained,
            (Keep::Unfollowed, _) | (_, Keep::Unfollowed) => Keep::Unfollowed,
            (Keep::Nothing, Keep::Nothing) => Keep::Nothing,
        }
    }

    /// The rung a parameter is stated to be kept at, by this build or by the one that
    /// compiled its body.
    pub(crate) fn stated(stamp: BodyKeep) -> Keep {
        match stamp {
            BodyKeep::Nothing => Keep::Nothing,
            BodyKeep::Unfollowed => Keep::Unfollowed,
            BodyKeep::Retained => Keep::Retained,
            BodyKeep::Sole => Keep::Sole,
        }
    }

    /// The rung `function` states for each of its parameters, the weakest where it states
    /// nothing.
    pub(crate) fn stated_by(function: &HirFunction) -> Vec<Keep> {
        let params = function.params.iter();
        params
            .map(|param| param.body_keep.map(Keep::stated).unwrap_or_default())
            .collect()
    }

    /// The rung as the stamp a parameter states, and an export carries to the programs
    /// that receive this body as a declaration.
    pub fn exported(self) -> BodyKeep {
        match self {
            Keep::Nothing => BodyKeep::Nothing,
            Keep::Unfollowed => BodyKeep::Unfollowed,
            Keep::Retained => BodyKeep::Retained,
            Keep::Sole => BodyKeep::Sole,
        }
    }

    /// The ladder read as a boolean, for consumers asking only whether anything is kept.
    pub fn retains(self) -> bool {
        match self {
            Keep::Nothing | Keep::Unfollowed => false,
            Keep::Retained | Keep::Sole => true,
        }
    }

    /// Whether anything says the argument is kept, an unfollowed value included: a caller
    /// that forwards its own parameter here inherits "not proven dead" with the rest.
    pub(crate) fn may_be_kept(self) -> bool {
        match self {
            Keep::Nothing => false,
            Keep::Unfollowed | Keep::Retained | Keep::Sole => true,
        }
    }

    /// The rung a parameter's declaration keeps its argument at.
    ///
    /// `own` transfers a value the callee then holds alone. A strong-refcounted
    /// handle is not that value: `own` on a `Shared<T>` hands over one more
    /// reference (the parking store raises the count) and the caller's handle stays
    /// live, the co-ownership [`Keep::of_stored_type`] reads for a field. As `Sole`
    /// it would refuse a second use as a use-after-move (E0501) and a `Shared<T>`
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
    /// A co-owned value is stored as a reference; a buffer or object as itself. A
    /// scalar, borrow or raw pointer has no ownership to move and lands on
    /// `Nothing` (a copied number or address leaves nothing to release, and a
    /// higher rung would shadow the declared convention).
    ///
    /// A `string` lands on `Retained` though it names heap storage: the type
    /// cannot say whether the store takes possession (a static literal and a fresh
    /// buffer share it). The compiler settles that per **field**: the string-field
    /// scan gives a destructor only when every store writes an owned producer. As
    /// `Sole` it would reject every constructor parking a `string`, the shape of
    /// every exception class. The gap runs one way, a missing diagnostic for an
    /// owned field rather than a wrong one.
    ///
    /// A **value type** is copied into the slot, so the rung is what the copy
    /// holds: owning nothing lands on `Nothing`, owning a resource on `Retained`
    /// (the copy names it too, and a caller releasing it would double-free).
    /// Neither takes the value; `Sole` is what a class lands on, whose slot takes
    /// the pointer.
    pub(crate) fn of_stored_type(ty: &HirType, types: &impl StoredTypes) -> Keep {
        if ty.is_strong_refcounted() || ty.carries_string() {
            return Keep::Retained;
        }
        if ty.names_heap_storage() {
            return Keep::Sole;
        }
        if let HirType::Nullable(inner) = ty {
            // A nullable is the same value plus a sentinel.
            return Keep::of_stored_type(inner, types);
        }
        match ty.sole_owned_class_id() {
            Some(id) if !types.names_value_type(id) => Keep::Sole,
            Some(id) if types.names_inert_value_type(id) => Keep::Nothing,
            Some(_) => Keep::Retained,
            None => Keep::Nothing,
        }
    }

    /// The rung a callee keeps a value of type `ty` at once it put it somewhere that
    /// outlives the call.
    ///
    /// [`Keep::of_stored_type`] answers for what the value owns. A function value owns
    /// nothing a type can show, and still names the environment of the closure it may be:
    /// the maker of that environment must not reclaim it while the callee can call it.
    pub(crate) fn of_parked_value(ty: &HirType, program: &HirProgram) -> Keep {
        match Keep::of_stored_type(ty, program) {
            Keep::Nothing if program.carries_function_value(ty) => Keep::Retained,
            owned => owned,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::ty::ArraySize;

    use axle_hir::program::HirProgram;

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

    /// A function value owns nothing, and the callee that parks one keeps it all the same:
    /// bare, in a tuple, in a struct, or in a struct of a struct.
    #[test]
    fn test_keep_of_parked_value_keeps_a_function_value_in_any_wrapping() {
        let p = analyze_code(
            "struct Named { f : () => i32; n : i32; }
struct Outer { named : Named; }
struct Point { x : i32; y : i32; }
class Holder {
    pub bare : () => i32;
    pub pair : (() => i32, i32);
    pub plain : (i32, i32);
    Holder() { self.bare = one; self.pair = (one, 1); self.plain = (1, 1); }
}
fn one() : i32 { return 1; }
fn guard() : void {}
",
        )
        .expect("the guard program must compile");
        let holder = p.type_def(id_of(&p, "Holder")).declared_fields();
        let [bare, pair, plain] = [0, 1, 2].map(|field| holder[field].ty.clone());
        let named = HirType::User(id_of(&p, "Named"));
        let outer = HirType::User(id_of(&p, "Outer"));
        for carrier in [bare, pair, named, outer] {
            assert_eq!(Keep::of_stored_type(&carrier, &p), Keep::Nothing);
            assert_eq!(Keep::of_parked_value(&carrier, &p), Keep::Retained);
        }
        for number in [plain, HirType::User(id_of(&p, "Point")), HirType::I32] {
            assert_eq!(Keep::of_parked_value(&number, &p), Keep::Nothing);
        }
        let object = HirType::User(id_of(&p, "Holder"));
        assert_eq!(Keep::of_parked_value(&object, &p), Keep::Sole);
    }

    /// What a build proves of a body reaches its importers unchanged. A rung lost on
    /// the way would answer "dead after the call" for an object still alive.
    #[test]
    fn test_exported_every_rung_is_stated_as_itself() {
        for rung in [Keep::Nothing, Keep::Unfollowed, Keep::Retained, Keep::Sole] {
            assert_eq!(Keep::stated(rung.exported()), rung);
        }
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
    fn test_keep_retains_only_what_is_proven_kept() {
        assert!(!Keep::Nothing.retains());
        assert!(!Keep::Unfollowed.retains());
        assert!(!Keep::Nothing.may_be_kept());
        assert!(Keep::Unfollowed.may_be_kept());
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
