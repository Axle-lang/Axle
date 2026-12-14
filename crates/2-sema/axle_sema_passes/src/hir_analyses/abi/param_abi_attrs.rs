//! Stamp the per-type / structural three of `HirParameter.abi_attrs` —
//! `nonnull`, `noundef`, `noalias`. [`super::param_ref_attrs`] stamps the
//! body-walk three. [`ParamAbiAttrs`] is the single ABI-attribute surface a
//! parameter carries; codegen reads the booleans and applies the matching LLVM
//! attribute rather than re-inspecting `HirType`.
//!
//! - `nonnull` — the pointer types Axle's ownership rules guarantee non-null;
//!   a `HeapShared<T>` also needs its call-site proof
//!   (`HirParameter::nullability`), since a zeroed slot hands one out as null.
//! - `noundef` — universal: Axle parameters are always fully initialised by
//!   the caller (no `mem::uninitialized` surface).
//! - `noalias` — OR-ed from the explicit `@noalias` annotation and the
//!   **structural** rule, which needs BOTH that the parameter is the function's
//!   lone pointer parameter (no sibling to alias) AND that it is a provably
//!   unique owner of what it reaches ([`param_is_unique_owner`]).
//!
//!   Neither
//!   suffices alone: an aliasable pointer (`Shared` / `Weak` / `ArenaRef` /
//!   `Ptr` / `Borrow`, or a `Nullable` of one) reaches an object still
//!   reachable through a global, a return value or another live reference, and
//!   Axle does not reject mutable aliasing (`let b = a; f(a, b)` hands two
//!   parameters one buffer).
//!
//!   `noalias` is the most miscompile-prone attribute
//!   LLVM has, so such a pointer earns it from an explicit annotation alone —
//!   a recovery a per-call-site aliasing analysis could make for the non-aliased
//!   majority, deliberately not attempted here.
//!
//!   The one pointer granted it on its passing alone is a struct handed over as
//!   `ParamPassing::ByReadOnlyAddress`: its address is a copy made for the call.
//!
//! The lone-pointer count is computable in this pass because it has the whole
//! function in hand. It is taken over [`param_carries_pointer`], not
//! [`param_lowers_to_pointer`]: an aggregate passed **by value** (a tuple, a
//! `{ ptr code, ptr env }` function value, a struct or enum with a pointer in
//! one of its fields) is not itself an LLVM pointer yet carries one into memory
//! the callee reaches, so it is a sibling the rule must see.
//!
//! A native binding stamps its claims only when it speaks for its symbol alone
//! — no other native links it and the runtime catalogue (`abi::runtime_fn`,
//! which declares its own rows) does not own it
//! ([`bindings_speaking_for_their_symbol`]).
//!
//! Its claims are read off its **Axle** types but land on the symbol's single C
//! declaration: `cstr::strlen(string)` and `mem::libc_strlen(ptr)` both call
//! `@strlen`, and a `noundef` the first earns is a promise about every call the
//! second makes.

use std::collections::{HashMap, HashSet};

use axle_common::abi::runtime_fn::def_for_symbol;
use axle_common::OwnershipKind;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::{nullable, HirType};
use axle_hir_core::verdict::{ParamAbiAttrs, ParamPassing, PointerNullability};

use axle_hir::program::{HirProgram, HirTypeDef};

use axle_sema_decisions::{record, recording, Blocker, Decision, Outcome, Subject};

/// Stamp `abi_attrs` on every parameter of every function in
/// `program`. `nonnull` / `noundef` are type-derived (`nonnull` on a
/// `Shared<T>` also reads the parameter's nullability proof); `noalias`
/// combines the source `@noalias` annotation with the structural
/// lone-pointer rule (see the module doc).
pub(crate) fn run(program: &mut HirProgram) {
    let ids = AbiTypeIds::of(program);
    let speaking = bindings_speaking_for_their_symbol(program);

    for f in program.functions.iter_mut() {
        if f.is_native && !speaking.contains(&f.id) {
            for p in f.params.iter_mut() {
                p.set_abi_attrs(ParamAbiAttrs::default());
            }
            continue;
        }

        let pointer_params = f
            .params
            .iter()
            .filter(|p| p.passing == ParamPassing::ByAddress || param_carries_pointer(&p.ty, &ids))
            .count();
        let fid = f.id;
        let fname = f.name.clone();

        for p in f.params.iter_mut() {
            let annotated = p.abi_attrs.noalias;

            // The structural rule needs BOTH: the parameter is the lone pointer of
            // its function (no sibling to alias) AND a provably *unique* owner —
            // a lone *aliasable* pointer stays reachable through a global.
            let structural = pointer_params == 1 && param_is_unique_owner(&p.ty, p.ownership);
            noalias_verdict(&fname, fid, p, annotated, structural, pointer_params, &ids);

            // The address of a read-only struct is the caller's copy for this one
            // call: no sibling, no global and no later caller can hold it, so
            // the grant needs none of the premises a shared pointer must show.
            let private_copy = p.passing == ParamPassing::ByReadOnlyAddress;
            let derived = derive(
                &p.ty,
                p.nullability,
                annotated || structural || private_copy,
            );
            p.set_abi_attrs(derived);
        }
    }
}

/// The native bindings whose parameter claims may describe their symbol's one
/// declaration: the sole native linking an uncatalogued symbol.
fn bindings_speaking_for_their_symbol(program: &HirProgram) -> HashSet<FunctionId> {
    let mut by_symbol: HashMap<&str, Vec<FunctionId>> = HashMap::new();
    for f in program.functions.iter().filter(|f| f.is_native) {
        by_symbol.entry(f.linked_symbol()).or_default().push(f.id);
    }
    by_symbol
        .into_iter()
        .filter(|(symbol, bindings)| bindings.len() == 1 && def_for_symbol(symbol).is_none())
        .flat_map(|(_, bindings)| bindings)
        .collect()
}

