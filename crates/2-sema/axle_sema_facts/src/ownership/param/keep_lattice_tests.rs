//! The rung lattice of [`Keep`] read whole: the join over every pair and triple,
//! the weakest rung as its identity, and the store rung that a wrapper of a
//! value changes (a nullable, a counted handle, a borrow, a dynamic array).

use axle_common::OwnershipKind;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::BodyKeep;

use super::keep::{Keep, StoredTypes};

const CLASS: TypeId = TypeId::new(1);
const VALUE_TYPE: TypeId = TypeId::new(2);

const RUNGS: [Keep; 4] = [Keep::Nothing, Keep::Unfollowed, Keep::Retained, Keep::Sole];

/// `CLASS` is a class; `VALUE_TYPE` is a struct, inert or owning a resource.
struct Types {
    value_type_is_inert: bool,
}

impl StoredTypes for Types {
    fn names_value_type(&self, id: TypeId) -> bool {
        id == VALUE_TYPE
    }

    fn names_inert_value_type(&self, id: TypeId) -> bool {
        id == VALUE_TYPE && self.value_type_is_inert
    }
}

fn store(ty: &HirType, value_type_is_inert: bool) -> Keep {
    Keep::of_stored_type(
        ty,
        &Types {
            value_type_is_inert,
        },
    )
}

fn owned_class() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(CLASS)))
}

fn shared_class() -> HirType {
    HirType::HeapShared(Box::new(HirType::User(CLASS)))
}

#[test]
fn test_keep_join_is_commutative_over_every_pair_of_rungs() {
    for a in RUNGS {
        for b in RUNGS {
            assert_eq!(a.join(b), b.join(a), "{a:?} with {b:?}");
        }
    }
}

#[test]
fn test_keep_join_is_associative_over_every_triple_of_rungs() {
    for a in RUNGS {
        for b in RUNGS {
            for c in RUNGS {
                assert_eq!(a.join(b).join(c), a.join(b.join(c)), "{a:?} {b:?} {c:?}");
            }
        }
    }
}

#[test]
fn test_keep_join_nothing_is_the_identity_of_every_rung() {
    for a in RUNGS {
        assert_eq!(a.join(Keep::Nothing), a, "{a:?}");
        assert_eq!(Keep::Nothing.join(a), a, "{a:?}");
    }
}

#[test]
fn test_keep_join_sole_absorbs_every_rung() {
    for a in RUNGS {
        assert_eq!(Keep::Sole.join(a), Keep::Sole, "{a:?}");
        assert_eq!(a.join(Keep::Sole), Keep::Sole, "{a:?}");
    }
}

#[test]
fn test_keep_join_an_unfollowed_store_beside_a_retained_one_is_retained() {
    assert_eq!(Keep::Unfollowed.join(Keep::Retained), Keep::Retained);
    assert_eq!(Keep::Retained.join(Keep::Unfollowed), Keep::Retained);
}

#[test]
fn test_keep_join_an_unfollowed_store_beside_nothing_stays_unfollowed() {
    assert_eq!(Keep::Unfollowed.join(Keep::Nothing), Keep::Unfollowed);
    assert_eq!(Keep::Nothing.join(Keep::Unfollowed), Keep::Unfollowed);
}

#[test]
fn test_keep_retains_is_false_for_an_unfollowed_store_that_may_still_be_kept() {
    assert!(!Keep::Unfollowed.retains());
    assert!(Keep::Unfollowed.may_be_kept());
}

#[test]
fn test_keep_may_be_kept_is_false_for_nothing_alone() {
    for rung in RUNGS {
        assert_eq!(rung.may_be_kept(), rung != Keep::Nothing, "{rung:?}");
    }
}

#[test]
fn test_keep_retains_holds_for_retained_and_sole_only() {
    for rung in RUNGS {
        let expected = matches!(rung, Keep::Retained | Keep::Sole);
        assert_eq!(rung.retains(), expected, "{rung:?}");
    }
}

#[test]
fn test_keep_exported_then_stated_returns_every_rung_unchanged() {
    for rung in RUNGS {
        assert_eq!(Keep::stated(rung.exported()), rung, "{rung:?}");
    }
    assert_eq!(Keep::stated(BodyKeep::Unfollowed), Keep::Unfollowed);
}

#[test]
fn test_keep_of_ownership_reads_only_the_keyword() {
    assert_eq!(Keep::of_ownership(OwnershipKind::Owned), Keep::Sole);
    assert_eq!(Keep::of_ownership(OwnershipKind::Borrowed), Keep::Nothing);
    assert_eq!(Keep::of_ownership(OwnershipKind::Mutable), Keep::Nothing);
}

#[test]
fn test_keep_of_declaration_an_owned_shared_handle_is_retained_and_not_sole() {
    let nullable_shared = HirType::Nullable(Box::new(shared_class()));
    for ty in [shared_class(), nullable_shared] {
        assert_eq!(
            Keep::of_declaration(OwnershipKind::Owned, &ty),
            Keep::Retained,
            "{ty:?}"
        );
    }
    assert_eq!(
        Keep::of_declaration(OwnershipKind::Owned, &owned_class()),
        Keep::Sole
    );
}

#[test]
fn test_keep_of_declaration_a_borrowed_or_mutable_shared_handle_is_nothing() {
    assert_eq!(
        Keep::of_declaration(OwnershipKind::Borrowed, &shared_class()),
        Keep::Nothing
    );
    assert_eq!(
        Keep::of_declaration(OwnershipKind::Mutable, &shared_class()),
        Keep::Nothing
    );
}

#[test]
fn test_keep_of_stored_type_a_class_is_sole_and_a_struct_is_by_what_it_owns() {
    assert_eq!(store(&HirType::User(CLASS), false), Keep::Sole);
    let value = HirType::User(VALUE_TYPE);
    assert_eq!(store(&value, true), Keep::Nothing);
    assert_eq!(store(&value, false), Keep::Retained);
}

#[test]
fn test_keep_of_stored_type_a_nullable_takes_the_rung_of_its_value() {
    let nullable = |inner: HirType| HirType::Nullable(Box::new(inner));
    assert_eq!(store(&nullable(HirType::User(CLASS)), false), Keep::Sole);
    assert_eq!(store(&nullable(owned_class()), false), Keep::Sole);
    assert_eq!(store(&nullable(shared_class()), false), Keep::Retained);
    assert_eq!(
        store(&nullable(HirType::User(VALUE_TYPE)), true),
        Keep::Nothing
    );
}

#[test]
fn test_keep_of_stored_type_a_counted_handle_is_retained_and_never_sole() {
    assert_eq!(store(&shared_class(), false), Keep::Retained);
}

#[test]
fn test_keep_of_stored_type_a_borrow_or_a_raw_pointer_lands_on_nothing() {
    let borrow = HirType::Borrow(Box::new(owned_class()));
    assert_eq!(store(&borrow, false), Keep::Nothing);
    assert_eq!(store(&HirType::Ptr(None), false), Keep::Nothing);
}

#[test]
fn test_keep_of_stored_type_a_number_lands_on_nothing_and_a_string_on_retained() {
    assert_eq!(store(&HirType::I64, false), Keep::Nothing);
    assert_eq!(store(&HirType::String, false), Keep::Retained);
    assert_eq!(
        store(&HirType::Nullable(Box::new(HirType::String)), false),
        Keep::Retained
    );
}

#[test]
fn test_keep_of_stored_type_a_dynamic_array_is_sole() {
    let dynamic = HirType::Array {
        elem: Box::new(HirType::I64),
        size: ArraySize::Dynamic,
    };
    assert_eq!(store(&dynamic, false), Keep::Sole);
}