/// File one parameter's `noalias` verdict.
///
/// Only **pointer** parameters are filed: a by-value scalar has no pointee for
/// the attribute to be about, so posing the question of it would bury the
/// answer for the parameters that did ask.
fn noalias_verdict(
    fname: &str,
    fid: axle_hir_core::ids::FunctionId,
    p: &axle_hir::program::HirParameter,
    annotated: bool,
    structural: bool,
    pointer_params: usize,
    ids: &AbiTypeIds,
) {
    if !recording() || !param_carries_pointer(&p.ty, ids) {
        return;
    }

    // The premises in the order they are *needed*, so the answer names the first
    // thing that would have to change. Ownership before neighbourhood: a borrowed
    // pointer would not be announced even as its function's only one, and telling
    // its author to remove a sibling would not help.
    let unique_owner = param_is_unique_owner(&p.ty, p.ownership);
    let (outcome, detail) = if annotated {
        (
            Outcome::Applied(Reason::LonePointerUniqueOwner),
            "declared `@noalias` at the source".to_string(),
        )
    } else if !unique_owner {
        (
            Outcome::Declined(Blocker::AliasablePointee),
            "not an `own` pointer, so the caller may still reach what it points at".to_string(),
        )
    } else if pointer_params > 1 {
        (
            Outcome::Declined(Blocker::SiblingPointerParameter),
            format!(
                "owns what it reaches, but {pointer_params} pointer parameters could name the same memory"
            ),
        )
    } else {
        debug_assert!(structural, "a lone unique owner is the structural grant");
        (
            Outcome::Applied(Reason::LonePointerUniqueOwner),
            "the function's only pointer, and a unique owner of what it reaches".to_string(),
        )
    };

    let (fname, pname) = (fname.to_string(), p.name.clone());
    record(move || Decision {
        pass: "param_abi_attrs",
        function: Some(fid),
        node: None,
        subject: Subject::ParameterAbi,
        outcome,
        detail: format!("`{fname}` parameter `{pname}`: {detail}"),
    });
}

/// The id sets the ABI classification reads, resolved once per program.
///
/// They travel together through every predicate below — a type's ABI
/// shape is not decided by the type alone, and each set answers one part
/// of that: which `User` ids are reference types, which are stdlib
/// handles (an `i64`, not a pointer), and which a `T | null` has to carry
/// as the tagged pair. Grouped so a fourth question does not become a
/// fourth positional argument, and so no caller can pass them in the
/// wrong order.
pub(crate) struct AbiTypeIds {
    /// `User` ids whose definition is a reference type at a parameter
    /// boundary ([`axle_hir::program::HirTypeDef::param_abi_is_pointer`]) — a class, an
    /// exception or a trait — minus the handle classes, whose runtime value is
    /// an `i64`.
    pub(crate) class_ptr: HashSet<TypeId>,
    /// `User` ids whose runtime value is an opaque `i64` handle.
    pub(crate) handle: HashSet<TypeId>,
    /// `User` ids a `T | null` carries as `{ present, value }` — see
    /// [`axle_hir_core::ty::nullable::is_tagged`].
    pub(crate) tagged_nullable: HashSet<u32>,
    /// `User` ids of value types (a struct, an enum, an alias) with a pointer
    /// inside, which a by-value parameter hands to the callee as a sibling of
    /// its other pointers. See [`param_carries_pointer`].
    pub(crate) value_carrying_pointer: HashSet<TypeId>,
}

impl AbiTypeIds {
    /// Resolve every set from `program`.
    pub(crate) fn of(program: &HirProgram) -> Self {
        let handle = program.stdlib_handle_classes.clone();
        let mut ids = Self {
            class_ptr: pointer_class_ids(program, &handle),
            handle,
            tagged_nullable: program.tagged_nullable_user_ids(),
            value_carrying_pointer: HashSet::new(),
        };
        ids.settle_value_types_carrying_pointer(program);
        ids
    }

    /// Fill [`Self::value_carrying_pointer`] to a fixpoint: a value type nested
    /// inside another carries its pointer outward, so one round is not enough.
    ///
    /// Each round only adds ids, and the set is bounded by the type table, so
    /// the loop ends.
    fn settle_value_types_carrying_pointer(&mut self, program: &HirProgram) {
        loop {
            let mut grew = false;
            for (id, def) in &program.types {
                if self.value_carrying_pointer.contains(id) {
                    continue;
                }
                let carries = match def {
                    HirTypeDef::Struct { fields, .. } => {
                        fields.iter().any(|f| param_carries_pointer(&f.ty, self))
                    }
                    HirTypeDef::Enum { variants, .. } => variants
                        .iter()
                        .flat_map(|v| &v.fields)
                        .any(|ty| param_carries_pointer(ty, self)),
                    HirTypeDef::Alias { target, .. } => param_carries_pointer(target, self),
                    HirTypeDef::Class { .. }
                    | HirTypeDef::Exception { .. }
                    | HirTypeDef::Trait { .. } => false,
                };
                if carries {
                    self.value_carrying_pointer.insert(*id);
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
    }
}

/// The `User` ids that cross the parameter boundary by address: every
/// definition [`axle_hir::program::HirTypeDef::param_abi_is_pointer`] answers `true`
/// for — a class, an exception or a trait — minus the stdlib handle classes,
/// whose runtime value is an `i64` rather than an address.
///
/// The verdict is read, never re-derived. A local `Class | Exception` list is
/// a second classification: it under-counts a trait's pointer, and
/// [`param_carries_pointer`] turns an under-count into `noalias` on a pointer
/// that has a live sibling. Reading the door keeps this one in step with
/// codegen and with the definition it belongs to.
fn pointer_class_ids(program: &HirProgram, handle_ids: &HashSet<TypeId>) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .filter_map(|(id, def)| {
            (def.param_abi_is_pointer() && !handle_ids.contains(id)).then_some(*id)
        })
        .collect()
}

/// `true` when a parameter of type `ty` lowers to an LLVM **pointer** at the
/// ABI boundary — the mirror of codegen's `param_abi_type` / `map`.
///
/// This predicate *grants*: `param_ref_attrs` stamps `readonly` /
/// `writeonly` / `nocapture` off it, and those attributes describe memory
/// reached through a pointer. Claiming a by-value aggregate is a pointer
/// puts a pointee-relative attribute on a slot that has no pointee; missing
/// a real pointer only forgoes the attribute. So the answer here is exact,
/// never rounded up — the rounded-up form is [`param_carries_pointer`].
///
/// Enumerated (no `_`) because the two callers pull in opposite directions:
/// a new `HirType` silently classified either way is a wrong LLVM attribute
/// on one side or a lost `noalias` guard on the other.
pub(crate) fn param_lowers_to_pointer(ty: &HirType, ids: &AbiTypeIds) -> bool {
    match ty {
        HirType::String | HirType::Ptr(_) | HirType::Array { .. } => true,

        // `HeapWeak` is absent from codegen's handle-folding arm: a weak view
        // of a stdlib handle class stays an opaque pointer where the owning
        // wrappers fold to `i64`.
        HirType::HeapWeak(_) => true,
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) | HirType::Borrow(inner) => {
            !wraps_handle_class(inner, &ids.handle)
        }

        // A `T | null` carried as the tagged `{ i1 present, T value }` struct
        // is not a pointer. The rule is `axle_hir_core::ty::nullable::is_tagged`, the
        // same one codegen picks the LLVM type with — an attribute on a slot
        // the emitter did not emit is a wrong attribute, not a missing one.
        HirType::Nullable(inner) => {
            !nullable::is_tagged(inner, &ids.tagged_nullable)
                && !wraps_handle_class(inner, &ids.handle)
        }
        HirType::ArenaRef(inner, _) => !wraps_handle_class(inner, &ids.handle),
        HirType::User(id) | HirType::TraitObject { trait_id: id, .. } => ids.class_ptr.contains(id),

        // Passed by value. A function value is the fat `{ ptr code, ptr env }`
        // struct — it *carries* pointers without being one, which is what
        // [`param_carries_pointer`] exists to say.
        HirType::Function(_)
        | HirType::Tuple(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::Future(_)
        | HirType::Bounded { .. }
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
        | HirType::TypeParam(_)
        | HirType::Error => false,
    }
}

/// `true` when a parameter **slot** can carry a pointer into memory the callee
/// reaches — it lowers to an LLVM pointer, or it is an aggregate passed by
/// value with a pointer inside it.
///
/// The over-approximating twin of [`param_lowers_to_pointer`], and the
/// direction is the reason both exist. This one feeds the `pointer_params`
/// count that decides the *lone pointer* precondition of the structural
/// `noalias`: **under**-counting hands `noalias` to a pointer that has a
/// sibling it can alias — a miscompile — while **over**-counting only
/// withholds an optimisation. `param_lowers_to_pointer` grants attributes and
/// so runs the other way.
///
/// A `TypeParam` (a template body's parameter, standing for whatever an
/// instantiation substitutes) and an `Error` type are counted: neither is
/// known not to be a pointer.
pub(crate) fn param_carries_pointer(ty: &HirType, ids: &AbiTypeIds) -> bool {
    match ty {
        HirType::Tuple(fields) => fields.iter().any(|f| param_carries_pointer(f, ids)),
        HirType::Range(elem) => param_carries_pointer(elem, ids),
        // The fat function value's `env` pointer reaches the captured memory.
        HirType::Function(_) | HirType::TypeParam(_) | HirType::Error => true,
        HirType::String
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Nullable(_)
        | HirType::ArenaRef(..)
        | HirType::TraitObject { .. } => param_lowers_to_pointer(ty, ids),
        // A reference type is a pointer; a value type passed by value is a
        // sibling when one of its fields reaches memory.
        HirType::User(id) => {
            param_lowers_to_pointer(ty, ids) || ids.value_carrying_pointer.contains(id)
        }
        // Scalars, SIMD lanes (scalar-only by construction) and the `i64`
        // concurrency handles hold no address LLVM can alias through.
        HirType::Vec { .. }
        | HirType::Future(_)
        | HirType::Bounded { .. }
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
        | HirType::Unit => false,
    }
}

/// `true` when a parameter is a **provably unique** owner of the memory its
/// pointer reaches — the only sound basis for the structural `noalias`.
///
/// A moved-in `HeapOwned<T>` is unique: escape analysis leaves no live sibling
/// reference and a heap object is never interned into a global. Every other
/// pointer shape (shared, weak, borrowed, raw, arena, a `Nullable` of any of
/// them) and a by-value `String` / `Array` (an interned literal, a co-owned
/// buffer) may be reached another way, so only an explicit `@noalias` grants it.
///
/// Withholding is the safe direction: a missing `noalias` forgoes an
/// optimisation, a false one lets LLVM reorder or drop a load on an aliased
/// pointer.
fn param_is_unique_owner(ty: &HirType, ownership: OwnershipKind) -> bool {
    matches!(ownership, OwnershipKind::Owned) && matches!(ty, HirType::HeapOwned(_))
}

/// `true` when `inner` is a `User(id)` of a stdlib **handle** class —
/// the one shape codegen folds the surrounding `Heap* / Borrow /
/// ArenaRef / Nullable` wrapper to `i64` instead of an opaque pointer.
/// Any other `inner` keeps the wrapper a pointer slot.
fn wraps_handle_class(inner: &HirType, handle_ids: &HashSet<TypeId>) -> bool {
    matches!(inner, HirType::User(id) if handle_ids.contains(id))
}

/// Per-type rule for `nonnull` / `noundef`, with the already-decided
/// `noalias` threaded through. `nullability` is the parameter's call-site
/// proof, which a `Shared<T>` needs before it is declared `nonnull`
/// ([`PointerNullability::admits_nonnull_attr`]).
///
/// Pulled out as a `pub(in crate::hir_analyses)` fn so unit tests can inspect a
/// single type without rebuilding a `HirProgram`.
pub(in crate::hir_analyses) fn derive(
    ty: &HirType,
    nullability: PointerNullability,
    noalias: bool,
) -> ParamAbiAttrs {
    ParamAbiAttrs {
        nonnull: nullability.admits_nonnull_attr(ty),
        // Axle guarantees every parameter is initialised at the
        // call site — `noundef` is safe across the board.
        noundef: true,
        noalias,
        // `readonly` / `nocapture` are decided by the later
        // `param_ref_attrs` analysis; leave them at their `false`
        // default here so this pass does not clobber that stamp.
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{ArenaId, ParamId, TypeId};
    use axle_hir_core::ty::{FnAbi, HirType};

    use super::*;

    #[test]
    fn nonnull_for_owning_pointers() {
        for ty in [
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::Borrow(Box::new(HirType::I32)),
            HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
        ] {
            let attrs = derive(&ty, PointerNullability::MaybeNull, false);
            assert!(attrs.nonnull, "nonnull must hold for {:?}", ty);
            assert!(attrs.noundef);
        }
    }

    /// A zeroed `new Shared<T>[n]` slot hands out a null `Shared<T>`, so
    /// only the call-site proof earns it `nonnull`.
    #[test]
    fn test_derive_shared_pointer_is_nonnull_only_when_proven() {
        let ty = HirType::HeapShared(Box::new(HirType::I32));
        assert!(!derive(&ty, PointerNullability::MaybeNull, false).nonnull);
        assert!(derive(&ty, PointerNullability::NonNull, false).nonnull);
    }

    #[test]
    fn nullable_pointer_drops_nonnull() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        let attrs = derive(&ty, PointerNullability::MaybeNull, false);
        assert!(!attrs.nonnull);
        assert!(attrs.noundef);
    }

    #[test]
    fn primitives_are_noundef_but_not_nonnull() {
        for ty in [HirType::I32, HirType::Bool, HirType::String] {
            let attrs = derive(&ty, PointerNullability::MaybeNull, false);
            assert!(!attrs.nonnull);
            assert!(attrs.noundef);
        }
    }

    #[test]
    fn noalias_annotation_is_threaded_through() {
        // `noalias` is decided by `run`; `derive` only carries it.
        assert!(derive(&HirType::I32, PointerNullability::MaybeNull, true).noalias);
        assert!(!derive(&HirType::I32, PointerNullability::MaybeNull, false).noalias);
    }

    #[test]
    fn user_class_value_is_not_nonnull() {
        // Bare `User(id)` is the i64-handle form for stdlib classes
        // — not a pointer at the LLVM level. `nonnull` doesn't apply.
        let ty = HirType::User(TypeId::new(0));
        assert!(!derive(&ty, PointerNullability::MaybeNull, false).nonnull);
    }

    fn class_set(ids: &[u32]) -> HashSet<TypeId> {
        ids.iter().map(|&i| TypeId::new(i)).collect()
    }

    /// Class 7 is a reference type, class 9 a stdlib handle, and no value
    /// type needs the tagged nullable form — the shape the pointer
    /// predicate is exercised against below.
    fn abi_ids(classes: &[u32], handles: &[u32]) -> AbiTypeIds {
        AbiTypeIds {
            class_ptr: class_set(classes),
            handle: class_set(handles),
            tagged_nullable: HashSet::new(),
            value_carrying_pointer: HashSet::new(),
        }
    }

    #[test]
    fn pointer_predicate_covers_abi_pointer_shapes() {
        let ids = abi_ids(&[7], &[9]);
        for ty in [
            HirType::String,
            HirType::Ptr(None),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::Borrow(Box::new(HirType::I32)),
            HirType::User(TypeId::new(7)),
        ] {
            assert!(
                param_lowers_to_pointer(&ty, &ids),
                "{:?} must be a pointer slot",
                ty
            );
        }
        for ty in [HirType::I32, HirType::Bool, HirType::F64] {
            assert!(
                !param_lowers_to_pointer(&ty, &ids),
                "{:?} must not be a pointer slot",
                ty
            );
        }
        // A wrapper around a stdlib handle class folds to `i64` — not a
        // pointer slot; the same wrapper around a heap struct stays one.
        assert!(!param_lowers_to_pointer(
            &HirType::HeapOwned(Box::new(HirType::User(TypeId::new(9)))),
            &ids,
        ));
        assert!(param_lowers_to_pointer(
            &HirType::HeapOwned(Box::new(HirType::User(TypeId::new(7)))),
            &ids,
        ));
    }

    /// A lone `own<T>` pointer parameter is provably unique → the
    /// structural `noalias` fires.
    #[test]
    fn lone_owned_pointer_param_gets_noalias() {
        let p = own_ptr_param(0);
        let attrs = stamp_one_function(vec![p]);
        assert!(
            attrs[0].noalias,
            "lone own pointer must get structural noalias"
        );
    }

    /// Two pointer parameters could be handed aliasing arguments by the
    /// caller, so neither `own` pointer is stamped `noalias`.
    #[test]
    fn two_owned_pointer_params_get_no_structural_noalias() {
        let attrs = stamp_one_function(vec![own_ptr_param(0), own_ptr_param(1)]);
        assert!(
            !attrs[0].noalias && !attrs[1].noalias,
            "two pointer params must not get structural noalias (could alias)"
        );
    }

    /// An explicit `@noalias` is preserved even when the structural
    /// rule withholds (two pointer params): the author opted in.
    #[test]
    fn annotated_noalias_survives_multi_pointer_function() {
        let mut a = own_ptr_param(0);
        a.abi_attrs.noalias = true;
        let attrs = stamp_one_function(vec![a, own_ptr_param(1)]);
        assert!(attrs[0].noalias, "explicit @noalias must be preserved");
        assert!(!attrs[1].noalias, "the un-annotated sibling stays plain");
    }

    /// A lone pointer parameter passed by *borrow* (not `own`) gets no
    /// structural `noalias` — the rule is gated on ownership transfer.
    #[test]
    fn lone_borrowed_pointer_param_gets_no_structural_noalias() {
        let mut p = own_ptr_param(0);
        p.ownership = OwnershipKind::Borrowed;
        let attrs = stamp_one_function(vec![p]);
        assert!(!attrs[0].noalias);
    }

    /// A lone `own s: Shared<T>` is aliasable — the same shared block is
    /// reachable through a global / return / another live reference — so it
    /// must NOT receive the structural `noalias`, even though it is the
    /// function's only pointer parameter. Stamping it would let LLVM reorder
    /// or drop a load against the aliasing access: a miscompile.
    #[test]
    fn lone_shared_owned_pointer_param_gets_no_structural_noalias() {
        let p = axle_hir::program::HirParameter {
            id: ParamId::new(0),
            ownership: OwnershipKind::Owned,
            ty: HirType::HeapShared(Box::new(HirType::I32)),
            ..Default::default()
        };
        let attrs = stamp_one_function(vec![p]);
        assert!(
            !attrs[0].noalias,
            "a lone Shared owner is aliasable and must not get structural noalias"
        );
    }

    /// The same for the other aliasable owned shapes (`Weak` / `ArenaRef` /
    /// raw `Ptr`) and a `Nullable` of a shared pointer: each is reachable
    /// through a second reference, so none earns the structural `noalias`.
    #[test]
    fn lone_aliasable_owned_pointer_params_get_no_structural_noalias() {
        for ty in [
            HirType::HeapWeak(Box::new(HirType::I32)),
            HirType::ArenaRef(Box::new(HirType::I32), axle_hir_core::ids::ArenaId::new(0)),
            HirType::Ptr(Some(Box::new(HirType::I32))),
            HirType::Nullable(Box::new(HirType::HeapShared(Box::new(HirType::I32)))),
        ] {
            let p = axle_hir::program::HirParameter {
                id: ParamId::new(0),
                ownership: OwnershipKind::Owned,
                ty: ty.clone(),
                ..Default::default()
            };
            let attrs = stamp_one_function(vec![p]);
            assert!(
                !attrs[0].noalias,
                "an aliasable owned pointer ({:?}) must not get structural noalias",
                ty
            );
        }
    }

    /// A by-value tuple holding an `own` pointer is not an LLVM pointer slot,
    /// but it hands the callee a second address into heap memory. Counting it
    /// is what keeps the `own` sibling from being told it is alone.
    #[test]
    fn test_param_carries_pointer_tuple_of_pointers_counts() {
        let ids = abi_ids(&[], &[]);
        let tuple =
            HirType::Tuple(vec![HirType::I32, HirType::HeapOwned(Box::new(HirType::I32))].into());
        assert!(!param_lowers_to_pointer(&tuple, &ids));
        assert!(param_carries_pointer(&tuple, &ids));
        // A tuple of scalars carries nothing.
        let scalars = HirType::Tuple(vec![HirType::I32, HirType::Bool].into());
        assert!(!param_carries_pointer(&scalars, &ids));
    }

    /// A function value is the fat `{ ptr code, ptr env }` struct: not a
    /// pointer slot (so no pointee attribute), but a pointer carrier (so it
    /// blocks the lone-pointer rule).
    #[test]
    fn test_param_function_value_carries_but_is_not_a_pointer() {
        let ids = abi_ids(&[], &[]);
        let f = HirType::Function(axle_hir_core::ty::FunctionSig {
            params: vec![HirType::I32],
            return_type: Box::new(HirType::Unit),
            is_async: false,
            is_variadic: false,
            abi: FnAbi::Axle,
        });
        assert!(!param_lowers_to_pointer(&f, &ids));
        assert!(param_carries_pointer(&f, &ids));
    }

    /// `T | null` over a value primitive is the tagged `{ i1, T }` struct —
    /// no pointee, so no pointee-relative attribute and nothing to alias.
    #[test]
    fn test_param_lowers_to_pointer_tagged_nullable_is_not_a_pointer_slot() {
        let ids = abi_ids(&[], &[]);
        for inner in [HirType::I32, HirType::Bool, HirType::Char, HirType::F64] {
            let ty = HirType::Nullable(Box::new(inner.clone()));
            assert!(
                !param_lowers_to_pointer(&ty, &ids),
                "{:?} is a tagged nullable, not a pointer",
                ty
            );
            assert!(!param_carries_pointer(&ty, &ids));
        }
        // A nullable pointer keeps the null pointer as its sentinel.
        assert!(param_lowers_to_pointer(
            &HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32)))),
            &ids,
        ));
    }

    /// A weak view of a stdlib handle class stays an opaque pointer where the
    /// owning wrappers fold to `i64` — the asymmetry codegen's type mapper has.
    #[test]
    fn test_param_lowers_to_pointer_weak_of_handle_class_is_a_pointer_slot() {
        let ids = abi_ids(&[7], &[9]);
        assert!(param_lowers_to_pointer(
            &HirType::HeapWeak(Box::new(HirType::User(TypeId::new(9)))),
            &ids,
        ));
    }

    /// The miscompile the count guards: the tuple parameter hands the callee a
    /// second heap address, so the lone `own` pointer is not alone and must not
    /// be stamped `noalias`.
    #[test]
    fn test_stamp_pointer_carrying_tuple_sibling_withholds_noalias() {
        let mut t = own_ptr_param(1);
        t.ty = HirType::Tuple(vec![HirType::HeapOwned(Box::new(HirType::I32))].into());
        let attrs = stamp_one_function(vec![own_ptr_param(0), t]);
        assert!(
            !attrs[0].noalias,
            "a by-value tuple of pointers is a sibling the own pointer can alias"
        );
    }

    /// The mirror: a tagged-nullable sibling holds no address at all, so the
    /// lone `own` pointer really is alone and keeps its `noalias`.
    #[test]
    fn test_stamp_tagged_nullable_sibling_keeps_noalias() {
        let mut n = own_ptr_param(1);
        n.ty = HirType::Nullable(Box::new(HirType::I32));
        let attrs = stamp_one_function(vec![own_ptr_param(0), n]);
        assert!(attrs[0].noalias);
    }

    /// A trait parameter is a pointer at the ABI boundary — the classification
    /// is the one door, [`axle_hir::program::HirTypeDef::param_abi_is_pointer`], read by
    /// [`pointer_class_ids`], not a local `Class | Exception` list. A lone `own`
    /// pointer beside a trait pointer therefore has a sibling it can alias, and
    /// the structural `noalias` is withheld. Under-counting the trait is what
    /// would grant it: `noalias` on a pointer with a live sibling is the
    /// miscompile the count guards.
    #[test]
    fn test_stamp_trait_pointer_sibling_withholds_noalias() {
        let mut program = HirProgram::default();
        let trait_id = program.push_type(axle_hir::program::HirTypeDef::reserved(
            axle_hir::program::DeclaredKind::Trait,
            "Reader",
            axle_diagnostics::Span::dummy(),
        ));
        let mut trait_param = own_ptr_param(1);
        trait_param.ty = HirType::User(trait_id);
        program.functions.push(axle_hir::program::HirFunction {
            params: vec![own_ptr_param(0), trait_param],
            ..Default::default()
        });
        run(&mut program);
        // The classification reads the door: a trait id joins the pointer set.
        assert!(
            AbiTypeIds::of(&program).class_ptr.contains(&trait_id),
            "a trait definition answers `param_abi_is_pointer`, so its id is a pointer"
        );
        let params = &program.functions[0].params;
        assert!(
            param_carries_pointer(&params[1].ty, &AbiTypeIds::of(&program)),
            "a trait parameter carries a pointer"
        );
        assert!(
            !params[0].abi_attrs.noalias,
            "the trait parameter is a pointer sibling, so the own pointer is not alone"
        );
    }

    fn own_ptr_param(id: u32) -> axle_hir::program::HirParameter {
        axle_hir::program::HirParameter {
            id: ParamId::new(id),
            ownership: OwnershipKind::Owned,
            ty: HirType::HeapOwned(Box::new(HirType::I32)),
            ..Default::default()
        }
    }

    fn stamp_one_function(params: Vec<axle_hir::program::HirParameter>) -> Vec<ParamAbiAttrs> {
        let mut program = HirProgram::default();
        let f = axle_hir::program::HirFunction {
            params,
            ..Default::default()
        };
        program.functions.push(f);
        run(&mut program);
        program.functions[0]
            .params
            .iter()
            .map(|p| p.abi_attrs)
            .collect()
    }

    // ── what a reader is told ───────────────────────────────────────────────
    //
    // `Subject::ParameterAbi` shipped with no producer: asking why a pointer
    // parameter carried no `noalias` returned nothing, which is what a query
    // with nothing to report also returns.

    use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

    /// Stamp one function under a recorder, and hand back the parameter-ABI
    /// verdicts it filed.
    fn journal(params: Vec<axle_hir::program::HirParameter>) -> Vec<Decision> {
        let mut program = HirProgram::default();
        program.functions.push(axle_hir::program::HirFunction {
            name: "f".into(),
            params,
            ..Default::default()
        });
        let r = recorder().expect("a fresh thread is not recording");
        run(&mut program);
        r.take()
            .into_iter()
            .filter(|d| d.subject == Subject::ParameterAbi)
            .collect()
    }

    fn value_param(id: u32) -> axle_hir::program::HirParameter {
        axle_hir::program::HirParameter {
            id: ParamId::new(id),
            ty: HirType::I32,
            ..Default::default()
        }
    }

    /// A lone owned pointer is announced, and the answer says under which rule.
    #[test]
    fn test_journal_records_a_granted_noalias() {
        let log = journal(vec![own_ptr_param(0)]);
        assert_eq!(log.len(), 1, "one verdict per pointer parameter");
        assert!(log[0].outcome.applied());
    }

    /// Two pointers: the refusal names the sibling, which is the fact the
    /// reader would have to change.
    #[test]
    fn test_journal_names_the_sibling_pointer() {
        let log = journal(vec![own_ptr_param(0), own_ptr_param(1)]);
        assert_eq!(log.len(), 2, "both pointer parameters are answered");
        for d in &log {
            assert_eq!(
                d.outcome,
                Outcome::Declined(Blocker::SiblingPointerParameter)
            );
            assert!(d.detail.contains('2'), "the count must be named: {d:?}");
        }
    }

    /// A lone *aliasable* pointer reads as its own refusal, not as the sibling
    /// one — a shared handle is reachable elsewhere however few parameters
    /// there are, and the two are fixed by different changes.
    #[test]
    fn test_journal_distinguishes_an_aliasable_pointee() {
        let shared = axle_hir::program::HirParameter {
            id: ParamId::new(0),
            ty: HirType::HeapShared(Box::new(HirType::I32)),
            ..Default::default()
        };
        let log = journal(vec![shared]);
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].outcome, Outcome::Declined(Blocker::AliasablePointee));
    }

    /// A source annotation is a different rule from the structural one, and the
    /// answer says so rather than reporting a bare "granted".
    #[test]
    fn test_journal_records_an_annotated_noalias() {
        let mut a = own_ptr_param(0);
        a.abi_attrs.noalias = true;
        let log = journal(vec![a, own_ptr_param(1)]);
        let annotated = log
            .iter()
            .find(|d| d.outcome.applied())
            .expect("the annotated parameter is granted");
        assert!(
            annotated.detail.contains("@noalias"),
            "the source annotation must be named: {annotated:?}"
        );
    }

    /// **A by-value scalar files nothing.** It has no pointee for the attribute
    /// to be about, so posing the question of it would bury the parameters that
    /// did ask.
    #[test]
    fn test_journal_is_silent_about_a_value_parameter() {
        assert!(journal(vec![value_param(0)]).is_empty());
    }

    /// The parameter and its function are both named, because a report of
    /// hundreds of verdicts is only useful if each one says where it is.
    #[test]
    fn test_journal_names_the_function_and_the_parameter() {
        let mut p = own_ptr_param(0);
        p.name = "buf".into();
        let log = journal(vec![p]);
        assert!(log[0].detail.contains("`f`"), "got {:?}", log[0].detail);
        assert!(log[0].detail.contains("`buf`"), "got {:?}", log[0].detail);
    }

    /// **Ownership is asked before neighbourhood.** A borrowed pointer beside
    /// another pointer is refused for being borrowed, not for the sibling:
    /// removing the sibling would not grant it, so naming the sibling would be
    /// advice that does not help. This is every method receiver in every
    /// two-pointer method, so getting it the wrong way round is also most of
    /// the report.
    #[test]
    fn test_journal_asks_about_ownership_before_the_sibling() {
        let borrowed = axle_hir::program::HirParameter {
            id: ParamId::new(0),
            ty: HirType::HeapOwned(Box::new(HirType::I32)),
            ownership: OwnershipKind::Borrowed,
            ..Default::default()
        };
        let log = journal(vec![borrowed, own_ptr_param(1)]);
        assert_eq!(log.len(), 2);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::AliasablePointee),
            "the borrowed one is refused for being borrowed"
        );
        assert_eq!(
            log[1].outcome,
            Outcome::Declined(Blocker::SiblingPointerParameter),
            "the owned one is refused for the sibling, which is the only thing left"
        );
    }

    /// And the sibling refusal says the parameter would otherwise qualify —
    /// that is what makes it worth reading rather than a restatement of the
    /// signature.
    #[test]
    fn test_journal_sibling_refusal_says_the_parameter_would_qualify() {
        let log = journal(vec![own_ptr_param(0), own_ptr_param(1)]);
        assert!(
            log[0].detail.contains("owns what it reaches"),
            "got {:?}",
            log[0].detail
        );
    }

    /// Nothing is built when no one is recording.
    #[test]
    fn test_journal_costs_nothing_when_not_recording() {
        assert!(!axle_sema_decisions::recording());
        let _ = stamp_one_function(vec![own_ptr_param(0)]);
    }

    /// A native binding `@link(symbol = …)` taking one owned pointer, the
    /// shape that would earn `nonnull`.
    fn native_binding(symbol: &str) -> axle_hir::program::HirFunction {
        axle_hir::program::HirFunction {
            is_native: true,
            link_symbol: Some(symbol.to_string()),
            params: vec![own_ptr_param(0)],
            ..Default::default()
        }
    }

    fn stamped_nonnull(program: &HirProgram) -> Vec<bool> {
        program
            .functions
            .iter()
            .map(|f| f.params[0].abi_attrs.nonnull)
            .collect()
    }

    #[test]
    fn test_run_sole_native_binding_stamps_its_claims() {
        let mut program = HirProgram::default();
        program.push_function(native_binding("my_c_fn"));
        run(&mut program);
        assert_eq!(stamped_nonnull(&program), vec![true]);
    }

    /// `strlen(string)` beside `strlen(ptr)`: one declaration, so neither
    /// binding's claim may land on it.
    #[test]
    fn test_run_two_native_bindings_of_one_symbol_stamp_no_claims() {
        let mut program = HirProgram::default();
        program.push_function(native_binding("my_c_fn"));
        program.push_function(native_binding("my_c_fn"));
        run(&mut program);
        assert_eq!(stamped_nonnull(&program), vec![false, false]);
    }

    /// The runtime catalogue declares its own rows; a binding of one adds none.
    #[test]
    fn test_run_native_binding_of_a_catalogued_symbol_stamps_no_claims() {
        let mut program = HirProgram::default();
        program.push_function(native_binding(axle_common::abi::symbol::FREE));
        run(&mut program);
        assert_eq!(stamped_nonnull(&program), vec![false]);
    }

    /// A lone owned `Borrow<T>` is reachable through its other reference, so it
    /// earns no structural `noalias` — the same refusal as the other aliasable
    /// pointer shapes.
    #[test]
    fn test_stamp_lone_owned_borrow_pointer_gets_no_structural_noalias() {
        let p = axle_hir::program::HirParameter {
            id: ParamId::new(0),
            ownership: OwnershipKind::Owned,
            ty: HirType::Borrow(Box::new(HirType::I32)),
            ..Default::default()
        };
        assert!(!stamp_one_function(vec![p])[0].noalias);
    }

    /// A `string` may share its buffer with an interned literal, so an owned
    /// `string` parameter is not a unique owner.
    #[test]
    fn test_stamp_lone_owned_string_gets_no_structural_noalias() {
        let p = axle_hir::program::HirParameter {
            id: ParamId::new(0),
            ownership: OwnershipKind::Owned,
            ty: HirType::String,
            ..Default::default()
        };
        assert!(!stamp_one_function(vec![p])[0].noalias);
    }

    /// A dynamic array may co-own its buffer, so it is not a unique owner either.
    #[test]
    fn test_stamp_lone_owned_array_gets_no_structural_noalias() {
        let p = axle_hir::program::HirParameter {
            id: ParamId::new(0),
            ownership: OwnershipKind::Owned,
            ty: HirType::Array {
                elem: Box::new(HirType::I32),
                size: axle_hir_core::ty::ArraySize::Dynamic,
            },
            ..Default::default()
        };
        assert!(!stamp_one_function(vec![p])[0].noalias);
    }

    /// A function value's `env` pointer reaches captured memory, so a function
    /// parameter beside an owned pointer makes that pointer not alone.
    #[test]
    fn test_stamp_function_value_sibling_withholds_noalias() {
        let mut callback = own_ptr_param(1);
        callback.ty = HirType::Function(axle_hir_core::ty::FunctionSig {
            params: vec![HirType::I32],
            return_type: Box::new(HirType::Unit),
            is_async: false,
            is_variadic: false,
            abi: FnAbi::Axle,
        });
        let attrs = stamp_one_function(vec![own_ptr_param(0), callback]);
        assert!(!attrs[0].noalias);
    }

    /// A template parameter stands for whatever an instantiation substitutes,
    /// so it is counted as a possible pointer sibling.
    #[test]
    fn test_stamp_type_param_sibling_withholds_noalias() {
        let mut generic = own_ptr_param(1);
        generic.ty = HirType::TypeParam(0);
        let attrs = stamp_one_function(vec![own_ptr_param(0), generic]);
        assert!(!attrs[0].noalias);
    }

    /// A range over owned pointers carries them, so it counts as a sibling.
    #[test]
    fn test_stamp_range_of_pointers_sibling_withholds_noalias() {
        let mut span = own_ptr_param(1);
        span.ty = HirType::Range(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        let attrs = stamp_one_function(vec![own_ptr_param(0), span]);
        assert!(!attrs[0].noalias);
    }

    /// A parameter passed by address is a pointer into the caller's storage even
    /// when its type is a scalar, so it counts as a sibling pointer.
    #[test]
    fn test_stamp_by_address_scalar_sibling_withholds_noalias() {
        let mut by_address = value_param(1);
        by_address.passing = axle_hir_core::verdict::ParamPassing::ByAddress;
        let attrs = stamp_one_function(vec![own_ptr_param(0), by_address]);
        assert!(!attrs[0].noalias);
    }

    /// A `Future<T>` is an `i64` handle, not an address, so it does not make an
    /// owned pointer share its memory and the structural `noalias` is kept.
    #[test]
    fn test_stamp_future_handle_sibling_keeps_noalias() {
        let mut handle = own_ptr_param(1);
        handle.ty = HirType::Future(Box::new(HirType::I32));
        let attrs = stamp_one_function(vec![own_ptr_param(0), handle]);
        assert!(attrs[0].noalias);
    }

    /// Two bindings of one C symbol: neither speaks for the declaration, so an
    /// explicit `@noalias` on one of them must not reach the shared symbol.
    #[test]
    fn test_run_non_speaking_native_clears_an_annotated_noalias() {
        let mut annotated = native_binding("my_c_fn");
        annotated.params[0].abi_attrs.noalias = true;
        let mut program = HirProgram::default();
        program.push_function(annotated);
        program.push_function(native_binding("my_c_fn"));
        run(&mut program);
        assert!(!program.functions[0].params[0].abi_attrs.noalias);
    }

    /// A tuple nested inside a tuple still carries the owned pointer at its
    /// depth, so the recursion must reach it.
    #[test]
    fn test_stamp_nested_tuple_pointer_sibling_withholds_noalias() {
        let mut nested = own_ptr_param(1);
        let inner = HirType::Tuple(vec![HirType::HeapOwned(Box::new(HirType::I32))].into());
        nested.ty = HirType::Tuple(vec![inner].into());
        let attrs = stamp_one_function(vec![own_ptr_param(0), nested]);
        assert!(!attrs[0].noalias);
    }

    /// An array is a pointer at the ABI boundary, so an attribute stamped on it
    /// is about memory the callee really reaches.
    #[test]
    fn test_param_lowers_to_pointer_array_is_a_pointer_slot() {
        let ids = abi_ids(&[], &[]);
        let ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: axle_hir_core::ty::ArraySize::Dynamic,
        };
        assert!(param_lowers_to_pointer(&ty, &ids));
    }

    /// A range of scalars holds no address, so it cannot be the pointer sibling
    /// that withholds `noalias`.
    #[test]
    fn test_param_carries_pointer_range_of_scalars_carries_nothing() {
        let ids = abi_ids(&[], &[]);
        assert!(!param_carries_pointer(
            &HirType::Range(Box::new(HirType::I32)),
            &ids
        ));
    }

    /// A struct with a pointer field, passed by value, hands the callee a second
    /// address into memory: the lone `own` pointer beside it is not alone.
    #[test]
    fn test_stamp_value_struct_with_pointer_field_sibling_withholds_noalias() {
        let mut program = HirProgram::default();
        let holder = program.push_type(HirTypeDef::reserved(
            axle_hir::program::DeclaredKind::Struct,
            "Holder",
            axle_diagnostics::Span::dummy(),
        ));
        if let HirTypeDef::Struct { fields, .. } = program.type_def_mut(holder) {
            fields.push(axle_hir::program::HirField {
                name: "data".to_string(),
                ty: HirType::HeapOwned(Box::new(HirType::I32)),
                span: axle_diagnostics::Span::dummy(),
                visibility: Default::default(),
            });
        }
        let mut by_value = value_param(1);
        by_value.ty = HirType::User(holder);
        program.functions.push(axle_hir::program::HirFunction {
            params: vec![own_ptr_param(0), by_value],
            ..Default::default()
        });
        run(&mut program);
        assert!(AbiTypeIds::of(&program)
            .value_carrying_pointer
            .contains(&holder));
        assert!(
            !program.functions[0].params[0].abi_attrs.noalias,
            "the struct's pointer field is a sibling the own pointer can alias"
        );
    }

    /// The mirror: a struct of scalars holds no address, so the lone `own`
    /// pointer keeps its `noalias`.
    #[test]
    fn test_stamp_value_struct_of_scalars_sibling_keeps_noalias() {
        let mut program = HirProgram::default();
        let plain = program.push_type(HirTypeDef::reserved(
            axle_hir::program::DeclaredKind::Struct,
            "Plain",
            axle_diagnostics::Span::dummy(),
        ));
        if let HirTypeDef::Struct { fields, .. } = program.type_def_mut(plain) {
            fields.push(axle_hir::program::HirField {
                name: "count".to_string(),
                ty: HirType::I32,
                span: axle_diagnostics::Span::dummy(),
                visibility: Default::default(),
            });
        }
        let mut by_value = value_param(1);
        by_value.ty = HirType::User(plain);
        program.functions.push(axle_hir::program::HirFunction {
            params: vec![own_ptr_param(0), by_value],
            ..Default::default()
        });
        run(&mut program);
        assert!(program.functions[0].params[0].abi_attrs.noalias);
    }
}
